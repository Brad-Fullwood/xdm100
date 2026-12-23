//! The Sound page: every step the voice passes, in its true order, with the light running through
//! them. Under it the mic, the editor of the open step, and the saved sounds.
use crate::{
    app::{InputField, MicApp},
    controls::{Look, blocked, button, choices, icon, menu, note, on_rack, panel, tip, title, toggle},
    editors,
    header,
    hero::{self, Layer},
    light::{self, Stop, Way},
    mic_view, studio_view, theme, tune_view,
    voice::Pedal,
};
use gpui::{
    Context, Div, Hsla, Role, SharedString, Stateful, Styled, Toggled, Window, canvas, div, linear_color_stop,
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
            Self::Gate => "Gate",
            Self::Compressor => "Compressor",
            Self::Exciter => "Exciter",
            Self::BigBottom => "Big Bottom",
            Self::Clean => "De-noise",
            Self::Deess => "De-esser",
            Self::Equaliser => "Equaliser",
            Self::Steady => "Steady",
            Self::Effects => "Effects",
            Self::Out => "Apps",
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
            Self::Out => !app.hearing().is_empty() && !app.muted(),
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

    /// What it does to the voice at this moment, and the same as a bar from 0 to 1.
    fn now(self, app: &MicApp) -> (String, f32) {
        let n = &app.needles;
        let cut = |db: f32| match db {
            db if db < 0.5 => ("Cuts nothing".into(), 0.0),
            db => (format!("Cuts {db:.0} dB"), db / 24.0),
        };
        let adds = |value: f64| (format!("Adds {value:.0}%"), value as f32 / 100.0);
        match self {
            Self::Effects | Self::Out => {}
            _ if !self.is_on(app) => return ("Off".into(), 0.0),
            _ if app.muted() => return ("Waits".into(), 0.0),
            _ => {}
        }
        match self {
            Self::Gate => cut(n.gate),
            Self::Compressor => cut(n.compressor),
            Self::Exciter => adds(app.sound().get(Param::ExciterMix)),
            Self::BigBottom => adds(app.sound().get(Param::BigBottomDrive)),
            Self::Clean => cut(n.clean),
            Self::Deess => cut(n.deess),
            Self::Equaliser => {
                let bands = app.studio.eq.bands.iter().filter(|b| b.on);
                let most = bands.map(|b| b.gain).max_by(|a, b| a.abs().total_cmp(&b.abs())).unwrap_or(0.0);
                match most {
                    m if m.abs() < 0.5 => ("Flat".into(), 0.0),
                    m => (format!("{} {:.0} dB", if m > 0.0 { "Lifts" } else { "Dips" }, m.abs()), m.abs() as f32 / 12.0),
                }
            }
            Self::Steady => match n.steady {
                db if db.abs() < 0.5 => ("Level".into(), 0.0),
                db => (format!("{} {:.0} dB", if db > 0.0 { "Lifts" } else { "Lowers" }, db.abs()), db.abs() / 12.0),
            },
            Self::Effects => {
                let on: Vec<_> =
                    Pedal::ALL.into_iter().filter(|p| p.is_on(&app.mixer.voice)).map(Pedal::label).collect();
                (if on.is_empty() { "None on".into() } else { on.join(", ") }, on.len() as f32 / 6.0)
            }
            Self::Out => {
                let after = if self.is_on(app) { app.trail.borrow().now() } else { 0.0 };
                (match app.hearing().as_slice() {
                    [] => "None listens".into(),
                    _ if app.muted() => "Hear nothing".into(),
                    [one] => format!("{one} hears"),
                    more => format!("{} hear you", more.len()),
                }, after)
            }
        }
    }
}

/// From this height there is room for the live voice under the editor.
const TALL: f32 = 1240.0;
const VOICE: f32 = 300.0;
/// The lists and dials beside the editor need no more than this, so the live voice takes the rest.
const EDITOR: f32 = 800.0;

pub fn render(app: &MicApp, window: &Window, cx: &mut Context<MicApp>) -> Div {
    let size = window.viewport_size();
    let (small, tall) = (header::narrow(window), f32::from(size.height) >= TALL);
    let gap = px(if small { 10. } else { 16. });
    let xdm = app.sound_of == Source::Xdm100;
    let below = tall && !small && app.step != Step::Out;
    let tune = app.state.tune.as_ref().filter(|_| xdm);
    let editor = match tune {
        Some(tune) => tune_view::render(app, tune, small, cx),
        None => editors::render(app, window, cx),
    };
    let mic = mic_view::input(app, xdm, small, cx);
    let phones = xdm.then(|| mic_view::headphones(app, !small && header::low(window), cx));
    let side = panel()
        .gap_4()
        .child(sounds(app, window, cx))
        .child(div().flex_none().h(px(1.)).bg(theme::line()))
        .child(mic_view::hearers(app, cx));
    let columns = if small {
        div()
            .flex()
            .flex_col()
            .gap(gap)
            .child(editor)
            .child(div().flex().gap(gap).child(mic.flex_1().min_w_0()).children(phones.map(|p| p.flex_none().w(px(236.)))))
            .child(side)
    } else {
        div()
            .flex()
            .gap(gap)
            .flex_grow_1()
            .flex_shrink_0()
            .min_h(px(540.))
            .child(
                div().flex().flex_col().flex_none().gap(gap).w(px(304.)).child(mic.flex_1()).children(phones.map(Styled::flex_none)),
            )
            .child(editor.flex_1().min_w_0())
            .child(side.flex_none().w(px(320.)))
    };
    let mut page = div().flex().flex_col().gap(gap);
    if small && listening(app) {
        page = page.children(hero::mic_check(app, true, cx));
    }
    div()
        .flex()
        .flex_col()
        .gap(gap)
        .child(chain(app, xdm, window, cx))
        .child(page.child(columns).flex_none().map(|s| match (small, below) {
            (true, _) => s,
            (_, true) => s.h(px(EDITOR.min(f32::from(size.height) - 380.0 - VOICE))),
            _ => s.flex_grow_1(),
        }))
        .when(below, |s| s.child(editors::voice(app).flex_1().min_h(px(VOICE))))
}

/// Whether a mic check may show: the voice set up runs one of its own while it listens.
fn listening(app: &MicApp) -> bool {
    !matches!(app.state.tune, Some(Tune::Quiet { .. } | Tune::Speak { .. }))
}

/// Which of the three places a step runs in: the mic, this computer, or on the way to the apps.
fn place_of(i: usize) -> usize {
    match i {
        0..4 => 0,
        4..8 => 1,
        _ => 2,
    }
}

/// The voice as light, on its way through the steps.
fn chain(app: &MicApp, xdm: bool, window: &Window, cx: &mut Context<MicApp>) -> Div {
    let small = header::narrow(window);
    let whole = f32::from(window.viewport_size().width) - header::rail_width(window) - if small { 20. } else { 32. };
    let low = header::low(window);
    let (mic, aside) = (if low { 222.0 } else { 270.0 }, 14.0);
    let (left, right) = if small { (10.0, 10.0) } else { (mic - aside, 14.0) };
    // Steps stand close together, and apart from those that run somewhere else.
    let (close, apart) = if small { (4.0, 10.0) } else { (6.0, 18.0) };
    let wide = (whole - left - right - 2.0 * apart - 7.0 * close) / 10.0;
    let light_at = if small { 60.0 } else if low { 63.0 } else { 80.0 };
    let tall = if small { 150.0 } else if low { 196.0 } else { 240.0 };
    let there = app.state.mic.is_some();
    let muted = app.muted();
    let start = if small { 0.0 } else { (mic * 0.915 - aside) / whole };
    let place = |i: usize| {
        let group = place_of(i) as f32;
        (left + wide * (i as f32 + 0.5) + close * (i as f32 - group) + apart * group) / whole
    };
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
        ends: app.hearing().is_empty().then(|| place(9)),
        live: there && !muted,
        swing: 0.165,
        ground: [0.070, 0.063, 0.058],
    };
    let (trail, screen, clock) = (app.trail.clone(), app.way.clone(), app.clock());
    let loud = if there && !muted { app.trail.borrow().now() } else { 0.0 };
    let ring = if muted { theme::red() } else { theme::live() };
    let mic_height = mic * 533.0 / 640.0;
    let shown = |kind, colour, strength: f32| hero::shown(kind, colour, mic, window).opacity(strength);
    let mut master = || {
        toggle(
            "studio",
            if app.studio.on { "On this computer" } else { "On this computer: off" },
            app.studio.on,
            on_rack(theme::live()),
            cx,
            studio_view::flip_all,
        )
        .py_0()
        .tooltip(tip(
            "Switches the four steps under this line. They run on the computer, for every app, and delay your \
             voice by 0.02 seconds, which nobody notices on a call.",
        ))
        .into_any_element()
    };
    let words = |name: &'static str| {
        div()
            .text_size(px(if small { 12. } else { 13.5 }))
            .line_height(px(16.))
            .whitespace_nowrap()
            .text_color(theme::text().opacity(0.85))
            .child(name)
            .into_any_element()
    };
    let heads = [
        words("Inside the mic"),
        if xdm && !small { master() } else { words("On this computer") },
        words(if small { "Then" } else { "Before the apps" }),
    ];
    // A bracket over the steps that run in one place.
    let mut steps = div().flex().gap(px(apart));
    for (group, head) in heads.into_iter().enumerate() {
        let line = || div().h(px(7.)).border_t_1().border_color(theme::text().opacity(0.45));
        let mine: Vec<_> = Step::ALL
            .into_iter()
            .enumerate()
            .filter(|(i, _)| place_of(*i) == group)
            .map(|(_, step)| if small { chip(app, step, xdm, cx) } else { tile(app, step, xdm, cx) })
            .collect();
        let count = mine.len() as f32;
        steps = steps.child(
            div()
                .flex_none()
                .w(px(wide * count + close * (count - 1.0)))
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .h(px(if small { 16. } else { 24. }))
                        .child(line().mt(px(6.)).w(px(6.)).flex_none().border_l_1())
                        .child(head)
                        .child(line().mt(px(6.)).flex_1().border_r_1()),
                )
                .child(div().flex().gap(px(close)).when(muted, |s| s.opacity(0.62)).children(mine)),
        );
    }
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
        .when(!small, |s| {
            s.child(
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
        })
        .when(app.connected && !there, |s| {
            s.child(
                div()
                    .absolute()
                    .left(px(left))
                    .right(px(right))
                    .top(px(if small { 46. } else { light_at - 22.0 }))
                    .flex()
                    .flex_col()
                    .items_center()
                    .child(title("Plug the XDM-100 into USB", if small { 18. } else { 24. }))
                    .when(!small, |s| s.child(note("Your sound comes back by itself. Changes you make now are used then."))),
            )
        })
        .child(div().absolute().left(px(left)).right(px(right)).top(px(10.)).child(tools(app, xdm, small, cx)))
        .child(div().absolute().left(px(left)).right(px(right)).bottom(px(if small { 10. } else { 12. })).child(steps))
}

/// What helps to judge the sound: hear it, let it be set, compare it, take a change back.
fn tools(app: &MicApp, xdm: bool, small: bool, cx: &mut Context<MicApp>) -> Div {
    let there = app.connected && app.state.mic.is_some();
    let checking = app.state.check.is_some();
    let busy = checking || app.state.tune.is_some();
    let [undo, redo] = app.can_undo();
    let row = div().flex().items_start().gap_2().children(mic_view::which_mic(app, cx));
    if !xdm {
        return row.child(note("This mic has no steps of its own, so the first four run in the mixer."));
    }
    let row = if !there {
        row.child(blocked("mic-check", "Hear yourself back", "The mic is not connected"))
    } else if !small && checking && listening(app) {
        // Over the light, so that nothing under it moves when a check starts.
        row.children(hero::mic_check(app, false, cx).map(|c| c.flex_1().min_w_0()))
    } else if busy {
        row
    } else {
        row.child(
            button("mic-check", Some("play"), "Hear yourself back", Look::Lit(theme::amber()), cx, |app, _, _| {
                app.send(xdm100_core::ipc::Request::MicCheck(true))
            })
            .tooltip(tip("Say something, and it plays back what you sounded like, again and again while you turn dials.")),
        )
        .child(button("tune", Some("wand"), "Set up my voice", Look::Quiet, cx, tune_view::start).tooltip(tip(
            "Read a few lines aloud. It listens to your room and your voice, and sets the gain, the equaliser and \
             the rest to match. You can go back.",
        )))
    };
    row.when(small || !checking, |s| s.child(div().flex_1()))
        .when(there, |s| s.child(compare(app, small, cx)))
        .child(turn_back("undo", "undo-2", false, undo, cx))
        .child(turn_back("redo", "redo-2", true, redo, cx))
}

/// Your sound against the plain mic, or against another saved sound.
fn compare(app: &MicApp, small: bool, cx: &mut Context<MicApp>) -> Div {
    let other = app.kept.is_some();
    let against = app.against.clone().filter(|name| app.saved(name).is_some());
    let name = against.clone().unwrap_or_else(|| "Plain mic".into());
    let names = app.sound_names();
    let items = std::iter::once(("Plain mic".into(), against.is_none()))
        .chain(names.iter().map(|n| (n.clone().into(), against.as_ref() == Some(n))))
        .collect();
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap_1()
        .child(
            choices(
                "compare",
                [(false, "Processed".into()), (true, name.into())],
                &other,
                if other { theme::amber() } else { theme::cream() },
                cx,
                |app, plain, cx| app.hear_plain(plain, cx),
            )
            .id("compare")
            .tooltip(tip("Compare. Everyone in a call hears the one that is lit, so switch back when you are done.")),
        )
        .child(menu(app, "against", if small { "" } else { "Compare with" }, items, cx, move |app, i, cx| {
            app.compare_with(i.checked_sub(1).and_then(|i| names.get(i)).cloned(), cx)
        }))
}

fn turn_back(id: &'static str, glyph: &'static str, forward: bool, able: bool, cx: &mut Context<MicApp>) -> Stateful<Div> {
    let words = if forward { "Do it again, Ctrl+Shift+Z" } else { "Take back the last change to your sound, Ctrl+Z" };
    button(id, Some(glyph), "", Look::Quiet, cx, move |app, _, cx| app.go_back(forward, cx))
        .when(!able, |s| s.opacity(0.4))
        .tooltip(tip(words))
}

/// What a tile and a chip have in common: it opens its step.
fn opens(app: &MicApp, step: Step, xdm: bool, cx: &mut Context<MicApp>) -> Stateful<Div> {
    let i = Step::ALL.into_iter().position(|s| s == step).unwrap_or(0);
    let (open, on, colour) = (app.step == step, step.is_on(app), step.colour());
    let id = format!("step-{i}");
    // Another mic has only the first four steps.
    let able = xdm || step.effect().is_some();
    div()
        .id(SharedString::from(id.clone()))
        .debug_selector(move || id)
        .role(Role::Tab)
        .aria_label(step.name())
        .aria_toggled(if open { Toggled::True } else { Toggled::False })
        .relative()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .justify_between()
        .rounded_md()
        .overflow_hidden()
        .border_1()
        .border_color(if open { colour } else if on { colour.opacity(0.7) } else { theme::line() })
        .text_color(if open { theme::ink() } else { theme::text() })
        .map(|s| {
            if open {
                s.bg(linear_gradient(
                    180.,
                    linear_color_stop(theme::mix(colour, gpui::white(), 0.12), 0.),
                    linear_color_stop(colour, 1.),
                ))
            } else {
                s.bg(theme::panel().opacity(0.92))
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
}

/// How much the step does now.
fn gauge(app: &MicApp, step: Step, part: f32) -> Div {
    div().h(px(5.)).rounded_full().bg(theme::well()).child(
        div()
            .h_full()
            .rounded_full()
            .w(relative(part.clamp(0.0, 1.0)))
            .bg(if app.step == step { theme::text() } else { step.colour() }),
    )
}

/// One step: its name, what it does now, and its switch.
fn tile(app: &MicApp, step: Step, xdm: bool, cx: &mut Context<MicApp>) -> Stateful<Div> {
    let (open, on) = (app.step == step, step.is_on(app));
    let (now, bar) = step.now(app);
    let quiet = !on && !open;
    let flips = !matches!(step, Step::Effects | Step::Out) && (xdm || step.effect().is_some());
    opens(app, step, xdm, cx)
        .h(px(86.))
        .px(px(9.))
        .pt(px(7.))
        .pb(px(6.))
        .child(
            div()
                .child(title(step.name(), 18.).truncate().when(quiet, |s| s.text_color(theme::dim())))
                .child(
                    div()
                        .text_size(px(13.5))
                        .line_height(px(18.))
                        .truncate()
                        .when(quiet, |s| s.text_color(theme::dim()))
                        .child(now),
                ),
        )
        .child(
            div().flex().items_center().gap_2().h(px(24.)).child(gauge(app, step, bar).flex_1()).when(flips, |s| {
                s.child(
                    toggle(step.id(), "", on, on_rack(theme::live()), cx, move |app, cx| step.flip(app, cx))
                        .tooltip(tip(format!("{} {}", step.name(), if on { "off" } else { "on" }))),
                )
            }),
        )
}

/// The same in a small window. Its switch is in the editor.
fn chip(app: &MicApp, step: Step, xdm: bool, cx: &mut Context<MicApp>) -> Stateful<Div> {
    let (now, bar) = step.now(app);
    let quiet = !step.is_on(app) && app.step != step;
    opens(app, step, xdm, cx)
        .h(px(38.))
        .px(px(4.))
        .pt(px(4.))
        .pb(px(6.))
        .tooltip(tip(format!("{}: {}", step.name(), now.to_lowercase())))
        .child(title(if step == Step::Compressor { "Compress" } else { step.name() }, if step.name().len() > 9 { 13. } else { 14. }).text_center().truncate().when(quiet, |s| s.text_color(theme::dim())))
        .child(gauge(app, step, bar))
}

/// The saved sounds, as a list to click.
fn sounds(app: &MicApp, window: &Window, cx: &mut Context<MicApp>) -> Div {
    let xdm = app.sound_of == Source::Xdm100;
    let (base, changed) = app.sound_name();
    let mut list = div().id("sounds").flex().flex_col().gap(px(4.)).min_h(px(110.)).overflow_y_scroll();
    for name in app.sound_names() {
        let own = app.presets.contains_key(&name);
        let on = if xdm { base == name } else { app.presets.get(&name).is_some_and(|p| p.sound == *app.sound()) };
        list = list.child(sound_row(app, name, own, on, changed && xdm, cx));
    }
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .gap_3()
        .child(
            div().flex().flex_none().items_center().justify_between().child(title("Sounds", 23.)).when(app.naming.is_none(), |s| {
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
                    .flex_none()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(app.text_field("preset-name", InputField::PresetName, "Name this sound", px(278.), window, cx))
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
}

/// A saved sound in a few words.
fn about_sound(whole: &crate::app::Whole) -> String {
    let (sound, studio) = (&whole.sound, &whole.studio);
    let on = |effect| sound.enabled.contains(&effect);
    let mut parts = vec![];
    if on(Effect::Gate) {
        parts.push("gate".to_owned());
    }
    if on(Effect::Compressor) {
        parts.push(match sound.get(Param::CompressorRatio) {
            r if r < 2.5 => "gently even",
            r if r < 3.5 => "even",
            _ => "dense",
        }.to_owned());
    }
    if on(Effect::BigBottom) {
        parts.push("warm".to_owned());
    }
    if on(Effect::Exciter) {
        parts.push("crisp".to_owned());
    }
    if studio.on && studio.clean.on {
        parts.push(format!("{:.0}% less noise", studio.clean.amount));
    }
    if parts.is_empty() {
        return "The mic as it is, every step off".into();
    }
    let words = parts.join(", ");
    words[..1].to_uppercase() + &words[1..]
}

/// Which steps a sound has on, as lamps in the order of the chain.
fn steps_of(whole: &crate::app::Whole, ink: Hsla) -> Div {
    let studio = &whole.studio;
    let on = |step: Step| match step {
        Step::Clean => studio.on && studio.clean.on,
        Step::Deess => studio.on && studio.deess.on,
        Step::Equaliser => studio.on && studio.eq.on,
        Step::Steady => studio.on && studio.steady.on,
        _ => step.effect().is_some_and(|e| whole.sound.enabled.contains(&e)),
    };
    div().flex().flex_none().gap(px(3.)).children(Step::ALL[..8].iter().map(|step| {
        let lit = on(*step);
        div()
            .w(px(7.))
            .h(px(13.))
            .rounded(px(2.))
            .border_1()
            .border_color(ink.opacity(if lit { 0.6 } else { 0.28 }))
            .when(lit, |s| s.bg(step.colour()))
    }))
}

fn sound_row(app: &MicApp, name: String, own: bool, on: bool, changed: bool, cx: &mut Context<MicApp>) -> Stateful<Div> {
    let (id, group) = (format!("preset-{name}"), SharedString::from(format!("sound-{name}")));
    let (pick, delete, keep, drop) = (name.clone(), name.clone(), name.clone(), name.clone());
    let sure = app.confirm == Some(crate::app::Confirm::ForgetSound(name.clone()));
    let whole = app.saved(&name);
    let changed = on && changed;
    let what = match name.as_str() {
        _ if changed => "Changed, and not saved yet".into(),
        "RØDE factory" if !own => "As it left the factory".into(),
        _ => whole.as_ref().map(about_sound).unwrap_or_default(),
    };
    let ink = if on { theme::ink() } else { theme::text() };
    let look = if on { Look::Ink } else { Look::Quiet };
    div()
        .id(SharedString::from(id.clone()))
        .debug_selector(move || id)
        .group(group.clone())
        .role(Role::RadioButton)
        .aria_label(name.clone())
        .aria_toggled(if on { Toggled::True } else { Toggled::False })
        .tab_index(0)
        .flex()
        .flex_col()
        .flex_none()
        .gap_2()
        .pl_3()
        .pr_1()
        .py(px(7.))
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
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(title(name.clone(), 18.).truncate())
                        .child(div().text_size(px(13.)).line_height(px(16.)).opacity(0.85).truncate().child(what)),
                )
                .children(whole.filter(|_| !sure).map(|w| steps_of(&w, ink)))
                .when(!sure, |s| {
                    s.child(
                        div()
                            .id(SharedString::from(format!("forget-{name}")))
                            .debug_selector({
                                let id = format!("forget-{name}");
                                move || id
                            })
                            .w(px(30.))
                            .p(px(7.))
                            .rounded_md()
                            .when(own, |s| {
                                s.role(Role::Button)
                                    .aria_label(format!("Delete {name}"))
                                    // Shown for the chosen sound and the one under the mouse.
                                    .when(!on, |s| s.opacity(0.0).group_hover(group, |s| s.opacity(1.0)))
                                    .hover(|s| s.bg(theme::red().opacity(0.4)))
                                    .tooltip(tip(format!("Delete the sound \"{name}\"")))
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        cx.stop_propagation();
                                        app.confirm = Some(crate::app::Confirm::ForgetSound(delete.clone()));
                                        cx.notify();
                                    }))
                                    .child(icon("trash-2", 16., ink))
                            }),
                    )
                })
                .when(sure, |s| {
                    s.child(button("forget-yes", None, "Delete", Look::Lit(theme::red()), cx, move |app, _, cx| {
                        cx.stop_propagation();
                        app.confirm = None;
                        app.presets.remove(&name);
                        app.store_presets(cx);
                    }))
                    .child(button("forget-no", None, "Keep", look, cx, |app, _, cx| {
                        cx.stop_propagation();
                        app.confirm = None;
                        cx.notify();
                    }))
                }),
        )
        .when(changed && !sure, |s| {
            s.child(
                div()
                    .flex()
                    .gap_2()
                    .when(own, |s| {
                        s.child(button("update-preset", Some("check"), "Save", Look::InkChosen, cx, move |app, _, cx| {
                            cx.stop_propagation();
                            app.save_sound(keep.clone(), cx)
                        }))
                    })
                    .child(button("revert-preset", Some("undo-2"), "Drop the changes", Look::Ink, cx, move |app, _, cx| {
                        cx.stop_propagation();
                        app.use_sound(&drop, cx)
                    })),
            )
        })
}

fn sound_called(app: &MicApp, name: &str) -> Option<settings::Sound> {
    let built_in = || settings::builtin_presets().into_iter().find(|(n, _)| *n == name).map(|(_, s)| s);
    app.presets.get(name).map(|p| p.sound.clone()).or_else(built_in)
}
