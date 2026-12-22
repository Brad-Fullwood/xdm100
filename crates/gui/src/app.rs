use crate::{
    controls::{Slider, button, meter, slider, switch},
    theme,
    workers::{self, GainRequest, Update, Workers},
};
use futures::StreamExt;
use gpui::{
    Bounds, Context, Div, FocusHandle, KeyDownEvent, Pixels, Window, actions, div, prelude::*, px,
};
use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap},
    path::Path,
    rc::Rc,
    time::{Duration, Instant},
};
use xdm100_core::{
    ipc::{Event, Request, State},
    protocol::{Effect, Firmware},
    settings::{self, ButtonMode, HighPass, Param, Settings, Sound},
};

actions!(xdm100, [Tab, TabBack]);

/// The service repeats settings back. Its copy is older than ours while a slider moves.
const LOCAL_EDIT: Duration = Duration::from_millis(500);
const PEAK_HOLD: Duration = Duration::from_millis(1500);
const SILENT: f32 = -90.0;

#[derive(Clone, Copy)]
struct Peak {
    level: f32,
    held: f32,
    since: Instant,
}

enum Assist {
    Idle,
    Listening,
    Done(String),
}

pub struct MicApp {
    workers: Workers,
    connected: bool,
    state: State,
    settings: Settings,
    edited: Option<Instant>,
    gain: Option<f32>,
    gain_edited: Option<Instant>,
    assist: Assist,
    output: Peak,
    /// Before and after each stage that has meters.
    gate: [Peak; 2],
    compressor: [Peak; 2],
    presets: BTreeMap<String, Sound>,
    /// The name being typed for a new preset.
    naming: Option<String>,
    name_focus: FocusHandle,
    problem: Option<String>,
    call_chain: bool,
    /// Where each slider was last drawn.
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
        let chain =
            std::env::var_os("HOME").map(|h| Path::new(&h).join(".config/call-setup/callmic.conf"));
        Self {
            workers,
            connected: false,
            state: State::default(),
            settings: Settings::default().complete(),
            edited: None,
            gain: None,
            gain_edited: None,
            assist: Assist::Idle,
            output: Peak::new(),
            gate: [Peak::new(); 2],
            compressor: [Peak::new(); 2],
            presets,
            naming: None,
            name_focus: cx.focus_handle(),
            problem,
            call_chain: chain.is_some_and(|p| p.exists()),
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
        }
        cx.notify();
    }

    fn edit(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Settings)) {
        change(&mut self.settings);
        self.edited = Some(Instant::now());
        let _ = self
            .workers
            .service
            .send(Request::Set(self.settings.clone()));
        cx.notify();
    }

    pub fn slide_to(&mut self, slider: Slider, position: f32, cx: &mut Context<Self>) {
        let value = slider.spec().value_at(position as f64);
        match slider {
            Slider::Gain => {
                let gain = value as f32;
                self.gain = Some(gain);
                self.gain_edited = Some(Instant::now());
                let _ = self.workers.gain.send(GainRequest::Set(gain));
                cx.notify();
            }
            Slider::MonitorLevel => self.edit(cx, |s| s.monitor_level = value),
            Slider::Param(param) => self.edit(cx, |s| s.sound.set(param, value)),
        }
    }

    fn store_presets(&mut self, cx: &mut Context<Self>) {
        self.problem = settings::save_presets(&self.presets)
            .err()
            .map(|e| format!("{e:#}"));
        cx.notify();
    }

    fn type_name(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let Some(name) = &mut self.naming else { return };
        match event.keystroke.key.as_str() {
            "escape" => self.naming = None,
            "backspace" => drop(name.pop()),
            "enter" => {
                let name = name.trim().to_owned();
                self.naming = None;
                if !name.is_empty() {
                    self.presets.insert(name, self.settings.sound.clone());
                    self.store_presets(cx);
                }
            }
            _ => match &event.keystroke.key_char {
                Some(typed)
                    if name.chars().count() < 30 && !typed.chars().any(char::is_control) =>
                {
                    name.push_str(typed)
                }
                _ => return,
            },
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn firmware(&self) -> Option<Firmware> {
        self.state.mic.as_ref().map(|m| m.firmware)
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
                (colour, title, format!("XDM-100, firmware {}", mic.firmware))
            }
        };
        div()
            .flex()
            .items_center()
            .gap_4()
            .child(
                div()
                    .size(px(44.))
                    .rounded_full()
                    .border_4()
                    .border_color(colour),
            )
            .child(
                div()
                    .child(div().text_xl().child(title))
                    .child(div().text_color(theme::dim()).child(detail)),
            )
            .children(self.state.mic.as_ref().map(|mic| {
                let mute = !mic.muted;
                let label = if mute { "Mute" } else { "Unmute" };
                div().flex_1().flex().justify_end().child(button(
                    "mute",
                    label,
                    false,
                    cx,
                    move |app, _, _| {
                        let _ = app.workers.service.send(Request::Mute(mute));
                    },
                ))
            }))
    }

    fn input(&self, cx: &mut Context<Self>) -> Div {
        let listening = matches!(self.assist, Assist::Listening);
        let note = match &self.assist {
            Assist::Idle => "Speak normally for 8 seconds and the gain is set for you".into(),
            Assist::Listening => "Listening. Speak as you would on a call".into(),
            Assist::Done(result) => result.clone(),
        };
        panel()
            .child(slider(
                self,
                Slider::Gain,
                self.gain.map(f64::from),
                true,
                cx,
            ))
            .child(meter("Level", self.output.level, self.output.held))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(button(
                        "assist",
                        "Gain assist",
                        listening,
                        cx,
                        |app, _, cx| {
                            if app.gain.is_some() && !matches!(app.assist, Assist::Listening) {
                                app.assist = Assist::Listening;
                                let _ = app.workers.gain.send(GainRequest::Assist);
                                cx.notify();
                            }
                        },
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_color(theme::dim())
                            .child(note),
                    ),
            )
    }

    fn high_pass(&self, cx: &mut Context<Self>) -> Div {
        let options = [
            (HighPass::Off, "Off"),
            (HighPass::Low, "75 Hz"),
            (HighPass::High, "150 Hz"),
        ];
        panel()
            .child(heading(
                "High-pass filter",
                "Removes rumble and desk knocks",
            ))
            .child(div().flex().gap_2().children(options.map(|(value, label)| {
                let chosen = self.settings.sound.high_pass == value;
                button(
                    format!("high-pass-{label}"),
                    label,
                    chosen,
                    cx,
                    move |app, _, cx| app.edit(cx, |s| s.sound.high_pass = value),
                )
            })))
    }

    fn effect(&self, effect: Effect, cx: &mut Context<Self>) -> Div {
        let (id, title, purpose) = match effect {
            Effect::Gate => ("gate", "Noise gate", "Quietens the mic between words"),
            Effect::Compressor => (
                "compressor",
                "Compressor",
                "Evens out loud and quiet speech",
            ),
            Effect::Exciter => ("exciter", "Aural Exciter", "Adds clarity and brightness"),
            Effect::BigBottom => ("big-bottom", "Big Bottom", "Adds depth to a voice"),
        };
        let on = self.settings.sound.enabled.contains(&effect);
        let params = Param::ALL.into_iter().filter(|p| p.effect() == effect);
        // With no mic there is nothing to protect, and the service sends only what the mic can take.
        let adjustable = self.firmware().is_none_or(|f| f.can_set(effect));
        let meters = match effect {
            Effect::Gate if on => Some(self.gate),
            Effect::Compressor if on => Some(self.compressor),
            _ => None,
        };
        panel()
            .child(
                div()
                    .flex()
                    .justify_between()
                    .child(heading(title, purpose))
                    .child(switch(id, title, on, cx, move |app, cx| {
                        app.edit(cx, |s| s.sound.toggle(effect))
                    })),
            )
            .children(
                params
                    .filter(|_| adjustable)
                    .map(|p| {
                        slider(
                            self,
                            Slider::Param(p),
                            Some(self.settings.sound.get(p)),
                            on,
                            cx,
                        )
                    })
                    .collect::<Vec<_>>(),
            )
            .when(!adjustable, |s| {
                s.child(
                    div()
                        .text_color(theme::dim())
                        .child("Adjusting this gate needs firmware 1.1.0"),
                )
            })
            .children(meters.map(|[before, after]| {
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(meter("Before", before.level, before.held))
                    .child(meter("After", after.level, after.held))
            }))
    }

    fn knob_button(&self, cx: &mut Context<Self>) -> Div {
        let options = [
            (ButtonMode::Mute, "Mutes the mic"),
            (ButtonMode::Monitor, "Toggles monitoring"),
        ];
        panel()
            .child(heading("Mic button", "What a press on the knob does"))
            .child(div().flex().gap_2().children(options.map(|(value, label)| {
                button(
                    label,
                    label,
                    self.settings.button == value,
                    cx,
                    move |app, _, cx| app.edit(cx, |s| s.button = value),
                )
            })))
    }

    fn monitoring(&self, cx: &mut Context<Self>) -> Div {
        let able = self.firmware().is_none_or(Firmware::can_monitor);
        let on = self.settings.monitoring;
        panel()
            .child(
                div()
                    .flex()
                    .justify_between()
                    .child(heading(
                        "Direct monitoring",
                        "Hear yourself in headphones plugged into the mic",
                    ))
                    .when(able, |s| {
                        s.child(switch(
                            "monitoring",
                            "Direct monitoring",
                            on,
                            cx,
                            |app, cx| app.edit(cx, |s| s.monitoring = !s.monitoring),
                        ))
                    }),
            )
            .child(if able {
                slider(
                    self,
                    Slider::MonitorLevel,
                    Some(self.settings.monitor_level),
                    on,
                    cx,
                )
            } else {
                div()
                    .text_color(theme::dim())
                    .child("Needs firmware 1.1.0")
                    .into_any_element()
            })
    }

    fn preset_bar(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let mut bar = div().flex().flex_wrap().items_center().gap_2();
        for (name, sound) in settings::builtin_presets() {
            let chosen = self.settings.sound == sound;
            bar = bar.child(button(name, name, chosen, cx, move |app, _, cx| {
                app.edit(cx, |s| s.sound = sound.clone())
            }));
        }
        for (name, sound) in &self.presets {
            let chosen = self.settings.sound == sound.clone().complete();
            let sound = sound.clone().complete();
            bar = bar.child(button(
                format!("preset-{name}"),
                name.clone(),
                chosen,
                cx,
                move |app, _, cx| app.edit(cx, |s| s.sound = sound.clone()),
            ));
            if chosen {
                let name = name.clone();
                bar = bar.child(button(
                    format!("delete-{name}"),
                    "Delete",
                    false,
                    cx,
                    move |app, _, cx| {
                        app.presets.remove(&name);
                        app.store_presets(cx);
                    },
                ));
            }
        }
        match &self.naming {
            Some(name) => bar.child(
                div()
                    .id("preset-name")
                    .track_focus(&self.name_focus)
                    .on_key_down(
                        cx.listener(|app, event: &KeyDownEvent, _, cx| app.type_name(event, cx)),
                    )
                    .px_3()
                    .py_1()
                    .min_w(px(180.))
                    .rounded_md()
                    .border_1()
                    .border_color(if self.name_focus.is_focused(window) {
                        theme::live()
                    } else {
                        theme::track()
                    })
                    .child(if name.is_empty() {
                        "Name, then Enter".into()
                    } else {
                        format!("{name}|")
                    }),
            ),
            None => bar.child(button(
                "save-preset",
                "Save preset",
                false,
                cx,
                |app, window, cx| {
                    app.naming = Some(String::new());
                    window.focus(&app.name_focus, cx);
                    cx.notify();
                },
            )),
        }
    }

    fn notices(&self) -> Vec<Div> {
        let doubled = [Effect::Gate, Effect::Compressor]
            .iter()
            .any(|e| self.settings.sound.enabled.contains(e));
        let chain = (self.call_chain && doubled)
            .then(|| "Call Mic has its own gate and compressor, so your voice is processed twice on calls".to_owned());
        [chain, self.state.error.clone(), self.problem.clone()]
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

fn panel() -> Div {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .p_4()
        .rounded_lg()
        .bg(theme::panel())
}

fn heading(title: &'static str, purpose: &'static str) -> Div {
    div()
        .pb_1()
        .child(div().text_base().child(title))
        .child(div().text_color(theme::dim()).child(purpose))
}

impl Render for MicApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let column = || div().flex().flex_col().flex_1().min_w(px(380.)).gap_3();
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
                    .child(self.preset_bar(window, cx))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_start()
                            .gap_3()
                            .child(
                                column()
                                    .child(self.input(cx))
                                    .child(self.high_pass(cx))
                                    .child(self.effect(Effect::Gate, cx))
                                    .child(self.knob_button(cx)),
                            )
                            .child(
                                column()
                                    .child(self.effect(Effect::Compressor, cx))
                                    .child(self.effect(Effect::Exciter, cx))
                                    .child(self.effect(Effect::BigBottom, cx))
                                    .child(self.monitoring(cx)),
                            ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext, point};
    use std::sync::mpsc::{Receiver, channel};
    use xdm100_core::ipc::MicState;

    struct Sent {
        service: Receiver<Request>,
        gain: Receiver<GainRequest>,
    }

    fn open(
        cx: &mut TestAppContext,
        firmware: Firmware,
    ) -> (Entity<MicApp>, Sent, &mut VisualTestContext) {
        let (service, service_rx) = channel();
        let (gain, gain_rx) = channel();
        let (app, cx) = cx.add_window_view(|_, cx| {
            let mut app = MicApp::with(Workers { service, gain }, cx);
            app.presets.clear();
            app
        });
        cx.simulate_resize(gpui::size(px(940.), px(1400.)));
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
            },
            cx,
        )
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
}
