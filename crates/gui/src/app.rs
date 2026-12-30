//! The window's state, and how it reacts to the service, the mouse and the keyboard.
use crate::{
    bar::Scrolls,
    calls_view, compare_view::Comparison,
    controls::{Control, Grab},
    dictation_view, find_view, firmware_view, header,
    hero::{self, Shared},
    history::{History, Minute},
    lab::{Lab, Land},
    lab_view,
    light::{Screen, Trail},
    mixer_view, pads_view, recordings_view,
    said_view::Finding,
    sound_view::{self, Step},
    studio_view, theme,
    transcript_view::{Edits, Reading},
    voice::Pedal,
    workers::{
        self, FirmwareCheck, FirmwareRequest, FirmwareTask, GainRequest, Progress, Update, Workers,
    },
};
use futures::StreamExt;
use gpui::{
    Context, FocusHandle, KeyDownEvent, KeyUpEvent, PathPromptOptions, Pixels, Role, SharedString, Stateful, Task, Window,
    actions, div, prelude::*, px,
};
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    rc::Rc,
    time::{Duration, Instant},
};
use xdm100_core::{
    calls::{Call, CallSettings, PastCall},
    ipc::{Event, Request, State},
    mixer::{FADER, Mix, Mixer, MixerAction, Pad, PadAction, PadSound, Pads, Sample, Send, Source, Tracks, Voice},
    protocol::Firmware,
    recording::{ExportFormat, ExportPreset, RecordingEntry},
    settings::{self, Preset, Settings, Sound},
    studio::{Band, Studio, StudioMeters, Tune},
    words::WordsSettings,
};

actions!(xdm100, [Tab, TabBack, Undo, Redo, FlipMute, Find]);

pub fn bind_keys(cx: &mut gpui::App) {
    use gpui::KeyBinding;
    cx.bind_keys([
        KeyBinding::new("tab", Tab, None),
        KeyBinding::new("shift-tab", TabBack, None),
        KeyBinding::new("ctrl-z", Undo, None),
        KeyBinding::new("ctrl-shift-z", Redo, None),
        KeyBinding::new("ctrl-y", Redo, None),
        KeyBinding::new("ctrl-m", FlipMute, None),
        KeyBinding::new("ctrl-k", Find, None),
    ]);
    for (i, key) in ["ctrl-1", "ctrl-2", "ctrl-3", "ctrl-4", "ctrl-5", "ctrl-6", "ctrl-7"].into_iter().enumerate() {
        cx.bind_keys([KeyBinding::new(key, GoTo(i), None)]);
    }
}

/// Opens a place of the rail, by its number.
#[derive(Clone, PartialEq, gpui::Action)]
#[action(namespace = xdm100, no_json)]
pub struct GoTo(pub usize);

/// Between two frames of the live pictures. Twice as many cost twice the work and look the same.
const FRAME: Duration = Duration::from_millis(30);

/// How long the service's answers are ignored after an edit here, so a control does not jump back
/// while it is dragged.
const LOCAL_EDIT: Duration = Duration::from_millis(500);
const PEAK_HOLD: Duration = Duration::from_millis(1200);
pub const SILENT: f32 = -120.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Mic,
    Voice,
    Calls,
    Recordings,
    Dictation,
    Mixer,
    Pads,
    Firmware,
}

impl Page {
    pub const ALL: [Self; 8] = [
        Self::Mic,
        Self::Voice,
        Self::Calls,
        Self::Recordings,
        Self::Dictation,
        Self::Mixer,
        Self::Pads,
        Self::Firmware,
    ];

    /// Also the command line argument that opens the page.
    pub fn name(self) -> &'static str {
        match self {
            Self::Mic => "mic",
            Self::Voice => "voice",
            Self::Calls => "calls",
            Self::Dictation => "dictation",
            Self::Mixer => "mixer",
            Self::Pads => "pads",
            Self::Recordings => "recordings",
            Self::Firmware => "firmware",
        }
    }
}

/// Everything that shapes the voice, to go back to.
#[derive(Clone, PartialEq)]
pub struct Whole {
    pub(crate) sound: Sound,
    pub(crate) studio: Studio,
}

impl Whole {
    /// What is not the same in another sound, in words.
    fn differences(&self, other: &Self) -> Vec<String> {
        let mut found = vec![];
        if self.sound.high_pass != other.sound.high_pass {
            found.push("the rumble cut".to_owned());
        }
        for step in crate::sound_view::Step::ALL {
            let Some(effect) = step.effect() else { continue };
            if self.sound.enabled.contains(&effect) != other.sound.enabled.contains(&effect) {
                found.push(format!("the switch of the {}", step.name()));
            }
            found.extend(
                settings::Param::ALL
                    .into_iter()
                    .filter(|p| p.effect() == effect && self.sound.get(*p) != other.sound.get(*p))
                    .map(|p| format!("{} of the {}", p.spec().label, step.name())),
            );
        }
        let (a, b) = (&self.studio, &other.studio);
        for (name, same) in [
            ("the switch of all steps on this computer", a.on == b.on),
            ("the De-noise step", a.clean == b.clean),
            ("the De-esser", a.deess == b.deess),
            ("the Equaliser", a.eq == b.eq),
            ("the Steady step", a.steady == b.steady),
        ] {
            if !same {
                found.push(name.to_owned());
            }
        }
        found
    }
}

/// Changes closer together than this are undone in one step, such as the turn of a dial.
const ONE_CHANGE: Duration = Duration::from_millis(900);
const UNDO_STEPS: usize = 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputField {
    PresetName,
    /// Another name for a saved sound.
    SoundName,
    /// The name of a past call.
    CallName,
    PadName,
    MarkerLabel,
    Bookmark,
    RecordingName,
    CallApp,
    Search,
    /// The name of a recording to find.
    Library,
    /// The past call to find.
    Calls,
    /// The panel of Ctrl+K.
    Find,
    Term,
    /// Only the dictated passages kept in this session.
    Passages,
    /// Words of a dictated passage.
    Mend,
    /// The number of a dial.
    Value,
}

/// A number being typed for a dial, and where on the window.
pub(crate) struct Typed {
    pub control: Control,
    pub text: String,
    pub at: gpui::Point<Pixels>,
}

/// Something that needs a second click.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Confirm {
    DeleteRecording(PathBuf),
    DeleteModel,
    ClearPad(u8),
    ResetMixer,
    ClearCalls,
    /// The past call that started then.
    ForgetCall(u64),
    ForgetSound(String),
    /// The voice set-up, while an app hears it.
    TuneInCall,
    /// The take for comparing sounds, while an app hears it.
    TakeInCall,
    /// Stop taking notes and throw them away.
    DropNotes,
    Install,
}

#[derive(Clone, Copy)]
pub struct Peak {
    pub level: f32,
    pub held: f32,
    since: Instant,
}

/// Meter readings as their needles show them: following, not jumping.
#[derive(Default)]
pub struct Needles {
    pub gate: f32,
    pub compressor: f32,
    pub clean: f32,
    pub deess: f32,
    pub steady: f32,
}

pub enum Assist {
    Idle,
    Listening,
    Done(String),
}

/// A `recording.json` that a crash or a hand damaged can say anything. The pages draw scales and waves from these
/// numbers, and a length of 1e300 seconds made them ask for memory without end.
fn sane(mut entry: RecordingEntry) -> RecordingEntry {
    /// A week. No recording is longer, and every scale can be drawn for it.
    const LONGEST: f64 = 7.0 * 24.0 * 3600.0;
    let within = |secs: f64, most: f64| if secs.is_finite() { secs.clamp(0.0, most) } else { 0.0 };
    entry.duration_secs = within(entry.duration_secs, LONGEST);
    // Not to the length: a recording that was cut off has a length of 0 until its sound is looked at.
    for marker in &mut entry.markers {
        marker.time_secs = within(marker.time_secs, LONGEST);
    }
    for peak in &mut entry.peaks {
        *peak = if peak.is_finite() { peak.clamp(0.0, 1.0) } else { 0.0 };
    }
    entry.loudness = entry.loudness.filter(|l| l.is_finite());
    entry.levelled_db = entry.levelled_db.filter(|l| l.is_finite());
    entry
}

pub struct MicApp {
    pub(crate) workers: Workers,
    pub(crate) connected: bool,
    pub(crate) state: State,
    pub(crate) settings: Settings,
    pub(crate) edited: Option<Instant>,
    pub(crate) studio: Studio,
    pub(crate) studio_edited: Option<Instant>,
    pub(crate) studio_meters: StudioMeters,
    /// The pitches of the last ten seconds or so of talking, which stay in a pause.
    pub(crate) usual: Vec<f32>,
    /// The point of the equaliser that the dials turn.
    pub(crate) band: usize,
    pub(crate) trail: Shared<Trail>,
    /// What the live pictures keep from one frame to the next.
    pub(crate) way: Shared<Screen>,
    pub(crate) tube: Shared<Screen>,
    pub(crate) needles: Needles,
    pub(crate) history: Shared<History>,
    /// The voice as it is now, under the steps.
    pub(crate) live_land: Shared<Land>,
    /// Whether the live voice stands open under the open step. Each window starts with it closed.
    pub(crate) voice_open: bool,
    undo: Vec<(Whole, Option<String>)>,
    redo: Vec<(Whole, Option<String>)>,
    changed_at: Option<Instant>,
    /// The user's sound, while the plain mic is heard in its place.
    pub(crate) kept: Option<Whole>,
    /// The saved sound to compare with. None is the plain mic.
    /// How far the mic check has played, from 0 to 1.
    pub(crate) check_played: Option<f32>,
    /// The saved sound that was used last.
    pub(crate) base: Option<String>,
    /// The next frame of the live pictures.
    frame: Option<Task<()>>,
    started: Instant,
    drawn: Instant,
    pub(crate) mixer: Mixer,
    mixer_edited: Option<Instant>,
    pub(crate) pads: Pads,
    pads_edited: Option<Instant>,
    pub(crate) calls: CallSettings,
    calls_edited: Option<Instant>,
    pub(crate) call: Option<Call>,
    pub(crate) level_check: Option<crate::call_check::Check>,
    pub(crate) call_known: bool,
    pub(crate) history_loaded: bool,
    pub(crate) history_error: Option<String>,
    pub(crate) past_calls: Vec<PastCall>,
    /// The past call that is open, by when it started.
    pub(crate) selected_call: Option<u64>,
    pub(crate) call_settings_open: bool,
    pub(crate) all_calls: bool,
    call_app: String,
    pub(crate) page: Page,
    /// The step of the voice's way that is open on the Sound page.
    pub(crate) step: Step,
    pub(crate) active_mix: Mix,
    /// Whether the user has explicitly picked a mix on the Mixer page.
    pub(crate) mix_chosen: bool,
    /// Prevents switching mixes under the user's hand while the Mixer page stays open.
    mix_settled: bool,
    /// The microphone whose sound the Mic page shows.
    pub(crate) sound_of: Source,
    pub(crate) bank: u8,
    pub(crate) selected_pad: u8,
    /// The pad under a pressed mouse button.
    pub(crate) held_pad: Option<u8>,
    /// When this window last asked for a recording.
    pub(crate) recorded_at: Cell<Option<Instant>>,
    /// The pads that number keys hold down.
    pub(crate) key_pads: BTreeSet<u8>,
    /// What the pads' files hold, by file.
    pub(crate) pad_sounds: BTreeMap<PathBuf, PadSound>,
    pub(crate) recordings: Vec<RecordingEntry>,
    pub(crate) recordings_loaded: bool,
    pub(crate) recordings_error: Option<String>,
    pub(crate) selected_recording: Option<PathBuf>,
    /// Another recording was opened while one is being made, so the Library shows that and not the one being made.
    pub(crate) beside_take: bool,
    pub(crate) library_search: String,
    pub(crate) library_kind: recordings_view::Kind,
    /// What the search box finds in the words of all recordings.
    pub(crate) finding: Finding,
    /// The panel of Ctrl+K, while it is open.
    pub(crate) find: Option<find_view::Finder>,
    pub(crate) lab: Lab,
    pub(crate) tracks: Tracks,
    pub(crate) export_preset: ExportPreset,
    pub(crate) export_format: ExportFormat,
    pub(crate) copies: crate::copies::Copies,
    marker_label: String,
    pub(crate) renaming: Option<String>,
    pub(crate) reading: Reading,
    pub(crate) edits: Edits,
    /// A name or term being typed for the vocabulary.
    term: String,
    /// The dictated passage in which words are being put right.
    pub(crate) mending: Option<crate::dictation_view::Mending>,
    pub(crate) dictation: dictation_view::Session,
    pub(crate) show_keys: bool,
    /// The first words of recordings that were written down.
    pub(crate) openings: std::collections::HashMap<PathBuf, String>,
    /// What each call with a text left to do, and whether the list of it is put away until the window closes.
    pub(crate) to_do: std::collections::HashMap<PathBuf, Vec<crate::followup_view::Open>>,
    pub(crate) back_hidden: bool,
    /// The name or the first words of a past call to find.
    pub(crate) call_search: String,
    /// The list of recordings shows in the place of the open one, in a narrow window.
    pub(crate) list_open: bool,
    /// The steps of a firmware update are shown although nothing is new.
    pub(crate) update_tool: bool,
    pub(crate) facts: firmware_view::Facts,
    pub(crate) facts_generation: u64,
    reading_facts: bool,
    /// Only show problems in the recent log on Settings.
    /// Whether the log is shown with more than its problems, once the user chose that.
    pub(crate) log_all: Option<bool>,
    pub(crate) show_log: bool,
    /// Where the log was saved, or why not.
    pub(crate) log_saved: Option<Result<String, String>>,
    /// When the newest version was last looked up, in seconds since 1970.
    pub(crate) checked: Option<u64>,
    /// The copy button that was just pressed.
    pub(crate) copied: Option<SharedString>,
    pub(crate) firmware_check: Option<Result<FirmwareCheck, String>>,
    /// The firmware step running now, or the last one.
    pub(crate) firmware_task: Option<(FirmwareTask, Progress)>,
    pub(crate) rehearsed: bool,
    pub(crate) gain: Option<f32>,
    gain_edited: Option<Instant>,
    pub(crate) assist: Assist,
    pub(crate) output: Peak,
    /// The mic's own meter, for the header.
    pub(crate) gate: [Peak; 2],
    pub(crate) compressor: [Peak; 2],
    pub(crate) channel_meters: BTreeMap<String, [Peak; 2]>,
    /// The last minute of every channel and every mix of the mixer.
    pub(crate) lanes: Shared<BTreeMap<String, Minute>>,
    /// Channels of the mixer that were opened by hand or by a program, until the page is left, and those folded away.
    pub(crate) opened: std::cell::RefCell<std::collections::BTreeSet<String>>,
    pub(crate) folded: std::cell::RefCell<std::collections::BTreeSet<String>>,
    pub(crate) mix_meters: BTreeMap<Mix, [Peak; 2]>,
    /// How the pages whose faders and pictures take the height that is left fit the window.
    pub(crate) mixer_fit: crate::page::Fitted,
    pub(crate) pads_fit: crate::page::Fitted,
    pub(crate) presets: BTreeMap<String, Preset>,
    pub(crate) naming: Option<String>,
    /// A sound that gets another name, and what is typed so far.
    pub(crate) renaming_sound: Option<(String, String)>,
    /// When the past call being named started, and the name so far.
    pub(crate) naming_call: Option<(u64, String)>,
    pub(crate) comparing: Option<Comparison>,
    /// Seconds into the take that are heard now.
    pub(crate) compare_played: Option<f32>,
    /// The sound from before the set-up, to compare the new one with.
    pub(crate) before_tune: Option<Whole>,
    /// The mic check plays only the chosen point of the equaliser, and what the service was told of it.
    pub(crate) solo: bool,
    /// The mic check was asked for and has not started.
    pub(crate) solo_waits: bool,
    soloed: Option<[f64; 2]>,
    /// The picture of the equaliser shows 12 dB up and down, where 6 is enough for most voices.
    pub(crate) eq_far: bool,
    pub(crate) active_input: Option<InputField>,
    pub(crate) typed: Option<Typed>,
    /// The whole text of that field is marked, and the next key replaces it.
    all_marked: bool,
    pub(crate) input_focus: FocusHandle,
    /// Has the keyboard while no button and no field has it, so that keys reach the page.
    pub(crate) ground: FocusHandle,
    pub(crate) problem: Option<String>,
    pub(crate) grab: Option<Grab>,
    /// The control the mouse wheel turns.
    pub(crate) wheel: Option<Control>,
    pub(crate) menu: Option<SharedString>,
    pub(crate) confirm: Option<Confirm>,
    /// Only this window's explicit "Start in private" may start a take or setup on acknowledgement.
    pub(crate) awaiting_private: Option<Confirm>,
}

fn recent(at: Option<Instant>) -> bool {
    at.is_some_and(|t| t.elapsed() < LOCAL_EDIT)
}

impl Peak {
    pub fn new() -> Self {
        Self {
            level: SILENT,
            held: SILENT,
            since: Instant::now(),
        }
    }

    fn update(&mut self, peak: f32) {
        self.level = crate::controls::decibels(peak);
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
            studio: Studio::default(),
            studio_edited: None,
            studio_meters: StudioMeters::default(),
            usual: Vec::new(),
            band: 1,
            trail: Rc::new(RefCell::new(Trail::new())),
            way: hero::screen(),
            tube: hero::screen(),
            needles: Needles::default(),
            history: Rc::default(),
            live_land: Rc::new(RefCell::new(Land::live())),
            voice_open: false,
            undo: Vec::new(),
            redo: Vec::new(),
            changed_at: None,
            kept: None,
            check_played: None,
            base: None,
            frame: None,
            started: Instant::now(),
            drawn: Instant::now(),
            mixer: Mixer::default().complete(),
            mixer_edited: None,
            pads: Pads::new(),
            pads_edited: None,
            calls: CallSettings::default(),
            calls_edited: None,
            call: None,
            level_check: None,
            call_known: false,
            history_loaded: false,
            history_error: None,
            past_calls: Vec::new(),
            selected_call: None,
            call_settings_open: false,
            all_calls: false,
            call_app: String::new(),
            page: Page::Mic,
            step: Step::Compressor,
            active_mix: Mix::Stream,
            mix_chosen: false,
            mix_settled: false,
            sound_of: Source::Xdm100,
            bank: 0,
            selected_pad: 0,
            held_pad: None,
            recorded_at: Cell::default(),
            key_pads: BTreeSet::new(),
            pad_sounds: BTreeMap::new(),
            recordings: Vec::new(),
            recordings_loaded: false,
            recordings_error: None,
            selected_recording: None,
            beside_take: false,
            library_search: String::new(),
            library_kind: recordings_view::Kind::All,
            finding: Finding::new(),
            find: None,
            lab: Lab::new(),
            tracks: Tracks::Stereo,
            export_preset: ExportPreset::Spotify,
            export_format: ExportFormat::Mp3 { kbps: 320 },
            copies: Default::default(),
            marker_label: String::new(),
            renaming: None,
            reading: Reading::new(),
            edits: Edits::new(),
            term: String::new(),
            mending: None,
            dictation: Default::default(),
            show_keys: false,
            openings: Default::default(),
            to_do: Default::default(),
            back_hidden: false,
            call_search: String::new(),
            list_open: false,
            update_tool: false,
            facts: Default::default(),
            facts_generation: 0,
            reading_facts: false,
            log_all: None,
            show_log: false,
            log_saved: None,
            checked: None,
            copied: None,
            firmware_check: None,
            firmware_task: None,
            rehearsed: false,
            gain: None,
            gain_edited: None,
            assist: Assist::Idle,
            output: Peak::new(),
            gate: [Peak::new(); 2],
            compressor: [Peak::new(); 2],
            channel_meters: BTreeMap::new(),
            lanes: Rc::default(),
            mixer_fit: Default::default(),
            opened: Default::default(),
            folded: Default::default(),
            pads_fit: Default::default(),
            mix_meters: BTreeMap::new(),
            presets,
            naming: None,
            renaming_sound: None,
            naming_call: None,
            before_tune: None,
            solo: false,
            solo_waits: false,
            soloed: None,
            eq_far: false,
            comparing: None,
            compare_played: None,
            active_input: None,
            typed: None,
            all_marked: false,
            input_focus: cx.focus_handle(),
            ground: cx.focus_handle(),
            problem,
            grab: None,
            wheel: None,
            menu: None,
            confirm: None,
            awaiting_private: None,
        }
    }

    pub(crate) fn clock(&self) -> f32 {
        self.started.elapsed().as_secs_f32()
    }

    fn move_needles(&mut self) {
        let since = std::mem::replace(&mut self.drawn, Instant::now()).elapsed().as_secs_f32();
        let part = 1.0 - (-since / 0.07).exp();
        let taken = |[before, after]: [Peak; 2]| {
            if before.level < -60.0 { 0.0 } else { (before.level - after.level).max(0.0) }
        };
        let studio = &self.studio_meters;
        let to = if self.sound_of == Source::Xdm100 {
            // Where the words and the picture of the step stand too.
            let past = self.history.borrow();
            Step::ALL.map(|step| step.did(&past))
        } else {
            let mut to = [0.0; 10];
            to[..2].copy_from_slice(&[taken(self.gate), taken(self.compressor)]);
            to[4] = studio.clean;
            to[5] = studio.deess;
            to[7] = studio.steady;
            to
        };
        let n = &mut self.needles;
        for (needle, to) in [
            (&mut n.gate, to[0]),
            (&mut n.compressor, to[1]),
            (&mut n.clean, to[4]),
            (&mut n.deess, to[5]),
            (&mut n.steady, to[7]),
        ] {
            *needle += (to - *needle) * part;
        }
    }

    pub fn receive(&mut self, update: Update, cx: &mut Context<Self>) {
        let readings = matches!(update, Update::Meters(..));
        match update {
            Update::Connected(on) => {
                self.connected = on;
                if on {
                    self.watch_sound();
                } else {
                    self.state.mic = None;
                    self.state.recorder = Default::default();
                    self.awaiting_private = None;
                    self.state.listener_status = xdm100_core::ipc::ListenerStatus::Checking;
                    self.state.listeners.clear();
                    self.state.apps.clear();
                    self.state.aside = None;
                    self.state.library_version = 0;
                    self.state.moving_to_trash = None;
                    self.recordings_loaded = false;
                    self.edits.disconnected();
                    self.copies.disconnected();
                    self.call = None;
                    self.call_known = false;
                    self.history_loaded = false;
                    self.history_error = None;
                    self.confirm = None;
                    self.history.borrow_mut().clear();
                }
            }
            Update::Service(Event::State(state)) => {
                if self.level_check.is_some() {
                    if self.state.settings.sound != state.settings.sound {
                        self.interrupt_level_check("The mic sound changed. Check again with the new settings.");
                    } else if self.state.studio != state.studio && (self.state.studio.is_active() || state.studio.is_active()) {
                        self.interrupt_level_check("Studio changed. Check again with the new settings.");
                    } else if state.studio.is_active() && self.state.aside != state.aside {
                        // Private and public sound use separate Studio processors.
                        self.interrupt_level_check("Mic privacy changed. Start the check again.");
                    }
                }
                if !recent(self.edited) {
                    self.settings = state.settings.clone();
                }
                if !recent(self.studio_edited) {
                    self.studio = state.studio.clone();
                }
                // Another window, or a call that starts, can end what everyone hears for a while.
                if !recent(self.edited) && !recent(self.studio_edited) {
                    self.kept = state.own.clone().map(|own| Whole { sound: own.sound, studio: own.studio.unwrap_or_default() });
                }
                if !recent(self.mixer_edited) {
                    self.mixer = state.mixer.clone();
                    if self.sound_of != Source::Xdm100
                        && self.mixer.channel(&self.sound_of).is_none()
                    {
                        self.sound_of = Source::Xdm100;
                    }
                }
                if !recent(self.pads_edited) {
                    self.pads = state.pads.clone();
                }
                if !recent(self.calls_edited) {
                    self.calls = state.calls.clone();
                }
                let done = |tune: &Option<Tune>| matches!(tune, Some(Tune::Done(_)));
                let ready = done(&state.tune) && !done(&self.state.tune);
                // A recording that starts is shown, whatever was open.
                if state.recorder.recording && !self.state.recorder.recording {
                    self.beside_take = false;
                }
                self.dictation.keep(&state.words);
                let before = &self.state.keeping_up;
                if self.page == Page::Firmware && (state.keeping_up.breaks > before.breaks || state.keeping_up.noisy > before.noisy) {
                    self.read_facts(true, cx);
                }
                if self.state.aside.is_some() && state.aside.is_none() {
                    self.awaiting_private = None;
                }
                if state.library_version < xdm100_core::ipc::LIBRARY_VERSION || state.moving_to_trash.is_some()
                    || matches!(&self.confirm, Some(Confirm::DeleteRecording(dir)) if state.recorder.dir.as_ref() == Some(dir))
                {
                    self.confirm.take_if(|c| matches!(c, Confirm::DeleteRecording(_)));
                }
                self.state = state;
                if self.page == Page::Mixer && !self.mix_chosen && !self.mix_settled {
                    self.settle_mix();
                }
                self.find_base();
                // It starts on the old sound, so that whoever listens keeps hearing it until the new one is wanted.
                if ready {
                    self.hear_before(true, cx);
                }
                self.follow_compare(cx);
                self.follow_aside(cx);
                self.hear_position(cx);
            }
            // The reader of the socket gives these their time.
            Update::Service(Event::Meters(_)) => {}
            Update::Meters(meters, at) => {
                if meters.compare.is_some() || meters.check.is_some() || meters.taste.is_some() {
                    // Playback may start and stop between two frames.
                    self.interrupt_level_check("Playback interrupted the check. Try again when it’s quiet.");
                } else {
                    self.hear_level_check(at, &meters);
                }
                let make_up = if Step::Compressor.is_on(self) { self.sound().get(xdm100_core::settings::Param::CompressorGain) as f32 } else { 0.0 };
                self.history.borrow_mut().make_up = make_up;
                self.history.borrow_mut().hear(&meters, at);
                self.output.update(meters.output);
                for (peaks, read) in [
                    (&mut self.gate, meters.gate),
                    (&mut self.compressor, meters.compressor),
                ] {
                    for (peak, read) in peaks.iter_mut().zip(read.unwrap_or_default()) {
                        peak.update(read);
                    }
                }
                let [before, after] = meters.studio.peaks;
                self.trail.borrow_mut().hear(before, after);
                if matches!(self.page, Page::Mic | Page::Calls | Page::Dictation) {
                    self.live_land.borrow_mut().hear(&meters.studio);
                }
                if self.page == Page::Voice {
                    self.lab.land.borrow_mut().hear(&meters.studio);
                }
                self.hear_taste(meters.taste);
                self.check_played = meters.check;
                self.follow_solo();
                self.compare_played = meters.compare;
                self.studio_meters = meters.studio;
                let now = &self.studio_meters;
                if now.peaks[1] > -36.0 && now.voice > 0.5 || now.peaks[1] > -24.0 {
                    if self.usual.len() == now.after.len() {
                        self.usual.iter_mut().zip(&now.after).for_each(|(usual, db)| *usual += (db - *usual) * 0.005);
                    } else {
                        self.usual = now.after.clone();
                    }
                }
                {
                    let mut lanes = self.lanes.borrow_mut();
                    let mixes = || meters.mixes.iter().map(|(mix, peaks)| (crate::mixer_view::mix_lane(*mix), peaks));
                    lanes.retain(|key, _| meters.channels.contains_key(key) || mixes().any(|(mix, _)| mix == *key));
                    for (key, [left, right]) in mixes() {
                        lanes.entry(key).or_default().hear(crate::controls::decibels(left.max(*right)), at);
                    }
                    for (key, [left, right]) in &meters.channels {
                        lanes.entry(key.clone()).or_default().hear(crate::controls::decibels(left.max(*right)), at);
                    }
                }
                update_all(&mut self.channel_meters, meters.channels);
                update_all(&mut self.mix_meters, meters.mixes);
            }
            Update::Service(Event::Recordings(list)) => {
                let list: Vec<RecordingEntry> = list.into_iter().map(sane).collect();
                let first = !self.recordings_loaded;
                self.recordings_loaded = true;
                self.recordings_error = None;
                let present: BTreeSet<_> = list.iter().map(|r| &r.dir).collect();
                self.openings.retain(|dir, _| present.contains(dir));
                self.to_do.retain(|dir, _| present.contains(dir));
                self.edits.retain(|dir| present.contains(dir));
                self.copies.retain(|dir| present.contains(dir));
                let newest = |list: &[RecordingEntry]| list.first().map(|r| r.dir.clone());
                let chosen = self.selected_recording.as_ref();
                // A recording that just finished is the one to look at.
                if list.first().is_some_and(|entry| !self.recordings.iter().any(|r| r.dir == entry.dir))
                    || !list.iter().any(|r| Some(&r.dir) == chosen)
                {
                    self.select_recording(newest(&list), cx);
                    // Nobody chose that one.
                    self.beside_take = false;
                } else if first {
                    self.open_transcript();
                }
                self.recordings = list;
                self.read_openings(cx);
                self.look_at_voice();
                self.follow_call(cx);
                self.ask_said();
                self.find_library_changed();
            }
            Update::Service(Event::RecordingsError(error)) => self.recordings_error = Some(error),
            Update::Service(Event::CutsSaved { dir, edit, error }) => self.edits.answer(&dir, edit, error),
            Update::Service(Event::TranscriptError { dir, error }) => self.transcript_error(dir, error),
            Update::Service(Event::ExportResult { id, output, error }) => {
                if let Some(id) = id {
                    self.copies.answer(id, output, error);
                }
            }
            Update::Service(Event::Call(call)) => {
                self.call_known = true;
                if call.is_none() && self.confirm == Some(Confirm::DropNotes) {
                    self.confirm = None;
                }
                // A call that starts is the one to look at.
                if self.call.is_none() && call.is_some() {
                    self.selected_call = None;
                }
                self.call = call;
            }
            Update::Service(Event::PastCalls(calls)) => {
                self.history_loaded = true;
                self.history_error = None;
                let newest = |calls: &[PastCall]| calls.first().map(|c| c.started_unix);
                // A call that just ended is the one to look at.
                if newest(&calls) != newest(&self.past_calls) {
                    self.selected_call = None;
                }
                self.past_calls = calls;
                self.follow_call(cx);
            }
            Update::Service(Event::CallHistoryError(error)) => {
                self.history_error = Some(error);
            }
            Update::Service(Event::Transcript { dir, transcript }) => {
                if self.recordings_loaded && !self.recordings.iter().any(|r| r.dir == dir) {
                    return;
                }
                if let Some(transcript) = &transcript {
                    self.openings.extend(recordings_view::opening(transcript).map(|words| (dir.clone(), words)));
                    self.to_do.insert(dir.clone(), crate::followup_view::open_ones(transcript));
                    self.text_is_there(&dir);
                } else {
                    self.openings.remove(&dir);
                    self.to_do.remove(&dir);
                }
                self.receive_transcript(dir, transcript, cx);
            }
            Update::Service(Event::FoundSaid(found)) => {
                self.find_hears(&found);
                self.receive_said(found);
            }
            Update::Service(Event::PadSounds(sounds)) => self.pad_sounds = sounds,
            Update::Service(Event::Study(study)) => self.receive_study(*study),
            Update::Gain(gain) => {
                if !recent(self.gain_edited) {
                    if self.gain != gain {
                        self.interrupt_level_check("The gain changed. Check again at the new level.");
                    }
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
            Update::FirmwareCheck(result) => {
                let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
                self.checked = now.ok().filter(|_| result.is_ok()).map(|t| t.as_secs());
                self.firmware_check = Some(result);
            }
            Update::FirmwareProgress(task, progress) => {
                if task == FirmwareTask::Rehearse && progress.done {
                    self.rehearsed = progress.error.is_none();
                }
                self.firmware_task = Some((task, progress));
            }
        }
        if !readings {
            self.guard_level_check();
        }
        // While pictures move, the next one shows the new readings anyway.
        if !(readings && self.frame.is_some()) {
            cx.notify();
        }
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

    pub(crate) fn whole(&self) -> Whole {
        Whole { sound: self.settings.sound.clone(), studio: self.studio.clone() }
    }

    /// The user's sound, also while everyone hears another one to compare.
    pub(crate) fn in_use(&self) -> Whole {
        self.kept.clone().unwrap_or_else(|| self.whole())
    }

    /// Call before a change, so that it can be undone.
    fn remember(&mut self, cx: &mut Context<Self>) {
        // A drag is one change, however long it takes.
        if self.changed_at.is_none_or(|at| at.elapsed() > ONE_CHANGE && !cx.has_active_drag()) {
            let now = self.in_use();
            if self.undo.last().is_none_or(|(last, _)| *last != now) {
                self.undo.push((now, self.base.clone()));
            }
            if self.undo.len() > UNDO_STEPS {
                self.undo.remove(0);
            }
        }
        // Turning something while the plain mic is heard makes a new sound from there.
        if self.kept.is_some() {
            self.put(self.whole(), cx);
        }
        self.redo.clear();
        self.changed_at = Some(Instant::now());
    }

    /// Use this sound from now on, and save it.
    fn put(&mut self, whole: Whole, cx: &mut Context<Self>) {
        // First, or the service takes one that is the same as what everyone hears for the change of something else.
        if self.kept.take().is_some() {
            self.send(Request::Try(None));
        }
        self.show(whole, cx);
        self.send(Request::Set(self.settings.clone()));
        self.send(Request::SetStudio(self.studio.clone()));
    }

    /// Everyone hears this for a while, and the user's own stays saved. `None` brings that back.
    fn lend(&mut self, whole: Option<Whole>, cx: &mut Context<Self>) {
        let other = whole.clone().map(|whole| Preset { sound: whole.sound, studio: Some(whole.studio) });
        let own = self.in_use();
        self.kept = whole.is_some().then(|| own.clone());
        self.show(whole.unwrap_or(own), cx);
        self.send(Request::Try(other));
    }

    fn show(&mut self, whole: Whole, cx: &mut Context<Self>) {
        self.settings.sound = whole.sound;
        self.edited = Some(Instant::now());
        self.studio = whole.studio;
        self.studio_edited = Some(Instant::now());
        self.changed_at = None;
        self.find_base();
        cx.notify();
    }

    /// What an undo or a redo would change, for its tooltip.
    pub(crate) fn going_back(&self, forward: bool) -> Option<String> {
        let (to, base) = if forward { self.redo.last() } else { self.undo.last() }?;
        if *base != self.base
            && let Some(name) = base
        {
            return Some(format!("back to the sound \"{name}\""));
        }
        let now = self.in_use();
        Some(match now.differences(to).as_slice() {
            [] => "the last change".into(),
            [one] => one.clone(),
            [one, more @ ..] => format!("{one} and {} more", more.len()),
        })
    }

    pub(crate) fn go_back(&mut self, forward: bool, cx: &mut Context<Self>) {
        // A set-up and a take listen to the plain mic, and what is changed under them would not be heard.
        if sound_view::setting_up(self) || self.state.compare.recording.is_some() {
            return;
        }
        let now = self.in_use();
        let (from, to) = if forward { (&mut self.redo, &mut self.undo) } else { (&mut self.undo, &mut self.redo) };
        let Some((whole, base)) = from.pop() else { return };
        to.push((now, std::mem::replace(&mut self.base, base)));
        self.put(whole, cx);
    }

    /// Let everyone hear the plain mic for a moment, and then the user's sound again.
    pub(crate) fn hear_plain(&mut self, plain: bool, cx: &mut Context<Self>) {
        match (plain, self.kept.is_some()) {
            (true, false) => {
                let mut plain = self.whole();
                plain.sound.enabled.clear();
                plain.studio.on = false;
                self.lend(Some(plain), cx);
            }
            (false, true) => self.lend(None, cx),
            _ => {}
        }
    }

    /// Hear the sound from before the set-up, or the new one again.
    pub(crate) fn hear_before(&mut self, before: bool, cx: &mut Context<Self>) {
        match (before, self.kept.is_some(), self.before_tune.clone()) {
            (true, false, Some(old)) => self.lend(Some(old), cx),
            (false, true, _) => self.lend(None, cx),
            _ => {}
        }
    }

    /// The programs that hear the mic, each once, however many streams it opens.
    pub(crate) fn hearing(&self) -> Vec<&str> {
        if self.private() { vec![] } else { self.listening() }
    }

    /// The call going on hears another microphone, so nothing of the XDM-100 reaches it.
    pub(crate) fn call_elsewhere(&self) -> bool {
        self.call.as_ref().is_some_and(|call| call.other_mic.is_some())
    }

    pub(crate) fn muted(&self) -> bool {
        self.state.mic.as_ref().is_some_and(|m| m.muted)
    }

    pub(crate) fn sound_names(&self) -> Vec<String> {
        let own = self.presets.keys().cloned();
        own.chain(settings::builtin_presets().map(|(name, _)| name.to_owned())).collect()
    }

    pub(crate) fn saved(&self, name: &str) -> Option<Whole> {
        let own = self.presets.get(name).map(|p| Whole {
            sound: p.sound.clone(),
            studio: p.studio.clone().unwrap_or_else(|| self.studio.clone()),
        });
        own.or_else(|| {
            let (_, p) = settings::builtin_presets().into_iter().find(|(n, _)| *n == name)?;
            // Without studio sound its dials stay as they are, for when it is switched on again.
            let studio = p.studio.filter(|s| s.on).unwrap_or_else(|| Studio { on: false, ..self.studio.clone() });
            Some(Whole { sound: p.sound, studio })
        })
    }

    fn find_base(&mut self) {
        if self.kept.is_some() {
            return;
        }
        let now = self.whole();
        let same = |name: &String| self.saved(name).is_some_and(|w| w == now);
        if self.base.as_ref().is_some_and(same) {
            return;
        }
        if let Some(name) = self.sound_names().into_iter().find(same) {
            self.base = Some(name);
        }
    }

    /// The sound in use, and whether it has been changed since it was saved.
    pub(crate) fn sound_name(&self) -> (String, bool) {
        // The set-up listens to the plain mic for a moment, which is not a change of the sound.
        if let (Some(Tune::Quiet { .. } | Tune::Speak { .. }), Some(name)) = (&self.state.tune, &self.base) {
            return (name.clone(), false);
        }
        let now = self.in_use();
        match self.base.as_ref().and_then(|name| Some((name, self.saved(name)?))) {
            Some((name, saved)) => (name.clone(), saved != now),
            None => (crate::compare_view::UNSAVED.into(), false),
        }
    }

    pub(crate) fn use_sound(&mut self, name: &str, cx: &mut Context<Self>) {
        if let Some(whole) = self.saved(name) {
            self.use_whole(whole, Some(name.to_owned()), cx);
        }
    }

    /// Without a name it is a sound that is not saved.
    pub(crate) fn use_whole(&mut self, whole: Whole, name: Option<String>, cx: &mut Context<Self>) {
        self.changed_at = None;
        self.remember(cx);
        self.base = name.or(self.base.take());
        self.put(whole, cx);
    }

    /// Save the sound as it is now under this name.
    pub(crate) fn save_sound(&mut self, name: String, cx: &mut Context<Self>) {
        let now = self.in_use();
        self.presets.insert(name.clone(), Preset { sound: now.sound, studio: Some(now.studio) });
        self.base = Some(name);
        self.store_presets(cx);
    }

    pub(crate) fn edit_studio(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Studio)) {
        self.remember(cx);
        change(&mut self.studio);
        self.studio_edited = Some(Instant::now());
        self.send(Request::SetStudio(self.studio.clone()));
        cx.notify();
    }

    pub(crate) fn edit_band(
        &mut self,
        band: usize,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut Band),
    ) {
        self.edit_studio(cx, |s| {
            // Moving a point that is off asks for it.
            s.eq.bands[band].on = true;
            change(&mut s.eq.bands[band]);
            studio_view::switch(s, |s| s.eq.on = true);
        });
    }

    /// Tell the service which point of the equaliser the mic check plays by itself.
    fn follow_solo(&mut self) {
        let checking = self.state.check.is_some();
        self.solo_waits &= !checking && self.solo;
        self.solo &= (checking || self.solo_waits) && self.page == Page::Mic && self.step == crate::sound_view::Step::Equaliser;
        let wanted = (self.solo && checking).then(|| studio_view::reach_of(&self.studio.eq.bands[self.band], self.band));
        if wanted != self.soloed {
            self.send(Request::Solo(wanted));
            self.soloed = wanted;
        }
    }

    /// The spectra cost some work, so the service sends them only to the pages that draw them.
    pub(crate) fn watch_sound(&self) {
        let drawn = match self.page {
            Page::Mic | Page::Calls | Page::Dictation => true,
            Page::Voice => self.lab.live,
            Page::Mixer | Page::Pads | Page::Recordings | Page::Firmware => false,
        };
        self.send(Request::Spectrum(drawn));
    }

    /// Opens the Mixer on the mix that somebody hears. Who listens can be told a moment after the page is open.
    fn settle_mix(&mut self) {
        if let Some(mix) = mixer_view::preferred_mix(self) {
            self.active_mix = mix;
            self.mix_settled = true;
        }
    }

    pub(crate) fn edit_mixer(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Mixer)) {
        change(&mut self.mixer);
        // Whoever is working on a mix is not taken to another one.
        self.mix_settled = true;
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

    pub(crate) fn edit_calls(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut CallSettings)) {
        change(&mut self.calls);
        self.calls_edited = Some(Instant::now());
        self.send(Request::SetCalls(self.calls.clone()));
        cx.notify();
    }

    pub(crate) fn edit_words(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut WordsSettings)) {
        change(&mut self.state.words_settings);
        self.send(Request::SetWords(self.state.words_settings.clone()));
        cx.notify();
    }

    pub(crate) fn sound(&self) -> &Sound {
        if self.sound_of == Source::Xdm100 {
            &self.settings.sound
        } else {
            self.mixer
                .channel(&self.sound_of)
                .map_or(&self.settings.sound, |c| &c.sound)
        }
    }

    pub(crate) fn edit_sound(
        &mut self,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut Sound),
    ) {
        if self.sound_of == Source::Xdm100 {
            self.remember(cx);
            self.edit(cx, |s| change(&mut s.sound));
        } else {
            let src = self.sound_of.clone();
            self.edit_mixer(cx, |m| {
                if let Some(ch) = m.channels.iter_mut().find(|c| c.source == src) {
                    change(&mut ch.sound);
                }
            });
        }
    }

    pub(crate) fn select_recording(&mut self, dir: Option<PathBuf>, cx: &mut Context<Self>) {
        self.list_open = false;
        self.beside_take = dir.is_some() && self.state.recorder.recording;
        self.selected_recording = dir;
        self.renaming = None;
        self.confirm = None;
        self.open_transcript();
        self.look_at_voice();
        cx.notify();
    }

    pub(crate) fn recording(&self) -> Option<&RecordingEntry> {
        let dir = self.selected_recording.as_ref()?;
        self.recordings.iter().find(|r| &r.dir == dir)
    }

    pub(crate) fn library_supported(&self) -> bool {
        self.connected && self.state.library_version >= xdm100_core::ipc::LIBRARY_VERSION
    }

    pub(crate) fn send(&self, request: Request) {
        let _ = self.workers.service.send(request);
    }

    pub(crate) fn start_recording(&self, tracks: Tracks, name: Option<String>) {
        self.recorded_at.set(Some(Instant::now()));
        self.send(Request::RecordStart { tracks, name });
    }

    /// Stop stands where Record was, so the second click of a double click would end a recording that has just begun.
    pub(crate) fn stop_recording(&self) -> bool {
        let done = self.recorded_at.get().is_none_or(|at| at.elapsed() > Duration::from_millis(500));
        if done {
            self.send(Request::RecordStop);
        }
        done
    }

    pub fn open_page(&mut self, page: Page, cx: &mut Context<Self>) {
        if page != Page::Calls {
            self.level_check = None;
        }
        if self.lab.playing && page != Page::Voice {
            self.play_taste(false, cx);
        }
        if page != Page::Mic {
            self.close_compare(cx);
        }
        self.page = page;
        self.opened.borrow_mut().clear();
        self.watch_sound();
        self.menu = None;
        self.confirm = None;
        self.all_calls = false;
        match page {
            Page::Mixer => {
                self.send(Request::ListDevices);
                self.mix_settled = false;
                if self.connected && !self.mix_chosen {
                    self.settle_mix();
                }
            }
            Page::Recordings => {
                self.send(Request::ListRecordings);
                self.send(Request::ListCalls);
                self.open_transcript();
            }
            Page::Firmware => {
                let _ = self.workers.firmware.send(FirmwareRequest::Check);
                self.send(Request::ListRecordings);
                self.update_tool = false;
                self.log_saved = None;
                self.read_facts(false, cx);
            }
            Page::Calls => {
                self.send(Request::ListCalls);
                self.send(Request::ListRecordings);
                self.follow_call(cx);
            }
            Page::Voice => {
                self.send(Request::ListRecordings);
                self.open_transcript();
                self.look_at_voice();
            }
            Page::Mic | Page::Pads | Page::Dictation => {}
        }
        cx.notify();
    }

    pub(crate) fn firmware_busy(&self) -> bool {
        self.firmware_task.as_ref().is_some_and(|(_, p)| !p.done)
    }

    pub(crate) fn run_firmware(&mut self, task: FirmwareTask, cx: &mut Context<Self>) {
        if self.firmware_busy() {
            return;
        }
        self.confirm = None;
        self.firmware_task = Some((
            task,
            Progress {
                message: "Starting".into(),
                ..Progress::default()
            },
        ));
        let _ = self.workers.firmware.send(FirmwareRequest::Run(task));
        cx.notify();
    }

    /// Ask for one file, then hand it to `then`.
    pub(crate) fn choose_file(
        &mut self,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, PathBuf, &mut Context<Self>) + 'static,
    ) {
        let answer = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose a sound".into()),
        });
        cx.spawn(async move |this, cx| {
            let result = answer.await;
            let _ = this.update(cx, |app, cx| match result {
                Ok(Ok(Some(paths))) => {
                    if let Some(path) = paths.into_iter().next() {
                        then(app, path, cx);
                    }
                }
                Ok(Err(e)) => {
                    app.problem = Some(format!("The file picker did not open: {e:#}"));
                    cx.notify();
                }
                _ => {}
            });
        })
        .detach();
    }

    /// Put a sound on a pad, replacing what it did.
    pub(crate) fn load_pad(&mut self, id: u8, file: PathBuf, cx: &mut Context<Self>) {
        let name = file
            .file_stem()
            .map(|s| s.to_string_lossy().chars().take(30).collect())
            .unwrap_or_default();
        self.selected_pad = id;
        self.edit_pads(cx, |pads| {
            let colour = pads.get(&id).map_or(id % 8 + 1, |p| p.colour);
            let mut sample = match pads.remove(&id) {
                Some(Pad {
                    action: PadAction::Sound(sample),
                    ..
                }) => sample,
                _ => Sample::default(),
            };
            sample.file = file;
            pads.insert(
                id,
                Pad {
                    name,
                    colour,
                    action: PadAction::Sound(sample),
                },
            );
        });
    }

    /// Ask where to save something made from the open recording.
    pub(crate) fn ask_where(
        &mut self,
        extension: &str,
        label: Option<&str>,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Result<PathBuf, String>) + 'static,
    ) {
        let Some(entry) = self.recording() else { return };
        let suggested = format!("{}.{extension}", label.unwrap_or(&entry.name).replace(['/', ':'], "-"));
        let home = std::env::var_os("HOME").map_or_else(|| entry.dir.clone(), PathBuf::from);
        let folder = Some(home.join("Music")).filter(|m| m.is_dir()).unwrap_or(home);
        // GPUI's test picker retains only the directory.
        #[cfg(test)]
        { self.copies.suggested = Some(suggested.clone()); }
        let answer = cx.prompt_for_new_path(&folder, Some(&suggested));
        cx.spawn(async move |this, cx| {
            let result = answer.await;
            let _ = this.update(cx, |app, cx| {
                match result {
                    Ok(Ok(Some(output))) => then(app, Ok(output)),
                    Ok(Err(e)) => then(app, Err(format!("the file picker did not open: {e:#}"))),
                    _ => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn read_facts(&mut self, after_event: bool, cx: &mut Context<Self>) {
        self.facts_generation += 1;
        if cfg!(test) || self.reading_facts {
            return;
        }
        self.reading_facts = true;
        let mut generation = self.facts_generation;
        let mut previous = after_event.then(|| self.facts.clone());
        cx.spawn(async move |this, cx| {
            loop {
                // Give the journal time to index the line and collect any other breaks in this burst.
                if previous.is_some() {
                    cx.background_executor().timer(Duration::from_millis(350)).await;
                }
                let facts = cx.background_executor().spawn(async move {
                    if let Some(mut facts) = previous {
                        facts.refresh_log();
                        facts
                    } else {
                        firmware_view::Facts::read()
                    }
                }).await;
                let Ok(next) = this.update(cx, |app, cx| {
                    app.facts = facts;
                    cx.notify();
                    app.reading_facts = app.page == Page::Firmware && app.facts_generation != generation;
                    app.reading_facts.then(|| (app.facts_generation, app.facts.clone()))
                }) else { break };
                let Some((newer, facts)) = next else { break };
                generation = newer;
                previous = Some(facts);
            }
        }).detach();
    }

    /// Ask where to save what the service wrote down, and save it.
    pub(crate) fn save_log(&mut self, cx: &mut Context<Self>) {
        let home = std::env::home_dir().unwrap_or_default();
        let answer = cx.prompt_for_new_path(&home, Some("xdm100-log.txt"));
        cx.spawn(async move |this, cx| {
            let told = match answer.await {
                Ok(Ok(Some(output))) => {
                    let write = async move {
                        let log = firmware_view::log()?;
                        std::fs::write(&output, log).map_err(|e| format!("It could not be saved: {e}"))?;
                        Ok(format!("Saved as {}.", output.file_name().unwrap_or_default().to_string_lossy()))
                    };
                    cx.background_executor().spawn(write).await
                }
                Ok(Err(e)) => Err(format!("The file picker did not open: {e:#}")),
                _ => return,
            };
            let _ = this.update(cx, |app, cx| {
                app.log_saved = Some(told);
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn export(&mut self, cx: &mut Context<Self>) {
        self.export_audio(None, cx);
    }

    pub(crate) fn export_audio(&mut self, span: Option<[f64; 2]>, cx: &mut Context<Self>) {
        let Some(entry) = self.recording() else { return };
        let source = xdm100_core::ipc::CopySource::Audio {
            file: entry.mix_file.clone(), preset: self.export_target(), format: self.export_format,
        };
        self.save_copy(source, span, cx);
    }

    pub(crate) fn edit_sample(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Sample)) {
        self.edit_pad(cx, |pad| {
            if let PadAction::Sound(sample) = &mut pad.action {
                change(sample);
            }
        });
    }

    pub(crate) fn edit_pad(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Pad)) {
        let id = self.selected_pad;
        self.edit_pads(cx, |pads| {
            if let Some(pad) = pads.get_mut(&id) {
                change(pad);
            }
        });
    }

    /// Change the mixer's voice effects, or the selected pad's.
    pub(crate) fn edit_voice(
        &mut self,
        of_pad: bool,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut Voice),
    ) {
        if of_pad {
            self.edit_pad(cx, |pad| {
                if let PadAction::Voice { voice, .. } = &mut pad.action {
                    change(voice);
                }
            });
        } else {
            self.edit_mixer(cx, |m| change(&mut m.voice));
        }
    }

    pub(crate) fn flip_pedal(&mut self, of_pad: bool, pedal: Pedal, cx: &mut Context<Self>) {
        self.edit_voice(of_pad, cx, |voice| {
            let on = !pedal.is_on(voice);
            pedal.set_on(voice, on);
        });
    }

    /// Where a channel's fader stands in the mix on screen. `None` when it is left out of the mix.
    pub(crate) fn fader(&self, channel: usize) -> Option<f64> {
        let channel = self.mixer.channels.get(channel)?;
        let level = match (self.active_mix, channel.send(self.active_mix)) {
            (_, Send::Off) => return None,
            (Mix::Stream, _) => channel.level,
            (_, Send::Linked(_)) if channel.level <= FADER.min => FADER.min,
            (_, Send::Linked(offset)) => channel.level + offset,
            (_, Send::Unlinked(level)) => level,
        };
        Some(level.clamp(FADER.min, FADER.max))
    }

    fn set_fader(&mut self, channel: usize, level: f64, cx: &mut Context<Self>) {
        // 0 dB is where most faders belong, so it is easy to land on.
        let level = if level.abs() < 0.5 { 0.0 } else { level };
        let mix = self.active_mix;
        self.edit_mixer(cx, |m| {
            let Some(channel) = m.channels.get_mut(channel) else {
                return;
            };
            if mix == Mix::Stream {
                channel.level = level;
                return;
            }
            let send = match channel.send(mix) {
                Send::Linked(_) if channel.level > FADER.min => Send::Linked(level - channel.level),
                _ => Send::Unlinked(level),
            };
            channel.sends.insert(mix, send);
        });
    }

    /// Turn a dial or move a fader. `position` runs from 0 to 1.
    pub fn turn_to(&mut self, control: Control, position: f32, cx: &mut Context<Self>) {
        let value = control.spec().value_at(position as f64);
        match control {
            Control::Gain => {
                let gain = value as f32;
                self.gain = Some(gain);
                self.gain_edited = Some(Instant::now());
                let _ = self.workers.gain.send(GainRequest::Set(gain));
                cx.notify();
            }
            Control::MonitorLevel => self.edit(cx, |s| s.monitor_level = value),
            Control::Param(param) => self.edit_sound(cx, |s| s.set(param, value)),
            Control::Studio(module) => self.edit_studio(cx, |s| {
                if !(s.on && module.of(s).on) {
                    studio_view::switch(s, |s| module.of(s).on = true);
                }
                module.of(s).amount = value;
            }),
            Control::Try(_) | Control::TryBand(_) => self.turn_try(control, value, cx),
            Control::BandGain(i) => self.edit_band(i, cx, |b| b.gain = value),
            Control::BandFreq(i) => self.edit_band(i, cx, |b| b.freq = value),
            Control::BandWidth(i) => self.edit_band(i, cx, |b| b.q = value),
            Control::Voice(param) => self.edit_voice(false, cx, |v| param.set(v, value)),
            Control::PadVoice(param) => self.edit_voice(true, cx, |v| param.set(v, value)),
            Control::Trim(i) => self.edit_mixer(cx, |m| {
                if let Some(channel) = m.channels.get_mut(i) {
                    channel.gain = value;
                }
            }),
            Control::Fader(i) => self.set_fader(i, value, cx),
            Control::MixLevel(mix) => self.edit_mixer(cx, |m| {
                m.outputs.entry(mix).or_default().level = value;
            }),
            Control::PadStart(id) => self.trim_pad(id, false, value, cx),
            Control::PadStop(id) => self.trim_pad(id, true, value, cx),
            Control::PadGain => self.edit_sample(cx, |s| s.gain = value),
            Control::PadFadeIn => self.edit_sample(cx, |s| s.fade_in = value),
            Control::PadFadeOut => self.edit_sample(cx, |s| s.fade_out = value),
            Control::PadMixFadeIn | Control::PadMixFadeOut | Control::PadDuckDepth => {
                self.edit_pad(cx, |pad| {
                    let PadAction::Mixer { action, .. } = &mut pad.action else {
                        return;
                    };
                    match (control, action) {
                        (Control::PadMixFadeIn, MixerAction::Fade { in_seconds, .. }) => {
                            *in_seconds = value
                        }
                        (Control::PadMixFadeOut, MixerAction::Fade { out_seconds, .. }) => {
                            *out_seconds = value
                        }
                        (Control::PadDuckDepth, MixerAction::Ducking { depth }) => *depth = value,
                        _ => {}
                    }
                })
            }
            Control::ExportLoudness | Control::ExportPeak => {
                let (mut target_lufs, mut true_peak_db) = self.export_preset.loudness();
                if control == Control::ExportLoudness {
                    target_lufs = value;
                } else {
                    true_peak_db = value;
                }
                self.export_preset = ExportPreset::Custom {
                    target_lufs,
                    true_peak_db,
                };
                cx.notify();
            }
        }
    }

    pub(crate) fn store_presets(&mut self, cx: &mut Context<Self>) {
        // A test must not write over the sounds of whoever runs it.
        if cfg!(test) {
            return cx.notify();
        }
        self.problem = settings::save_presets(&self.presets)
            .err()
            .map(|e| format!("{e:#}"));
        cx.notify();
    }

    fn rename_sound(&mut self, from: String, to: String, cx: &mut Context<Self>) {
        if to.is_empty() || to == from {
            return;
        }
        if self.sound_names().contains(&to) {
            self.problem = Some(format!("There is a sound called \"{to}\" already."));
            return;
        }
        let Some(preset) = self.presets.remove(&from) else { return };
        self.presets.insert(to.clone(), preset);
        let bases = self.undo.iter_mut().chain(&mut self.redo).map(|(_, base)| base);
        for name in bases.chain([&mut self.base]) {
            if name.as_ref() == Some(&from) {
                *name = Some(to.clone());
            }
        }
        self.store_presets(cx);
    }

    pub(crate) fn firmware(&self) -> Option<Firmware> {
        self.state.mic.as_ref().map(|m| m.firmware)
    }

    fn field_value(&self, field: InputField) -> String {
        match field {
            InputField::PresetName => self.naming.clone().unwrap_or_default(),
            InputField::SoundName => self.renaming_sound.as_ref().map(|(_, to)| to.clone()).unwrap_or_default(),
            InputField::CallName => self.naming_call.as_ref().map(|(_, to)| to.clone()).unwrap_or_default(),
            InputField::PadName => self
                .pads
                .get(&self.selected_pad)
                .map(|p| p.name.clone())
                .unwrap_or_default(),
            InputField::MarkerLabel => self.marker_label.clone(),
            InputField::Bookmark => self.bookmark_text(),
            InputField::RecordingName => self.renaming.clone().unwrap_or_default(),
            InputField::CallApp => self.call_app.clone(),
            InputField::Search => self.reading.search.clone(),
            InputField::Library => self.library_search.clone(),
            InputField::Calls => self.call_search.clone(),
            InputField::Find => self.find_typed(),
            InputField::Term => self.term.clone(),
            InputField::Passages => self.dictation.query.clone(),
            InputField::Mend => self.mending.as_ref().map(|m| m.to.clone()).unwrap_or_default(),
            InputField::Value => self.typed.as_ref().map(|t| t.text.clone()).unwrap_or_default(),
        }
    }

    fn set_field_value(&mut self, field: InputField, value: String, cx: &mut Context<Self>) {
        match field {
            InputField::PresetName => self.naming = Some(value),
            InputField::SoundName => {
                if let Some((_, to)) = &mut self.renaming_sound {
                    *to = value;
                }
            }
            InputField::CallName => {
                if let Some((_, to)) = &mut self.naming_call {
                    *to = value;
                }
            }
            InputField::PadName => self.edit_pad(cx, |pad| pad.name = value),
            InputField::MarkerLabel => self.marker_label = value,
            InputField::Bookmark => self.edit_bookmark(value),
            InputField::RecordingName => self.renaming = Some(value),
            InputField::CallApp => self.call_app = value,
            InputField::Search => {
                self.reading.search = value;
                self.reading.find();
            }
            InputField::Library => {
                self.library_search = value;
                self.look_for_said(cx);
            }
            InputField::Calls => self.call_search = value,
            InputField::Find => self.find_type(value, cx),
            InputField::Term => self.term = value,
            InputField::Passages => self.dictation.query = value,
            InputField::Mend => {
                if let Some(mending) = &mut self.mending {
                    mending.to = value;
                }
            }
            InputField::Value => {
                if let Some(typed) = &mut self.typed {
                    typed.text = value;
                }
            }
        }
    }

    pub(crate) fn type_into(&mut self, field: InputField, window: &mut Window, cx: &mut Context<Self>) {
        self.active_input = Some(field);
        self.all_marked = false;
        window.focus(&self.input_focus, cx);
        cx.notify();
    }

    /// For a name that is there already: it is marked, so typing replaces it.
    pub(crate) fn type_over(&mut self, field: InputField, window: &mut Window, cx: &mut Context<Self>) {
        self.type_into(field, window, cx);
        self.all_marked = true;
    }

    /// A click on the number under a dial: type another one there.
    pub(crate) fn type_value(&mut self, control: Control, value: f64, at: gpui::Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let text = crate::controls::format(&control.spec(), value);
        self.typed = Some(Typed { control, text, at });
        // The number is for the mix on screen, so a call that starts now must not change that mix.
        self.mix_settled = true;
        self.type_over(InputField::Value, window, cx);
    }

    fn undo_key(&mut self, forward: bool, window: &Window, cx: &mut Context<Self>) {
        // While a name is typed the sound stays as it is.
        if self.active_input.is_none() || !self.input_focus.is_focused(window) {
            self.go_back(forward, cx);
        }
    }

    /// Finish typing: Enter, or the button beside the field.
    pub(crate) fn accept(&mut self, field: InputField, cx: &mut Context<Self>) {
        let text = self.field_value(field).trim().to_owned();
        match field {
            InputField::PresetName => {
                self.naming = None;
                self.active_input = None;
                if !text.is_empty() {
                    if self.sound_of == Source::Xdm100 {
                        self.save_sound(text, cx);
                    } else {
                        self.presets.insert(text, Preset { sound: self.sound().clone(), studio: None });
                        self.store_presets(cx);
                    }
                }
            }
            InputField::SoundName => {
                self.active_input = None;
                if let Some((from, _)) = self.renaming_sound.take() {
                    self.rename_sound(from, text, cx);
                }
            }
            InputField::CallName => {
                self.active_input = None;
                if let Some((started, _)) = self.naming_call.take() {
                    // The recording of a call goes by the same name.
                    let dir = self.past_calls.iter().find(|c| c.started_unix == started).and_then(|c| c.recording.clone());
                    if let Some(dir) = dir.filter(|dir| !text.is_empty() && self.recordings.iter().any(|r| r.dir == *dir)) {
                        self.send(Request::RenameRecording { dir, name: text.clone() });
                    }
                    self.send(Request::NameCall { started, name: text });
                }
            }
            InputField::Bookmark => {
                self.active_input = None;
                self.save_bookmark(text, cx);
            }
            InputField::MarkerLabel => {
                self.marker_label.clear();
                self.send(Request::RecordMarker(text));
            }
            InputField::RecordingName => {
                self.renaming = None;
                self.active_input = None;
                if let Some(dir) = self.selected_recording.clone()
                    && !text.is_empty()
                {
                    self.send(Request::RenameRecording { dir, name: text });
                }
            }
            InputField::PadName => self.active_input = None,
            InputField::Value => {
                self.active_input = None;
                let Some(typed) = self.typed.take() else { return };
                let spec = typed.control.spec();
                // What cannot be read changes nothing.
                if let Some(value) = crate::controls::read(&spec, &text) {
                    self.turn_to(typed.control, spec.position(value) as f32, cx);
                }
            }
            InputField::CallApp => {
                self.call_app.clear();
                if !text.is_empty() {
                    self.edit_calls(cx, |c| {
                        c.apps.insert(text.to_lowercase());
                    });
                }
            }
            InputField::Search => self.reading.next_hit(false),
            InputField::Library | InputField::Calls | InputField::Passages => self.active_input = None,
            // The panel takes Enter itself.
            InputField::Find => {}
            InputField::Mend => self.mend(false, cx),
            InputField::Term => {
                self.term.clear();
                self.edit_words(cx, |s| {
                    for term in text.split(',').map(str::trim).filter(|t| !t.is_empty()) {
                        s.vocabulary.retain(|old| !old.eq_ignore_ascii_case(term));
                        s.vocabulary.push(term.to_owned());
                    }
                });
            }
        }
        cx.notify();
    }

    fn handle_input_key(&mut self, field: InputField, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let max_len: usize = match field {
            InputField::RecordingName | InputField::Search | InputField::Library | InputField::Calls | InputField::Find | InputField::Term | InputField::Mend | InputField::Passages => 80,
            _ => 30,
        };
        let mut val = self.field_value(field);
        let held = event.keystroke.modifiers;
        let control = held.control || held.platform;
        let types = event.keystroke.key_char.as_ref().is_some_and(|c| !c.chars().any(char::is_control));
        if self.all_marked && (types || matches!(event.keystroke.key.as_str(), "backspace" | "delete" | "v")) {
            val.clear();
        }
        // Shift alone comes here too, and leaves the mark for the letter after it.
        let marked = self.all_marked;
        self.all_marked = marked && !types && val == self.field_value(field) && !control;
        match event.keystroke.key.as_str() {
            "a" if control => self.all_marked = !val.is_empty(),
            "c" if control && marked => cx.write_to_clipboard(gpui::ClipboardItem::new_string(val)),
            "backspace" if control => {
                let word = val.trim_end().rfind(' ').map_or(0, |at| at + 1);
                val.truncate(word);
                self.set_field_value(field, val, cx);
            }
            "left" | "right" | "home" | "end" => self.all_marked = false,
            "delete" if marked => self.set_field_value(field, val, cx),
            "escape" => {
                self.naming = None;
                self.renaming_sound = None;
                self.naming_call = None;
                self.renaming = None;
                self.typed = None;
                self.active_input = None;
                if field == InputField::Mend {
                    self.mending = None;
                }
                if matches!(field, InputField::Search | InputField::Library | InputField::Calls | InputField::Passages) {
                    self.set_field_value(field, String::new(), cx);
                }
            }
            "backspace" => {
                val.pop();
                self.set_field_value(field, val, cx);
            }
            "enter" if field == InputField::Search && control => self.reading.choose_hit(),
            "enter" if field == InputField::Search && held.shift => self.reading.next_hit(true),
            "enter" => self.accept(field, cx),
            "v" if control => {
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

    pub(crate) fn text_field(
        &self,
        id: &'static str,
        field: InputField,
        placeholder: &'static str,
        width: Pixels,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<gpui::Div> {
        let here = self.active_input == Some(field);
        let focused = here && self.input_focus.is_focused(window);
        let value = self.field_value(field);
        let empty = value.is_empty();
        div()
            .id(id)
            .debug_selector(move || id.into())
            .role(Role::TextInput)
            .aria_label(placeholder)
            .when(here, |s| {
                s.track_focus(&self.input_focus).on_key_down(cx.listener(
                    move |app, event: &KeyDownEvent, _, cx| app.handle_input_key(field, event, cx),
                ))
            })
            .on_click(cx.listener(move |app, _, window, cx| app.type_into(field, window, cx)))
            .flex()
            .items_center()
            .px(px(10.))
            .h(px(32.))
            .w(width)
            .max_w_full()
            .rounded_md()
            .cursor_text()
            .overflow_hidden()
            .whitespace_nowrap()
            .bg(theme::well())
            .border_1()
            .border_color(if focused { theme::amber() } else { theme::line() })
            .text_size(px(14.5))
            .text_color(if empty { theme::dim() } else { theme::text() })
            .when(!empty || !focused, |s| {
                let marked = focused && self.all_marked && !empty;
                s.child(
                    div()
                        .when(marked, |s| s.rounded_sm().bg(theme::amber().opacity(0.4)))
                        .child(if empty { placeholder.to_owned() } else { value }),
                )
            })
            .when(focused, |s| {
                s.child(div().flex_none().ml(px(1.)).w(px(2.)).h(px(17.)).bg(theme::amber()))
            })
    }
}

fn update_all<K: Ord>(shown: &mut BTreeMap<K, [Peak; 2]>, read: BTreeMap<K, [f32; 2]>) {
    shown.retain(|key, _| read.contains_key(key));
    for (key, sides) in read {
        let peaks = shown.entry(key).or_insert_with(|| [Peak::new(); 2]);
        for (peak, side) in peaks.iter_mut().zip(sides) {
            peak.update(side);
        }
    }
}

impl Render for MicApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A stalled service may never send a last reading or close its socket.
        self.guard_level_check();
        self.move_needles();
        self.keep_keys(window, cx);
        // Readings come 20 times a second, which is smooth enough for a window in the background.
        if self.connected && window.is_window_active() && self.frame.is_none() {
            self.frame = Some(cx.spawn(async |this, cx| {
                cx.background_executor().timer(FRAME).await;
                let _ = this.update(cx, |app, cx| {
                    app.frame = None;
                    cx.notify();
                });
            }));
        }
        let page = match self.page {
            Page::Mic => sound_view::render(self, window, cx),
            Page::Voice => lab_view::render(self, window, cx),
            Page::Calls => calls_view::render(self, window, cx),
            Page::Dictation => dictation_view::render(self, window, cx),
            Page::Mixer => mixer_view::render(self, window, cx),
            Page::Pads => pads_view::render(self, window, cx),
            Page::Recordings => recordings_view::render(self, window, cx),
            Page::Firmware => firmware_view::render(self, window, cx),
        };
        let whole = self.page == Page::Mic;
        let columns = !header::narrow(window)
            && match self.page {
                Page::Mic => false,
                Page::Dictation => self.state.words.model == xdm100_core::words::Model::Ready,
                Page::Mixer => self.mixer.enabled,
                Page::Calls | Page::Recordings | Page::Voice | Page::Pads | Page::Firmware => true,
            };
        let gap = px(if header::narrow(window) { 10. } else { 16. });
        let body = div()
            .id(self.page.name())
            .flex_1()
            .min_h_0()
            // Columns scroll by themselves.
            .child(
                div()
                    .flex()
                    .flex_col()
                    .map(|s| if columns { s.h_full() } else { s.min_h_full() })
                    .gap(gap)
                    .p(gap)

                    .children(header::notices(self, cx))
                    // The Sound page fills the window, the others are as long as they need.
                    .child(if columns { page.flex_1().min_h_0() } else { page.flex_none().when(whole, |s| s.flex_grow_1()) }),
            )
            .when(!columns, |s| {
                let id = self.page.name();
                match self.page {
                    Page::Recordings => s.scrolls_with(id, &self.finding.page),
                    Page::Calls => s.scrolls_with(id, &self.finding.calls),
                    _ => s.scrolls(id),
                }
            });
        div()
            .relative()
            .size_full()
            .flex()
            .bg(theme::chassis())
            .text_color(theme::text())
            .font_family(theme::BODY)
            .text_size(px(15.))
            .line_height(px(20.))
            .on_action(cx.listener(|_, _: &Tab, window, cx| window.focus_next(cx)))
            .on_action(cx.listener(|_, _: &TabBack, window, cx| window.focus_prev(cx)))
            .capture_any_mouse_down(cx.listener(|app, _, _, _| app.changed_at = None))
            .on_action(cx.listener(|app, _: &Undo, window, cx| app.undo_key(false, window, cx)))
            .on_action(cx.listener(|app, _: &Redo, window, cx| app.undo_key(true, window, cx)))
            .on_action(cx.listener(|app, _: &FlipMute, _, _| {
                if let Some(mic) = &app.state.mic {
                    app.send(Request::Mute(!mic.muted));
                }
            }))
            .track_focus(&self.ground)
            .on_key_down(cx.listener(|app, event: &KeyDownEvent, window, cx| {
                if app.compare_key(event, window, cx) || app.mark_key(event, window) || app.pad_key(event, window, cx) {
                    cx.stop_propagation();
                }
            }))
            .on_key_up(cx.listener(|app, event: &KeyUpEvent, _, _| app.pad_key_up(event)))
            .on_action(cx.listener(|app, _: &Find, window, cx| app.flip_find(window, cx)))
            .on_action(cx.listener(|app, to: &GoTo, _, cx| {
                if let Some(page) = header::page_at(app, to.0) {
                    app.open_page(page, cx);
                }
            }))
            .child(header::rail(self, window, cx).relative().children(find_view::entry(self, window, cx)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(header::strip(self, window, cx))
                    .child(body),
            )
            .children(self.typed.as_ref().map(|typed| {
                let words = typed.control.spec().label;
                gpui::deferred(
                    // Over the number, because the help of the dial opens under the mouse.
                    gpui::anchored().position(typed.at - gpui::point(px(50.), px(66.))).snap_to_window_with_margin(px(8.)).child(
                        div()
                            .occlude()
                            .flex()
                            .items_center()
                            .gap_2()
                            .p_2()
                            .rounded_md()
                            .bg(theme::raised())
                            .border_1()
                            .border_color(theme::amber())
                            .shadow_lg()
                            .on_mouse_down_out(cx.listener(|app, _, _, cx| {
                                app.typed = None;
                                app.active_input = None;
                                cx.notify();
                            }))
                            .child(words)
                            .child(self.text_field("dial-value", InputField::Value, "A number", px(104.), window, cx)),
                    ),
                )
                .with_priority(1)
            }))
            .children(find_view::layer(self, window, cx))
    }
}
