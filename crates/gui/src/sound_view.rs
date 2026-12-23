//! The Sound page: every step the voice passes, in its true order, with the light running through
//! them. Under it the mic, the editor of the open step, and the saved sounds.
use crate::{
    app::{InputField, MicApp},
    controls::{Look, blocked, button, choices, icon, note, on_rack, panel, tip, title, toggle},
    editors,
    header,
    hero::{self, Layer},
    light::{self, Stop, Way},
    mic_view, studio_view, theme, tune_view,
    voice::Pedal,
};
use gpui::{
    Context, Div, Hsla, Role, SharedString, Stateful, Toggled, Window, canvas, div, linear_color_stop,
    linear_gradient, prelude::*, px, relative,
};
use xdm100_core::{
    mixer::Source,
    protocol::Effect,
    settings::{self, Param},
    studio::Tune,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Gate,
    Compressor,
    Exciter,
    BigBottom,
    Clean,
    Deess,
    Equaliser,
    Steady,
    Effects,
    Out,
}

impl Step {
    pub const ALL: [Self; 10] = [
        Self::Gate,
        Self::Compressor,
        Self::Exciter,
        Self::BigBottom,
        Self::Clean,
        Self::Deess,
        Self::Equaliser,
        Self::Steady,
        Self::Effects,
        Self::Out,
    ];

    /// The switch of the step, where it has one.
    pub fn id(self) -> &'static str {
        match self {
            Self::Gate => "gate",
            Self::Compressor => "compressor",
            Self::Exciter => "exciter",
            Self::BigBottom => "big-bottom",
            Self::Clean => "clean",
            Self::Deess => "deess",
            Self::Equaliser => "eq",
            Self::Steady => "steady",
            Self::Effects => "effects",
            Self::Out => "out",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Gate => "Noise gate",
            Self::Compressor => "Compressor",
            Self::Exciter => "Aural Exciter",
            Self::BigBottom => "Big Bottom",
            Self::Clean => "Noise removal",
            Self::Deess => "De-esser",
            Self::Equaliser => "Equaliser",
            Self::Steady => "Steady level",
            Self::Effects => "Voice effects",
            Self::Out => "What apps hear",
        }
    }

    pub fn colour(self) -> Hsla {
        match self {
            Self::Gate => theme::gate(),
            Self::Compressor => theme::compressor(),
            Self::Exciter => theme::exciter(),
            Self::BigBottom => theme::big_bottom(),
            Self::Clean => theme::paint(9),
            Self::Deess => theme::paint(5),
            Self::Equaliser => theme::paint(7),
            Self::Steady => theme::paint(3),
            Self::Effects => theme::phones(),
            Self::Out => theme::cream(),
        }
    }

    pub fn effect(self) -> Option<Effect> {
        match self {
            Self::Gate => Some(Effect::Gate),
            Self::Compressor => Some(Effect::Compressor),
            Self::Exciter => Some(Effect::Exciter),
            Self::BigBottom => Some(Effect::BigBottom),
            _ => None,
        }
    }

    pub fn is_on(self, app: &MicApp) -> bool {
        let s = &app.studio;
        match self {
            Self::Clean => s.on && s.clean.on,
            Self::Deess => s.on && s.deess.on,
            Self::Equaliser => s.on && s.eq.on,
            Self::Steady => s.on && s.steady.on,
            Self::Effects => Pedal::ALL.into_iter().any(|p| p.is_on(&app.mixer.voice)),
            Self::Out => !app.state.listeners.is_empty(),
            _ => self.effect().is_some_and(|e| app.sound().enabled.contains(&e)),
        }
    }

    pub fn flip(self, app: &mut MicApp, cx: &mut Context<MicApp>) {
        if let Some(effect) = self.effect() {
            return app.edit_sound(cx, |s| s.toggle(effect));
        }
        app.edit_studio(cx, |studio| {
            studio_view::switch(studio, |s| {
                let on = match self {
                    Self::Clean => &mut s.clean.on,
                    Self::Deess => &mut s.deess.on,
                    Self::Steady => &mut s.steady.on,
                    _ => &mut s.eq.on,
                };
                *on = !*on;
            });
        });
    }

    /// What it does at this moment, and the same as a bar from 0 to 1.
    fn now(self, app: &MicApp) -> (String, f32) {
        let n = &app.needles;
        let cut = |db: f32| (if db < 0.5 { "0 dB".into() } else { format!("-{db:.0} dB") }, db / 24.0);
        let part = |value: f64| (format!("{value:.0}%"), value as f32 / 100.0);
        match self {
            Self::Effects | Self::Out => {}
            _ if !self.is_on(app) => return ("Off".into(), 0.0),
            _ => {}
        }
        match self {
            Self::Gate => cut(n.gate),
            Self::Compressor => cut(n.compressor),
            Self::Exciter => part(app.sound().get(Param::ExciterMix)),
            Self::BigBottom => part(app.sound().get(Param::BigBottomDrive)),
            Self::Clean => cut(n.clean),
            Self::Deess => cut(n.deess),
            Self::Equaliser => {
                let most = app.studio.eq.bands.iter().map(|b| b.gain.abs()).fold(0.0, f64::max);
                (format!("{most:.0} dB"), most as f32 / 12.0)
            }
            Self::Steady => (format!("{:+.0} dB", n.steady), n.steady.abs() / 12.0),
            Self::Effects => {
                let on: Vec<_> =
                    Pedal::ALL.into_iter().filter(|p| p.is_on(&app.mixer.voice)).map(Pedal::label).collect();
                (if on.is_empty() { "None".into() } else { on.join(", ") }, on.len() as f32 / 6.0)
            }
            Self::Out => {
                let after = if self.is_on(app) { app.trail.borrow().now() } else { 0.0 };
                (match app.state.listeners.len() {
                    0 => "No app".into(),
                    1 => "1 app".into(),
                    n => format!("{n} apps"),
                }, after)
            }
        }
    }
}

/// From this height there is room for the live voice under the editor.
const TALL: f32 = 1240.0;

pub fn render(app: &MicApp, window: &Window, cx: &mut Context<MicApp>) -> Div {
    let size = window.viewport_size();
    let (small, tall) = (header::narrow(window), f32::from(size.height) >= TALL);
    let gap = px(if small { 10. } else { 16. });
    let xdm = app.sound_of == Source::Xdm100;
    let tune = app.state.tune.as_ref().filter(|_| xdm);
    let editor = match tune {
        Some(tune) => tune_view::render(app, tune, cx),
        None => editors::render(app, window, cx),
    };
    let left = div().flex().flex_none().gap(gap).child(mic_view::input(app, xdm, cx));
    let left = if xdm { left.child(mic_view::headphones(app, cx)) } else { left };
    let right = div()
        .flex()
        .flex_none()
        .gap(gap)
        .child(sounds(app, window, cx))
        .child(mic_view::hearers(app, cx));
    let columns = if small {
        div()
            .flex()
            .flex_col()
            .gap(gap)
            .child(editor.min_h(px(430.)))
            .child(left.flex_wrap().items_stretch())
            .child(right.flex_wrap().items_stretch())
    } else {
        div()
            .flex()
            .gap(gap)
            .map(|s| if tall { s.flex_none().h(px(690.)) } else { s.flex_grow_1().flex_shrink_0().min_h(px(600.)) })
            .child(left.flex_col().w(px(304.)))
            .child(editor.flex_1().min_w_0())
            .child(right.flex_col().w(px(304.)))
    };
    let mut page = div().flex().flex_col().gap(gap);
    if small && listening(app) {
        page = page.children(hero::mic_check(app, cx));
    }
    div()
        .flex()
        .flex_col()
        .gap(gap)
        .child(chain(app, xdm, window, cx))
        .child(page.child(columns).flex_none().when(!tall && !small, |s| s.flex_grow_1()))
        .when(tall && !small, |s| s.child(editors::voice(app).flex_1().min_h(px(260.))))
}

/// Whether a mic check may show: the voice set up runs one of its own while it listens.
fn listening(app: &MicApp) -> bool {
    !matches!(app.state.tune, Some(Tune::Quiet { .. } | Tune::Speak { .. }))
}

/// The voice as light, on its way through the steps.
fn chain(app: &MicApp, xdm: bool, window: &Window, cx: &mut Context<MicApp>) -> Div {
    let small = header::narrow(window);
    let whole = f32::from(window.viewport_size().width) - header::rail_width(window) - if small { 20. } else { 32. };
    // Two rows of steps in a small window, and the mic above them.
    let mic = if small { 170.0 } else { 270.0 };
    let aside = if small { 24.0 } else { 14.0 };
    let left = if small { 10.0 } else { mic - aside };
    let light_at = if small { 62.0 } else { 78.0 };
    let tall = if small { 318.0 } else { 236.0 };
    let there = app.state.mic.is_some();
    let muted = app.state.mic.as_ref().is_some_and(|m| m.muted);
    let start = (mic * 0.915 - aside) / whole;
    let lane = if small { [start, 1.0] } else { [left / whole, 1.0 - 14.0 / whole] };
    let place = |i: usize| lane[0] + (lane[1] - lane[0]) * (i as f32 + 0.5) / 10.0;
    let stops = Step::ALL
        .into_iter()
        .enumerate()
        .map(|(i, step)| Stop { at: place(i), colour: step.is_on(app).then(|| light::rgb(step.colour())) })
        .collect();
    let way = Way {
        start,
        colour: light::rgb(theme::glow()),
        stops,
        studio: [place(4), place(7)],
        effects: Step::Effects.is_on(app).then(|| place(8)),
        ends: app.state.listeners.is_empty().then(|| place(9)),
        live: there && !muted,
        swing: 0.165,
        ground: [0.070, 0.063, 0.058],
    };
    let (trail, screen, clock) = (app.trail.clone(), app.way.clone(), app.clock());
    let loud = if there && !muted { app.trail.borrow().now() } else { 0.0 };
    let ring = if muted { theme::red() } else { theme::live() };
    let mic_height = mic * 533.0 / 640.0;
    let shown = |kind, colour, strength: f32| hero::shown(kind, colour, mic, window).opacity(strength);
    let tight = f32::from(window.viewport_size().width) < 1650.0;
    let row = |steps: &[Step], cx: &mut Context<MicApp>| {
        let steps: Vec<_> = steps.iter().map(|step| tile(app, *step, xdm, tight, cx)).collect();
        div().flex().gap(px(6.)).children(steps)
    };
    let part = |name: &'static str| {
        div().text_size(px(13.)).line_height(px(16.)).text_color(theme::text().opacity(0.8)).child(name)
    };
    let mut master = || {
        toggle(
            "studio",
            if app.studio.on { "On this computer: on" } else { "On this computer: off" },
            app.studio.on,
            on_rack(theme::live()),
            cx,
            studio_view::flip_all,
        )
        .tooltip(tip(
            "The four steps under this run on the computer, for every app. Off leaves the plain mic. They \
             delay your voice by 0.02 seconds, which nobody notices on a call.",
        ))
    };
    let master = if xdm { master().into_any_element() } else { part("On this computer").into_any_element() };
    let steps = if small {
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(row(&Step::ALL[..4], cx))
            .child(div().flex().child(master))
            .child(row(&Step::ALL[4..], cx))
    } else {
        div()
            .flex()
            .flex_col()
            .gap(px(3.))
            .child(
                div()
                    .flex()
                    .items_end()
                    .h(px(24.))
                    .child(div().w(relative(0.4)).child(part("In the mic")))
                    .child(div().w(relative(0.4)).flex().child(master))
                    .child(part("Before the apps")),
            )
            .child(row(&Step::ALL, cx))
    };
    div()
        .relative()
        .flex_none()
        .h(px(tall))
        .rounded_lg()
        .overflow_hidden()
        .bg(theme::well())
        .child(
            canvas(|_, _, _| (), move |area, (), window, _| {
                light::paint_way(area, light_at / tall, &way, &trail.borrow(), clock, &screen, window);
            })
            .absolute()
            .inset_0(),
        )
        .child(
            div()
                .absolute()
                .left(px(-aside))
                .top(px(light_at - mic_height * 0.412))
                .w(px(mic))
                .h(px(mic_height))
                .when(!there, |s| s.opacity(0.4))
                .child(shown(Layer::Body, theme::text(), 1.0))
                .child(shown(Layer::Voice, theme::glow(), (loud * 1.15).min(1.0)))
                .when(there, |s| s.child(shown(Layer::Ring, ring, 0.75 + 0.25 * loud))),
        )
        .child(
            div()
                .absolute()
                .left(px(if small { mic - aside } else { left }))
                .right(px(14.))
                .top(px(10.))
                .child(tools(app, xdm, small, cx)),
        )
        .child(div().absolute().left(px(left)).right(px(if small { 10. } else { 14. })).bottom(px(12.)).child(steps))
}

/// What helps to judge the sound: hear it, let it be set, compare it, take a change back.
fn tools(app: &MicApp, xdm: bool, small: bool, cx: &mut Context<MicApp>) -> Div {
    let there = app.connected && app.state.mic.is_some();
    let busy = app.state.check.is_some() || app.state.tune.is_some();
    let [undo, redo] = app.can_undo();
    // Over the light, so that nothing under it moves when a check starts.
    if !small && xdm && there && listening(app) && app.state.check.is_some() {
        return hero::mic_check(app, cx).expect("a check runs");
    }
    let row = div().flex().flex_wrap().items_center().gap_2().children(mic_view::which_mic(app, cx));
    if !xdm {
        return row.child(note("This mic has no steps of its own, so the first four run in the mixer."));
    }
    let row = if !there {
        row.child(blocked("mic-check", "Hear yourself back", "The mic is not connected"))
    } else if busy {
        row
    } else {
        row.child(
            button("mic-check", Some("play"), "Hear yourself back", Look::Lit(theme::amber()), cx, |app, _, _| {
                app.send(xdm100_core::ipc::Request::MicCheck(true))
            })
            .tooltip(tip("Say something, and it plays back what you sounded like, again and again while you turn dials.")),
        )
        .child(button("tune", Some("wand"), if small { "Set up" } else { "Set up my voice" }, Look::Quiet, cx, tune_view::start).tooltip(tip(
            "Read a few lines aloud. It listens to your room and your voice, and sets the gain, the equaliser and \
             the rest to match. You can go back.",
        )))
    };
    let plain = app.kept.is_some();
    row.child(div().flex_1())
        .when(there, |s| {
            s.child(
                choices(
                    "compare",
                    [(false, if small { "Yours" } else { "Your sound" }.into()), (true, if small { "Plain" } else { "Plain mic" }.into())],
                    &plain,
                    if plain { theme::amber() } else { theme::cream() },
                    cx,
                    |app, plain, cx| app.hear_plain(plain, cx),
                )
                .id("compare")
                .tooltip(tip("Compare. Everyone in a call hears the one that is lit, so switch back when you are done.")),
            )
        })
        .child(turn_back("undo", "undo-2", false, undo, cx))
        .child(turn_back("redo", "redo-2", true, redo, cx))
}

fn turn_back(id: &'static str, glyph: &'static str, forward: bool, able: bool, cx: &mut Context<MicApp>) -> Stateful<Div> {
    let words = if forward { "Do it again, Ctrl+Shift+Z" } else { "Take back the last change to your sound, Ctrl+Z" };
    button(id, Some(glyph), "", Look::Quiet, cx, move |app, _, cx| app.go_back(forward, cx))
        .when(!able, |s| s.opacity(0.4))
        .tooltip(tip(words))
}

/// One step: its name, what it does now, and its switch.
fn tile(app: &MicApp, step: Step, xdm: bool, tight: bool, cx: &mut Context<MicApp>) -> Stateful<Div> {
    let i = Step::ALL.into_iter().position(|s| s == step).unwrap_or(0);
    let (open, on, colour) = (app.step == step, step.is_on(app), step.colour());
    let (now, bar) = step.now(app);
    let ink = if open { theme::ink() } else { theme::text() };
    let id = format!("step-{i}");
    let flips = !matches!(step, Step::Effects | Step::Out);
    // Another mic has only the first four steps.
    let able = xdm || step.effect().is_some();
    let name = match step {
        Step::Clean if tight => "De-noise",
        Step::Out if tight => "Apps",
        _ => step.name(),
    };
    div()
        .id(SharedString::from(id.clone()))
        .debug_selector(move || id)
        .role(Role::Tab)
        .aria_label(step.name())
        .aria_toggled(if open { Toggled::True } else { Toggled::False })
        .relative()
        .flex_1()
        .min_w_0()
        .h(px(82.))
        .flex()
        .flex_col()
        .justify_between()
        .px(px(9.))
        .pt(px(8.))
        .pb(px(7.))
        .rounded_md()
        .overflow_hidden()
        .border_1()
        .border_color(if open { colour } else if on { colour.opacity(0.7) } else { theme::line() })
        .text_color(ink)
        .map(|s| {
            if open {
                s.bg(linear_gradient(
                    180.,
                    linear_color_stop(theme::mix(colour, gpui::white(), 0.12), 0.),
                    linear_color_stop(colour, 1.),
                ))
            } else {
                s.bg(theme::panel().opacity(0.9))
            }
        })
        .when(!able, |s| s.opacity(0.35))
        .when(able, |s| {
            s.tab_index(0)
                .cursor_pointer()
                .when(!open, |s| s.hover(|s| s.bg(theme::raised())))
                .focus_visible(|s| s.border_2().border_color(theme::text()))
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.step = step;
                    cx.notify();
                }))
        })
        .child(title(name, 17.5).truncate().when(!on && !open, |s| s.text_color(theme::dim())))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_1()
                .h(px(24.))
                .child(
                    div()
                        .min_w_0()
                        .text_size(px(14.))
                        .truncate()
                        .when(!on && !open, |s| s.text_color(theme::dim()))
                        .child(now),
                )
                .when(flips && able, |s| {
                    s.child(
                        toggle(step.id(), "", on, on_rack(theme::live()), cx, move |app, cx| step.flip(app, cx))
                            .tooltip(tip(format!("{} {}", step.name(), if on { "off" } else { "on" }))),
                    )
                }),
        )
        .child(
            div().h(px(5.)).w_full().rounded_full().bg(theme::well()).child(
                div()
                    .h_full()
                    .rounded_full()
                    .w(relative(bar.clamp(0.0, 1.0)))
                    .bg(if open { theme::text() } else { colour }),
            ),
        )
}

/// The saved sounds, as a list to click.
fn sounds(app: &MicApp, window: &Window, cx: &mut Context<MicApp>) -> Div {
    let xdm = app.sound_of == Source::Xdm100;
    let (base, changed) = app.sound_name();
    let mut list = div().id("sounds").flex().flex_col().gap(px(3.)).flex_1().min_h(px(80.)).overflow_y_scroll();
    for name in app.sound_names() {
        let own = app.presets.contains_key(&name);
        let on = if xdm { base == name } else { app.presets.get(&name).is_some_and(|p| p.sound == *app.sound()) };
        list = list.child(sound_row(app, name, own, on, changed && xdm, cx));
    }
    let can_update = xdm && changed && app.presets.contains_key(&base);
    let back = base.clone();
    panel()
        .flex_1()
        .min_w(px(280.))
        .min_h(px(250.))
        .child(
            div().flex().items_center().justify_between().child(title("Your sounds", 23.)).when(app.naming.is_none(), |s| {
                s.child(
                    button("save-preset", Some("plus"), "Save as new", Look::Quiet, cx, |app, window, cx| {
                        app.naming = Some(String::new());
                        app.type_into(InputField::PresetName, window, cx);
                    })
                    .tooltip(tip("Keeps all the steps as they are now, under a name.")),
                )
            }),
        )
        .when(app.naming.is_some(), |s| {
            s.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(app.text_field("preset-name", InputField::PresetName, "Name this sound", px(262.), window, cx))
                    .child(button("keep-preset", Some("check"), "Save", Look::Lit(theme::amber()), cx, |app, _, cx| {
                        app.accept(InputField::PresetName, cx)
                    }))
                    .child(button("cancel-preset", None, "Cancel", Look::Quiet, cx, |app, _, cx| {
                        app.naming = None;
                        cx.notify();
                    })),
            )
        })
        .child(list)
        .when(xdm && changed, |s| {
            s.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .pt_2()
                    .border_t_1()
                    .border_color(theme::line())
                    .child(div().w_full().text_size(px(14.)).child(format!("{base} has changes you did not save.")))
                    .when(can_update, |s| {
                        let name = base.clone();
                        s.child(button("update-preset", Some("check"), "Save them", Look::Lit(theme::amber()), cx, move |app, _, cx| {
                            app.save_sound(name.clone(), cx)
                        }))
                    })
                    .child(button("revert-preset", Some("undo-2"), "Drop them", Look::Quiet, cx, move |app, _, cx| {
                        app.use_sound(&back, cx)
                    })),
            )
        })
}

fn sound_row(app: &MicApp, name: String, own: bool, on: bool, changed: bool, cx: &mut Context<MicApp>) -> Stateful<Div> {
    let (id, group) = (format!("preset-{name}"), SharedString::from(format!("sound-{name}")));
    let (pick, delete) = (name.clone(), name.clone());
    let sure = app.confirm == Some(crate::app::Confirm::ForgetSound(name.clone()));
    let what = match name.as_str() {
        _ if own => None,
        "Clean" => Some("all steps off"),
        _ => Some("as it left the factory"),
    };
    let ink = if on { theme::ink() } else { theme::text() };
    div()
        .id(SharedString::from(id.clone()))
        .debug_selector(move || id)
        .group(group.clone())
        .role(Role::RadioButton)
        .aria_label(name.clone())
        .aria_toggled(if on { Toggled::True } else { Toggled::False })
        .tab_index(0)
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .h(px(38.))
        .pl_3()
        .pr_1()
        .rounded_md()
        .cursor_pointer()
        .text_color(ink)
        .bg(if on { theme::cream() } else { theme::raised().opacity(0.55) })
        .when(!on, |s| s.hover(|s| s.bg(theme::raised())))
        .focus_visible(|s| s.border_2().border_color(theme::amber()))
        .on_click(cx.listener(move |app, _, _, cx| {
            if app.sound_of == Source::Xdm100 {
                app.use_sound(&pick, cx);
            } else if let Some(sound) = sound_called(app, &pick) {
                app.edit_sound(cx, |s| *s = sound);
            }
        }))
        .child(title(name.clone(), 18.).min_w_0().truncate())
        .children(what.map(|w| div().text_size(px(12.5)).opacity(0.75).truncate().child(w)))
        .when(on && changed, |s| s.child(div().text_size(px(12.5)).child("changed")))
        .child(div().flex_1())
        .when(own && !sure, |s| {
            s.child(
                div()
                    .id(SharedString::from(format!("forget-{name}")))
                    .debug_selector({
                        let id = format!("forget-{name}");
                        move || id
                    })
                    .role(Role::Button)
                    .aria_label(format!("Delete {name}"))
                    .p(px(7.))
                    .rounded_md()
                    // Shown for the chosen sound and the one under the mouse.
                    .when(!on, |s| s.opacity(0.0).group_hover(group, |s| s.opacity(1.0)))
                    .hover(|s| s.bg(theme::red().opacity(0.4)))
                    .tooltip(tip(format!("Delete the sound \"{name}\"")))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        cx.stop_propagation();
                        app.confirm = Some(crate::app::Confirm::ForgetSound(delete.clone()));
                        cx.notify();
                    }))
                    .child(icon("trash-2", 16., ink)),
            )
        })
        .when(sure, |s| {
            s.child(button("forget-yes", None, "Delete", Look::Lit(theme::red()), cx, move |app, _, cx| {
                cx.stop_propagation();
                app.confirm = None;
                app.presets.remove(&name);
                app.store_presets(cx);
            }))
            .child(button("forget-no", None, "Keep", if on { Look::Ink } else { Look::Quiet }, cx, |app, _, cx| {
                cx.stop_propagation();
                app.confirm = None;
                cx.notify();
            }))
        })
}

fn sound_called(app: &MicApp, name: &str) -> Option<settings::Sound> {
    let built_in = || settings::builtin_presets().into_iter().find(|(n, _)| *n == name).map(|(_, s)| s);
    app.presets.get(name).map(|p| p.sound.clone()).or_else(built_in)
}
