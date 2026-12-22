//! Root GPUI application state, header bar, tab navigation, input handling, and tests.
use crate::{
    controls::{Slider, accent_button, button, format_duration},
    firmware_view, mixer_view, pads_view, processing_view, recordings_view, routing_view, theme,
    workers::{self, FirmwareReport, GainRequest, Update, Workers},
};
use futures::StreamExt;
use gpui::{
    Bounds, Context, Div, FocusHandle, KeyDownEvent, Pixels, Stateful, Window, actions, div,
    prelude::*, px,
};
use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap},
    path::PathBuf,
    rc::Rc,
    time::{Duration, Instant},
};
use xdm100_core::{
    ipc::{Event, Request, State},
    mixer::{Mix, Mixer, MixerAction, Pad, PadAction, Pads, Send, Source, Tracks},
    protocol::Firmware,
    recording::{ExportFormat, ExportPreset, RecordingEntry},
    settings::{self, Settings, Sound},
};

actions!(xdm100, [Tab, TabBack]);

const LOCAL_EDIT: Duration = Duration::from_millis(500);
const PEAK_HOLD: Duration = Duration::from_millis(1500);
const SILENT: f32 = -90.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewTab {
    Mixer,
    Processing,
    Pads,
    Recordings,
    Routing,
    Firmware,
}

impl ViewTab {
    const ALL: [(Self, &'static str, &'static str); 6] = [
        (Self::Mixer, "tab-mixer", "Mixer"),
        (Self::Processing, "tab-processing", "Processing"),
        (Self::Pads, "tab-pads", "SMART Pads"),
        (Self::Recordings, "tab-recordings", "Recordings"),
        (Self::Routing, "tab-routing", "Routing"),
        (Self::Firmware, "tab-firmware", "Firmware"),
    ];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputField {
    PresetName,
    PadName,
    PadFile,
    PadCensorFile,
    MarkerLabel,
    ExportOutput,
    FirmwarePath,
}

#[derive(Clone, Copy)]
pub struct Peak {
    pub level: f32,
    pub held: f32,
    since: Instant,
}

pub enum Assist {
    Idle,
    Listening,
    Done(String),
}

pub struct MicApp {
    pub(crate) workers: Workers,
    pub(crate) connected: bool,
    pub(crate) state: State,
    pub(crate) settings: Settings,
    edited: Option<Instant>,
    pub(crate) mixer: Mixer,
    mixer_edited: Option<Instant>,
    pub(crate) pads: Pads,
    pads_edited: Option<Instant>,
    pub(crate) active_tab: ViewTab,
    pub(crate) active_mix: Mix,
    pub(crate) processing_source: Source,
    pub(crate) active_bank: u8,
    pub(crate) selected_pad: u8,
    pub(crate) recordings: Vec<RecordingEntry>,
    pub(crate) selected_recording: Option<usize>,
    pub(crate) export_preset: ExportPreset,
    pub(crate) export_format: ExportFormat,
    pub(crate) export_output: String,
    pub(crate) export_status: Option<Result<String, String>>,
    pub(crate) marker_input: String,
    pub(crate) firmware_path: String,
    pub(crate) firmware_busy: bool,
    pub(crate) firmware_report: Option<Result<FirmwareReport, String>>,
    pub(crate) gain: Option<f32>,
    gain_edited: Option<Instant>,
    pub(crate) assist: Assist,
    pub(crate) output: Peak,
    pub(crate) gate: [Peak; 2],
    pub(crate) compressor: [Peak; 2],
    pub(crate) channel_meters: BTreeMap<String, [f32; 2]>,
    pub(crate) mix_meters: BTreeMap<Mix, [f32; 2]>,
    pub(crate) presets: BTreeMap<String, Sound>,
    pub(crate) naming: Option<String>,
    pub(crate) active_input: Option<InputField>,
    pub(crate) input_focus: FocusHandle,
    pub(crate) problem: Option<String>,
    pub tracks: Rc<RefCell<HashMap<Slider, Bounds<Pixels>>>>,
}

fn recent(at: Option<Instant>) -> bool {
    at.is_some_and(|t| t.elapsed() < LOCAL_EDIT)
}

impl Peak {
    fn new() -> Self {
        Self {
            level: SILENT,
            held: SILENT,
            since: Instant::now(),
        }
    }

    fn update(&mut self, peak: f32) {
        self.level = 20.0 * peak.max(1e-6).log10();
        if self.level >= self.held || self.since.elapsed() > PEAK_HOLD {
            (self.held, self.since) = (self.level, Instant::now());
        }
    }
}

impl MicApp {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let (workers, mut updates) = workers::start();
        cx.spawn(async move |this, cx| {
            while let Some(update) = updates.next().await {
                if this.update(cx, |app, cx| app.receive(update, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        Self::with(workers, cx)
    }

    pub fn with(workers: Workers, cx: &mut Context<Self>) -> Self {
        let (presets, problem) = match settings::presets() {
            Ok(presets) => (presets, None),
            Err(e) => (BTreeMap::new(), Some(format!("{e:#}"))),
        };
        Self {
            workers,
            connected: false,
            state: State::default(),
            settings: Settings::default().complete(),
            edited: None,
            mixer: Mixer::default().complete(),
            mixer_edited: None,
            pads: Pads::new(),
            pads_edited: None,
            active_tab: ViewTab::Mixer,
            active_mix: Mix::Stream,
            processing_source: Source::Xdm100,
            active_bank: 0,
            selected_pad: 0,
            recordings: Vec::new(),
            selected_recording: None,
            export_preset: ExportPreset::Spotify,
            export_format: ExportFormat::Wav24,
            export_output: String::new(),
            export_status: None,
            marker_input: String::new(),
            firmware_path: String::new(),
            firmware_busy: false,
            firmware_report: None,
            gain: None,
            gain_edited: None,
            assist: Assist::Idle,
            output: Peak::new(),
            gate: [Peak::new(); 2],
            compressor: [Peak::new(); 2],
            channel_meters: BTreeMap::new(),
            mix_meters: BTreeMap::new(),
            presets,
            naming: None,
            active_input: None,
            input_focus: cx.focus_handle(),
            problem,
            tracks: Rc::default(),
        }
    }

    pub fn receive(&mut self, update: Update, cx: &mut Context<Self>) {
        match update {
            Update::Connected(on) => {
                self.connected = on;
                if !on {
                    self.state.mic = None;
                }
            }
            Update::Service(Event::State(state)) => {
                if !recent(self.edited) {
                    self.settings = state.settings.clone();
                }
                if !recent(self.mixer_edited) {
                    self.mixer = state.mixer.clone();
                    if self.processing_source != Source::Xdm100
                        && self.mixer.channel(&self.processing_source).is_none()
                    {
                        self.processing_source = Source::Xdm100;
                    }
                }
                if !recent(self.pads_edited) {
                    self.pads = state.pads.clone();
                }
                self.state = state;
            }
            Update::Service(Event::Meters(meters)) => {
                self.output.update(meters.output);
                for (peaks, read) in [
                    (&mut self.gate, meters.gate),
                    (&mut self.compressor, meters.compressor),
                ] {
                    for (peak, read) in peaks.iter_mut().zip(read.unwrap_or_default()) {
                        peak.update(read);
                    }
                }
                self.channel_meters = meters.channels;
                self.mix_meters = meters.mixes;
            }
            Update::Service(Event::Recordings(list)) => {
                self.recordings = list;
                if let Some(i) = self.selected_recording
                    && i >= self.recordings.len()
                {
                    self.selected_recording = None;
                }
                if self.selected_recording.is_none() && !self.recordings.is_empty() {
                    self.select_recording(0, cx);
                    return;
                }
            }
            Update::Service(Event::ExportResult { output, error }) => {
                self.export_status = Some(match (output, error) {
                    (Some(path), None) => Ok(format!("Exported to {}", path.display())),
                    (_, Some(err)) => Err(err),
                    (None, None) => Err("export did not produce a file".into()),
                });
            }
            Update::Gain(gain) => {
                if !recent(self.gain_edited) {
                    self.gain = gain;
                }
            }
            Update::Assist(result) => {
                self.assist = Assist::Done(match result {
                    Ok(db) => {
                        self.gain = Some(db);
                        format!("Gain set to {db:.0} dB")
                    }
                    Err(e) => format!("Gain unchanged: {e}"),
                })
            }
            Update::Firmware(result) => {
                self.firmware_busy = false;
                self.firmware_report = Some(result);
            }
        }
        cx.notify();
    }

    pub(crate) fn edit(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Settings)) {
        change(&mut self.settings);
        self.edited = Some(Instant::now());
        let _ = self
            .workers
            .service
            .send(Request::Set(self.settings.clone()));
        cx.notify();
    }

    pub(crate) fn edit_mixer(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Mixer)) {
        change(&mut self.mixer);
        self.mixer_edited = Some(Instant::now());
        let _ = self
            .workers
            .service
            .send(Request::SetMixer(self.mixer.clone()));
        cx.notify();
    }

    pub(crate) fn edit_pads(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Pads)) {
        change(&mut self.pads);
        self.pads_edited = Some(Instant::now());
        let _ = self
            .workers
            .service
            .send(Request::SetPads(self.pads.clone()));
        cx.notify();
    }

    pub(crate) fn current_processing_sound(&self) -> &Sound {
        if self.processing_source == Source::Xdm100 {
            &self.settings.sound
        } else {
            self.mixer
                .channel(&self.processing_source)
                .map_or(&self.settings.sound, |c| &c.sound)
        }
    }

    pub(crate) fn edit_processing_sound(
        &mut self,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut Sound),
    ) {
        if self.processing_source == Source::Xdm100 {
            self.edit(cx, |s| change(&mut s.sound));
        } else {
            let src = self.processing_source.clone();
            self.edit_mixer(cx, |m| {
                if let Some(ch) = m.channels.iter_mut().find(|c| c.source == src) {
                    change(&mut ch.sound);
                }
            });
        }
    }

    pub(crate) fn select_recording(&mut self, idx: usize, cx: &mut Context<Self>) {
        if idx < self.recordings.len() {
            self.selected_recording = Some(idx);
            self.refresh_export_output();
            cx.notify();
        }
    }

    pub(crate) fn refresh_export_output(&mut self) {
        let Some(entry) = self.selected_recording.and_then(|i| self.recordings.get(i)) else {
            return;
        };
        let tag = match self.export_preset {
            ExportPreset::Spotify => "spotify",
            ExportPreset::ApplePodcasts => "apple",
            ExportPreset::YouTube => "youtube",
            ExportPreset::SoundCloud => "soundcloud",
            ExportPreset::Twitch => "twitch",
            ExportPreset::Broadcast => "broadcast",
            ExportPreset::Custom { .. } => "custom",
        };
        let ext = self.export_format.extension();
        let file = entry
            .dir
            .join(format!("{}-{tag}.{ext}", entry.name.replace(' ', "_")));
        self.export_output = file.to_string_lossy().into_owned();
    }

    pub fn slide_to(&mut self, slider: Slider, position: f32, cx: &mut Context<Self>) {
        let value = slider.spec().value_at(position as f64);
        let pad_id = self.selected_pad;
        let active_mix = self.active_mix;
        match slider {
            Slider::Gain => {
                let gain = value as f32;
                self.gain = Some(gain);
                self.gain_edited = Some(Instant::now());
                let _ = self.workers.gain.send(GainRequest::Set(gain));
                cx.notify();
            }
            Slider::MonitorLevel => self.edit(cx, |s| s.monitor_level = value),
            Slider::Param(param) => self.edit_processing_sound(cx, |s| s.set(param, value)),
            Slider::ChannelLevel(idx) => self.edit_mixer(cx, |m| {
                if let Some(ch) = m.channels.get_mut(idx) {
                    ch.level = value;
                }
            }),
            Slider::ChannelGain(idx) => self.edit_mixer(cx, |m| {
                if let Some(ch) = m.channels.get_mut(idx) {
                    ch.gain = value;
                }
            }),
            Slider::ChannelSendOffset(idx) => self.edit_mixer(cx, |m| {
                if let Some(ch) = m.channels.get_mut(idx) {
                    ch.sends.insert(active_mix, Send::Linked(value));
                }
            }),
            Slider::ChannelSendLevel(idx) => self.edit_mixer(cx, |m| {
                if let Some(ch) = m.channels.get_mut(idx) {
                    ch.sends.insert(active_mix, Send::Unlinked(value));
                }
            }),
            Slider::MixOutputLevel(mix) => self.edit_mixer(cx, |m| {
                m.outputs.entry(mix).or_default().level = value;
            }),
            Slider::VoiceReverbMix => self.edit_mixer(cx, |m| {
                if let Some(r) = &mut m.voice.reverb {
                    r.mix = value / 100.0;
                }
            }),
            Slider::VoiceReverbLowCut => self.edit_mixer(cx, |m| {
                if let Some(r) = &mut m.voice.reverb {
                    r.low_cut = value;
                }
            }),
            Slider::VoiceReverbHighCut => self.edit_mixer(cx, |m| {
                if let Some(r) = &mut m.voice.reverb {
                    r.high_cut = value;
                }
            }),
            Slider::VoiceEchoMix => self.edit_mixer(cx, |m| {
                if let Some(e) = &mut m.voice.echo {
                    e.mix = value / 100.0;
                }
            }),
            Slider::VoiceEchoDelay => self.edit_mixer(cx, |m| {
                if let Some(e) = &mut m.voice.echo {
                    e.delay = value / 1000.0;
                }
            }),
            Slider::VoiceEchoDecay => self.edit_mixer(cx, |m| {
                if let Some(e) = &mut m.voice.echo {
                    e.decay = value / 100.0;
                }
            }),
            Slider::VoiceEchoLowCut => self.edit_mixer(cx, |m| {
                if let Some(e) = &mut m.voice.echo {
                    e.low_cut = value;
                }
            }),
            Slider::VoiceEchoHighCut => self.edit_mixer(cx, |m| {
                if let Some(e) = &mut m.voice.echo {
                    e.high_cut = value;
                }
            }),
            Slider::VoiceRobotMix => self.edit_mixer(cx, |m| {
                if let Some(r) = &mut m.voice.robot {
                    r.mix = value / 100.0;
                }
            }),
            Slider::VoiceMegaphoneMix => self.edit_mixer(cx, |m| {
                if let Some(mg) = &mut m.voice.megaphone {
                    mg.mix = value / 100.0;
                }
            }),
            Slider::VoiceMegaphoneDrive => self.edit_mixer(cx, |m| {
                if let Some(mg) = &mut m.voice.megaphone {
                    mg.drive = value / 100.0;
                }
            }),
            Slider::VoicePitch => self.edit_mixer(cx, |m| {
                m.voice.pitch = Some((value * 10.0).round() / 10.0);
            }),
            Slider::PadSampleGain => self.edit_pads(cx, |p| {
                if let Some(Pad {
                    action: PadAction::Sound(s),
                    ..
                }) = p.get_mut(&pad_id)
                {
                    s.gain = value;
                }
            }),
            Slider::PadFadeIn => self.edit_pads(cx, |p| {
                if let Some(Pad {
                    action: PadAction::Sound(s),
                    ..
                }) = p.get_mut(&pad_id)
                {
                    s.fade_in = value;
                }
            }),
            Slider::PadFadeOut => self.edit_pads(cx, |p| {
                if let Some(Pad {
                    action: PadAction::Sound(s),
                    ..
                }) = p.get_mut(&pad_id)
                {
                    s.fade_out = value;
                }
            }),
            Slider::PadMixerFadeIn => self.edit_pads(cx, |p| {
                if let Some(Pad {
                    action:
                        PadAction::Mixer {
                            action: MixerAction::Fade { in_seconds, .. },
                            ..
                        },
                    ..
                }) = p.get_mut(&pad_id)
                {
                    *in_seconds = value;
                }
            }),
            Slider::PadMixerFadeOut => self.edit_pads(cx, |p| {
                if let Some(Pad {
                    action:
                        PadAction::Mixer {
                            action: MixerAction::Fade { out_seconds, .. },
                            ..
                        },
                    ..
                }) = p.get_mut(&pad_id)
                {
                    *out_seconds = value;
                }
            }),
            Slider::PadDuckDepth => self.edit_pads(cx, |p| {
                if let Some(Pad {
                    action:
                        PadAction::Mixer {
                            action: MixerAction::Ducking { depth },
                            ..
                        },
                    ..
                }) = p.get_mut(&pad_id)
                {
                    *depth = value;
                }
            }),
        }
    }

    pub(crate) fn store_presets(&mut self, cx: &mut Context<Self>) {
        self.problem = settings::save_presets(&self.presets)
            .err()
            .map(|e| format!("{e:#}"));
        cx.notify();
    }

    pub(crate) fn firmware(&self) -> Option<Firmware> {
        self.state.mic.as_ref().map(|m| m.firmware)
    }

    fn field_value(&self, field: InputField) -> String {
        let pad = self.pads.get(&self.selected_pad);
        match field {
            InputField::PresetName => self.naming.clone().unwrap_or_default(),
            InputField::PadName => pad.map(|p| p.name.clone()).unwrap_or_default(),
            InputField::PadFile => match pad.map(|p| &p.action) {
                Some(PadAction::Sound(s)) => s.file.to_string_lossy().into_owned(),
                _ => String::new(),
            },
            InputField::PadCensorFile => match pad.map(|p| &p.action) {
                Some(PadAction::Mixer {
                    action: MixerAction::Censor { file: Some(path) },
                    ..
                }) => path.to_string_lossy().into_owned(),
                _ => String::new(),
            },
            InputField::MarkerLabel => self.marker_input.clone(),
            InputField::ExportOutput => self.export_output.clone(),
            InputField::FirmwarePath => self.firmware_path.clone(),
        }
    }

    fn set_field_value(&mut self, field: InputField, value: String, cx: &mut Context<Self>) {
        let id = self.selected_pad;
        match field {
            InputField::PresetName => self.naming = Some(value),
            InputField::PadName => self.edit_pads(cx, |p| {
                if let Some(entry) = p.get_mut(&id) {
                    entry.name = value;
                }
            }),
            InputField::PadFile => self.edit_pads(cx, |p| {
                if let Some(Pad {
                    action: PadAction::Sound(s),
                    ..
                }) = p.get_mut(&id)
                {
                    s.file = PathBuf::from(value);
                }
            }),
            InputField::PadCensorFile => self.edit_pads(cx, |p| {
                if let Some(Pad {
                    action:
                        PadAction::Mixer {
                            action: MixerAction::Censor { file },
                            ..
                        },
                    ..
                }) = p.get_mut(&id)
                {
                    let trimmed = value.trim();
                    *file = if trimmed.is_empty() {
                        None
                    } else {
                        Some(PathBuf::from(trimmed))
                    };
                }
            }),
            InputField::MarkerLabel => self.marker_input = value,
            InputField::ExportOutput => self.export_output = value,
            InputField::FirmwarePath => self.firmware_path = value,
        }
    }

    fn handle_input_key(&mut self, field: InputField, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let max_len: usize = if field == InputField::PresetName { 30 } else { 256 };
        let mut val = self.field_value(field);
        match event.keystroke.key.as_str() {
            "escape" => {
                if field == InputField::PresetName {
                    self.naming = None;
                }
                self.active_input = None;
            }
            "backspace" => {
                val.pop();
                self.set_field_value(field, val, cx);
            }
            "enter" => {
                match field {
                    InputField::PresetName => {
                        let name = val.trim().to_owned();
                        self.naming = None;
                        self.active_input = None;
                        if !name.is_empty() {
                            self.presets
                                .insert(name, self.current_processing_sound().clone());
                            self.store_presets(cx);
                        }
                    }
                    InputField::MarkerLabel => {
                        let label = val.trim().to_owned();
                        self.marker_input.clear();
                        let _ = self.workers.service.send(Request::RecordMarker(label));
                    }
                    _ => {
                        self.active_input = None;
                    }
                }
            }
            "v" if event.keystroke.modifiers.control || event.keystroke.modifiers.platform => {
                if let Some(item) = cx.read_from_clipboard()
                    && let Some(text) = item.text()
                {
                    let clean: String = text.chars().filter(|c| !c.is_control()).collect();
                    let remain = max_len.saturating_sub(val.chars().count());
                    val.extend(clean.chars().take(remain));
                    self.set_field_value(field, val, cx);
                }
            }
            _ => match &event.keystroke.key_char {
                Some(typed)
                    if val.chars().count() < max_len
                        && !typed.chars().any(char::is_control) =>
                {
                    val.push_str(typed);
                    self.set_field_value(field, val, cx);
                }
                _ => return,
            },
        }
        cx.stop_propagation();
        cx.notify();
    }

    pub(crate) fn text_input_box(
        &self,
        id: &'static str,
        field: InputField,
        placeholder: &'static str,
        min_width: Pixels,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let focused = self.active_input == Some(field) && self.input_focus.is_focused(window);
        let value = self.field_value(field);
        let display = if value.is_empty() {
            if focused {
                "|".into()
            } else {
                placeholder.into()
            }
        } else if focused {
            format!("{value}|")
        } else {
            value.clone()
        };

        div()
            .id(id)
            .debug_selector(move || id.into())
            .when(self.active_input == Some(field), |s| {
                s.track_focus(&self.input_focus).on_key_down(
                    cx.listener(move |app, event: &KeyDownEvent, _, cx| {
                        app.handle_input_key(field, event, cx)
                    }),
                )
            })
            .on_click(cx.listener(move |app, _, window, cx| {
                app.active_input = Some(field);
                window.focus(&app.input_focus, cx);
                cx.notify();
            }))
            .px_3()
            .py_1()
            .min_w(min_width)
            .rounded_md()
            .cursor_text()
            .bg(theme::background())
            .border_1()
            .border_color(if focused { theme::live() } else { theme::track() })
            .text_color(if value.is_empty() && !focused {
                theme::dim()
            } else {
                theme::text()
            })
            .child(display)
    }

    fn header(&self, cx: &mut Context<Self>) -> Div {
        let (colour, title, detail) = match (&self.state.mic, self.connected) {
            (_, false) => (
                theme::dim(),
                "Service not running",
                "Start it with: systemctl --user start xdm100".into(),
            ),
            (None, true) => (theme::dim(), "Not connected", "Plug in the XDM-100".into()),
            (Some(mic), true) => {
                let (colour, title) = if mic.muted {
                    (theme::muted(), "Muted")
                } else {
                    (theme::live(), "Live")
                };
                (colour, title, format!("XDM-100 · firmware {}", mic.firmware))
            }
        };

        let rec = &self.state.recorder;
        let rec_btn = if rec.recording {
            accent_button(
                "hdr-rec",
                format!("REC {}", format_duration(rec.elapsed_secs)),
                true,
                theme::muted(),
                cx,
                |app, _, _| {
                    let _ = app.workers.service.send(Request::RecordStop);
                },
            )
        } else {
            accent_button(
                "hdr-rec",
                "Rec",
                false,
                theme::muted(),
                cx,
                |app, _, _| {
                    let _ = app.workers.service.send(Request::RecordStart {
                        tracks: Tracks::Stereo,
                        name: None,
                    });
                },
            )
        };

        let mixer_btn = accent_button(
            "hdr-mixer-toggle",
            if self.mixer.enabled {
                "Mixer: ON"
            } else {
                "Mixer: OFF"
            },
            self.mixer.enabled,
            theme::ok(),
            cx,
            |app, _, cx| app.edit_mixer(cx, |m| m.enabled = !m.enabled),
        );

        let mut controls = div().flex().flex_wrap().items_center().gap_2().child(mixer_btn).child(rec_btn);
        if let Some(mic) = &self.state.mic {
            let mute = !mic.muted;
            controls = controls.child(accent_button(
                "mute",
                if mute { "Mute" } else { "Unmute" },
                mic.muted,
                theme::muted(),
                cx,
                move |app, _, _| {
                    let _ = app.workers.service.send(Request::Mute(mute));
                },
            ));
        }

        let top_row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_4()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .size(px(38.))
                            .rounded_full()
                            .border_4()
                            .border_color(colour),
                    )
                    .child(
                        div()
                            .child(div().text_lg().child(title))
                            .child(div().text_xs().text_color(theme::dim()).child(detail)),
                    ),
            )
            .child(controls);

        let mut tabs = div().flex().flex_wrap().gap_2();
        for (tab, id, label) in ViewTab::ALL {
            tabs = tabs.child(button(id, label, self.active_tab == tab, cx, move |app, _, cx| {
                app.active_tab = tab;
                if tab == ViewTab::Recordings {
                    let _ = app.workers.service.send(Request::ListRecordings);
                } else if tab == ViewTab::Routing || tab == ViewTab::Mixer {
                    let _ = app.workers.service.send(Request::ListDevices);
                }
                cx.notify();
            }));
        }

        div().flex().flex_col().gap_3().child(top_row).child(tabs)
    }

    fn notices(&self) -> Vec<Div> {
        [self.state.error.clone(), self.problem.clone()]
            .into_iter()
            .flatten()
            .map(|text| {
                div()
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .border_1()
                    .border_color(theme::hot())
                    .child(text)
            })
            .collect()
    }
}

impl Render for MicApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match self.active_tab {
            ViewTab::Mixer => mixer_view::render(self, cx),
            ViewTab::Processing => processing_view::render(self, window, cx),
            ViewTab::Pads => pads_view::render(self, window, cx),
            ViewTab::Recordings => recordings_view::render(self, window, cx),
            ViewTab::Routing => routing_view::render(self, cx),
            ViewTab::Firmware => firmware_view::render(self, window, cx),
        };

        div()
            .id("app")
            .size_full()
            .overflow_y_scroll()
            .bg(theme::background())
            .text_color(theme::text())
            .text_sm()
            .on_action(cx.listener(|_, _: &Tab, window, cx| window.focus_next(cx)))
            .on_action(cx.listener(|_, _: &TabBack, window, cx| window.focus_prev(cx)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .p_5()
                    .child(self.header(cx))
                    .children(self.notices())
                    .child(body),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workers::FirmwareRequest;
    use gpui::{Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext, point};
    use std::sync::mpsc::{Receiver, channel};
    use xdm100_core::{
        ipc::MicState,
        protocol::Effect,
        settings::Param,
    };

    struct Sent {
        service: Receiver<Request>,
        gain: Receiver<GainRequest>,
        firmware: Receiver<FirmwareRequest>,
    }

    fn open_tab(
        cx: &mut TestAppContext,
        firmware: Firmware,
        tab: ViewTab,
    ) -> (Entity<MicApp>, Sent, &mut VisualTestContext) {
        let (service, service_rx) = channel();
        let (gain, gain_rx) = channel();
        let (firmware_tx, firmware_rx) = channel();
        let (app, cx) = cx.add_window_view(|_, cx| {
            let mut app = MicApp::with(
                Workers {
                    service,
                    gain,
                    firmware: firmware_tx,
                },
                cx,
            );
            app.presets.clear();
            app.active_tab = tab;
            app
        });
        cx.simulate_resize(gpui::size(px(1160.), px(1600.)));
        app.update(cx, |app, cx| {
            app.receive(Update::Connected(true), cx);
            let mic = Some(MicState {
                firmware,
                muted: false,
            });
            app.receive(
                Update::Service(Event::State(State {
                    mic,
                    ..State::default()
                })),
                cx,
            );
            app.receive(Update::Gain(Some(36.0)), cx);
        });
        cx.run_until_parked();
        (
            app,
            Sent {
                service: service_rx,
                gain: gain_rx,
                firmware: firmware_rx,
            },
            cx,
        )
    }

    fn open(
        cx: &mut TestAppContext,
        firmware: Firmware,
    ) -> (Entity<MicApp>, Sent, &mut VisualTestContext) {
        open_tab(cx, firmware, ViewTab::Processing)
    }

    fn click(cx: &mut VisualTestContext, id: &'static str) {
        let bounds = cx
            .debug_bounds(id)
            .unwrap_or_else(|| panic!("{id} is not on screen"));
        cx.simulate_click(bounds.center(), Modifiers::default());
        cx.run_until_parked();
    }

    fn last_settings(sent: &Sent) -> Settings {
        match sent.service.try_iter().last() {
            Some(Request::Set(settings)) => settings,
            other => panic!("expected settings, got {other:?}"),
        }
    }

    fn last_mixer(sent: &Sent) -> Mixer {
        sent.service
            .try_iter()
            .filter_map(|r| match r {
                Request::SetMixer(m) => Some(m),
                _ => None,
            })
            .last()
            .expect("expected SetMixer")
    }

    #[gpui::test]
    fn a_switch_sends_the_effect(cx: &mut TestAppContext) {
        let (_, sent, cx) = open(cx, Firmware::CURRENT);
        click(cx, "compressor");
        assert!(
            last_settings(&sent)
                .sound
                .enabled
                .contains(&Effect::Compressor)
        );
        click(cx, "compressor");
        assert!(last_settings(&sent).sound.enabled.is_empty());
    }

    #[gpui::test]
    fn dragging_a_slider_follows_the_mouse_past_its_end(cx: &mut TestAppContext) {
        let (app, sent, cx) = open(cx, Firmware::CURRENT);
        let slider = Slider::Param(Param::CompressorGain);
        let bounds = app.read_with(cx, |app, _| app.tracks.borrow()[&slider]);
        cx.simulate_mouse_down(bounds.center(), MouseButton::Left, Modifiers::default());
        assert!((last_settings(&sent).sound.get(Param::CompressorGain) - 4.5).abs() < 0.1);
        for x in [bounds.right() - px(20.), bounds.right() + px(100.)] {
            cx.simulate_mouse_move(
                point(x, bounds.center().y),
                MouseButton::Left,
                Modifiers::default(),
            );
        }
        cx.simulate_mouse_up(
            point(bounds.right() + px(100.), bounds.center().y),
            MouseButton::Left,
            Modifiers::default(),
        );
        assert_eq!(last_settings(&sent).sound.get(Param::CompressorGain), 9.0);
    }

    #[gpui::test]
    fn mute_and_gain_assist_reach_their_workers(cx: &mut TestAppContext) {
        let (_, sent, cx) = open(cx, Firmware::CURRENT);
        click(cx, "mute");
        assert_eq!(sent.service.try_iter().last(), Some(Request::Mute(true)));
        click(cx, "assist");
        click(cx, "assist");
        assert_eq!(sent.gain.try_iter().count(), 1);
    }

    #[gpui::test]
    fn old_firmware_hides_what_it_cannot_take(cx: &mut TestAppContext) {
        let (_, _, cx) = open(cx, Firmware(0x0100));
        assert!(cx.debug_bounds("monitoring").is_none());
        assert!(cx.debug_bounds("gate").is_some());
    }

    #[gpui::test]
    fn a_preset_name_is_typed_and_escape_drops_it(cx: &mut TestAppContext) {
        let (app, _, cx) = open(cx, Firmware::CURRENT);
        click(cx, "save-preset");
        cx.simulate_input("Calls");
        assert_eq!(
            app.read_with(cx, |app, _| app.naming.clone()),
            Some("Calls".into())
        );
        cx.simulate_keystrokes("backspace escape");
        assert_eq!(app.read_with(cx, |app, _| app.naming.clone()), None);
    }

    #[gpui::test]
    fn a_reply_from_the_service_does_not_undo_a_moving_slider(cx: &mut TestAppContext) {
        let (app, _, cx) = open(cx, Firmware::CURRENT);
        app.update(cx, |app, cx| {
            app.slide_to(Slider::Param(Param::GateThreshold), 1.0, cx);
            app.receive(Update::Service(Event::State(State::default())), cx);
            assert_eq!(app.settings.sound.get(Param::GateThreshold), 0.0);
        });
    }

    #[gpui::test]
    fn mixer_tab_switches_submixes_and_updates_channel_sends_and_mute(cx: &mut TestAppContext) {
        let (_, sent, cx) = open_tab(cx, Firmware::CURRENT, ViewTab::Mixer);
        click(cx, "mix-tab-chat");
        click(cx, "send-indep-0");
        let mixer = last_mixer(&sent);
        assert!(matches!(mixer.channels[0].send(Mix::Chat), Send::Unlinked(_)));
        click(cx, "ch-mute-0");
        assert!(last_mixer(&sent).channels[0].muted);
        click(cx, "hdr-mixer-toggle");
        assert!(!last_mixer(&sent).enabled);
    }

    #[gpui::test]
    fn voice_fx_switches_send_updated_mixer_voice_config(cx: &mut TestAppContext) {
        let (_, sent, cx) = open_tab(cx, Firmware::CURRENT, ViewTab::Processing);
        click(cx, "vfx-reverb");
        assert!(last_mixer(&sent).voice.reverb.is_some());
        click(cx, "vfx-disguise");
        assert!(last_mixer(&sent).voice.disguise);
    }

    #[gpui::test]
    fn smart_pads_assign_and_trigger_press_and_release(cx: &mut TestAppContext) {
        let (_, sent, cx) = open_tab(cx, Firmware::CURRENT, ViewTab::Pads);
        click(cx, "pad-type-mixer");
        let set_pads = sent
            .service
            .try_iter()
            .any(|r| matches!(r, Request::SetPads(p) if p.contains_key(&0)));
        assert!(set_pads);
        click(cx, "pad-tile-0");
        let reqs: Vec<Request> = sent.service.try_iter().collect();
        assert!(reqs.contains(&Request::PadPress(0)));
        assert!(reqs.contains(&Request::PadRelease(0)));
    }

    #[gpui::test]
    fn routing_and_firmware_tabs_dispatch_requests(cx: &mut TestAppContext) {
        let (app, sent, cx) = open_tab(cx, Firmware::CURRENT, ViewTab::Routing);
        click(cx, "route-ull");
        assert!(last_mixer(&sent).ultra_low_latency);
        click(cx, "tab-firmware");
        app.update(cx, |app, cx| {
            app.firmware_path = "/tmp/example.bin".into();
            cx.notify();
        });
        cx.run_until_parked();
        click(cx, "fw-simulate");
        assert!(matches!(
            sent.firmware.try_iter().last(),
            Some(FirmwareRequest::Simulate(p)) if p == std::path::Path::new("/tmp/example.bin")
        ));
    }
}
