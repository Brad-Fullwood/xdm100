//! The Sound page: every step the voice passes, in its true order, with the light running through
//! them. Under it the mic, the editor of the open step, and the saved sounds.
use crate::{
    aside_view,
    bar::Scrolls,
    app::{Confirm, InputField, MicApp},
    controls::{Look, blocked, button, choices, format as shown, icon, note, on_rack, panel, tip, title, toggle},
    compare_view, editors,
    header,
    hero::{self, Layer},
    history,
    light::{self, Front, Stop, Way},
    mic_view, studio_view, theme, tune_view,
    voice::Pedal,
};
use gpui::{
    Context, Div, Hsla, Role, SharedString, Stateful, Styled, Toggled, Window, canvas, div, linear_color_stop,
    linear_gradient, prelude::*, px,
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
            Self::Steady => theme::steady(),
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
            Self::Out => !app.hearing().is_empty() && !app.muted() && app.state.mic.is_some(),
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

    /// What it is set to in a sound, or nothing when it is off.
    pub fn set_to(self, whole: &crate::app::Whole) -> Option<String> {
        let (sound, studio) = (&whole.sound, &whole.studio);
        let dial = |p: Param| shown(&p.spec(), sound.get(p));
        let amount = |on: bool, amount: f64| (studio.on && on).then(|| format!("{amount:.0}%"));
        if let Some(effect) = self.effect() {
            return sound.enabled.contains(&effect).then(|| match self {
                Self::Gate => format!("Closes under {}", dial(Param::GateThreshold)),
                Self::Compressor => format!("{} over {}", dial(Param::CompressorRatio), dial(Param::CompressorThreshold)),
                Self::Exciter => format!("{} from {}", dial(Param::ExciterMix), dial(Param::ExciterTune)),
                _ => format!("{} under {}", dial(Param::BigBottomDrive), dial(Param::BigBottomTune)),
            });
        }
        match self {
            Self::Clean => amount(studio.clean.on, studio.clean.amount),
            Self::Deess => amount(studio.deess.on, studio.deess.amount),
            Self::Steady => amount(studio.steady.on, studio.steady.amount),
            Self::Equaliser => (studio.on && studio.eq.on).then(|| curve_in_words(&studio.eq)),
            _ => None,
        }
    }

    /// The most it did to the level just now, in dB. It stands long enough to be read.
    pub fn did(self, past: &history::History) -> f32 {
        match self {
            Self::Gate => past.most(1.2, |r| r.gate.map_or(0.0, history::taken)),
            Self::Compressor => past.most(1.2, |r| r.squeezed),
            Self::Clean => past.most(1.2, |r| r.clean),
            // There is not an S in every second.
            Self::Deess => past.most(2.5, |r| r.deess),
            Self::Steady => past.most(1.2, |r| r.steady),
            _ => 0.0,
        }
    }

    /// The number of this step is the most of a moment, so that it can be read, and says of which.
    pub fn held(self) -> Option<&'static str> {
        match self {
            Self::Gate | Self::Compressor | Self::Clean => Some("Peak, last second"),
            Self::Deess => Some("Peak, last 2.5 s"),
            _ => None,
        }
    }

    /// What it does to the voice at this moment, and the same as a bar from 0 to 1.
    pub fn now(self, app: &MicApp) -> (String, f32) {
        let n = &app.needles;
        let past = app.history.borrow();
        let ours = app.sound_of == Source::Xdm100;
        // The same numbers as the picture of the step. Another mic has no picture of its own.
        let most = |needle: f32| if ours { self.did(&past) } else { needle };
        // The lights are made from the number beside them, so that the two always agree.
        let cut = |db: f32| (format!("Cuts {:.0} dB", db.max(0.0)), db.max(0.0).round() / 24.0);
        let adds = |value: f64| (format!("Adds {value:.0}%"), value as f32 / 100.0);
        match self {
            Self::Effects | Self::Out => {}
            // The set-up turns it off to hear the plain voice, and it comes back by itself.
            _ if ours && setting_up(app) && !self.is_on(app) && app.before_tune.as_ref().is_some_and(|w| self.set_to(w).is_some()) => {
                return ("Paused".into(), 0.0);
            }
            _ if !self.is_on(app) => return ("Off".into(), 0.0),
            // Nothing passes it now, so it says what it is set to.
            _ if ours && (app.muted() || app.state.mic.is_none()) => {
                let set = self.set_to(&app.in_use()).unwrap_or_default();
                return (set.strip_prefix("Closes u").map_or(set.clone(), |rest| format!("U{rest}")), 0.0);
            }
            _ => {}
        }
        match self {
            Self::Gate => cut(most(n.gate)),
            Self::Compressor => cut(most(n.compressor)),
            Self::Exciter => adds(app.sound().get(Param::ExciterMix)),
            Self::BigBottom => adds(app.sound().get(Param::BigBottomDrive)),
            Self::Clean => cut(most(n.clean)),
            Self::Deess => cut(most(n.deess)),
            Self::Equaliser => {
                let most = app.studio.eq.bands.iter().filter(|b| b.on).map(|b| b.gain.abs()).fold(0.0, f64::max);
                (curve_in_words(&app.studio.eq), most as f32 / 12.0)
            }
            Self::Steady => match most(n.steady) {
                db if db.abs() < 0.5 => ("Level".into(), 0.0),
                db => (format!("{} {:.0} dB", if db > 0.0 { "Lifts" } else { "Cuts" }, db.abs()), db.abs().round() / 12.0),
            },
            Self::Effects => {
                let on: Vec<_> =
                    Pedal::ALL.into_iter().filter(|p| p.is_on(&app.mixer.voice)).map(Pedal::label).collect();
                (if on.is_empty() { "None on".into() } else { on.join(", ") }, on.len() as f32 / 6.0)
            }
            Self::Out => {
                let after = if self.is_on(app) { app.trail.borrow().now() } else { 0.0 };
                (match app.hearing().as_slice() {
                    [] if app.call_elsewhere() => "Call on other mic".into(),
                    [] => "None listens".into(),
                    _ if app.muted() || app.state.mic.is_none() => "Hear nothing".into(),
                    [one] => format!("{one} hears"),
                    more => format!("{} hear you", more.len()),
                }, after)
            }
        }
    }
}

/// The most that the points lift and dip.
fn curve_in_words(eq: &xdm100_core::studio::Eq) -> String {
    let gains = || eq.bands.iter().filter(|b| b.on).map(|b| b.gain);
    let (up, down) = (gains().fold(0.0, f64::max), gains().fold(0.0, f64::min));
    // As exact as its dial, so that no two places say another number.
    let exact = |gain: f64| format!("{gain:+.1}").trim_end_matches(".0").to_owned();
    match (up >= 0.5, down <= -0.5) {
        (true, true) => format!("{} and {} dB", exact(up), exact(down)),
        (true, _) => format!("Up to {} dB", exact(up)),
        (_, true) => format!("Down to {} dB", exact(down)),
        _ => "Flat".into(),
    }
}

/// From this height there is room for the live voice under the editor.
const TALL: f32 = 1240.0;

pub fn render(app: &MicApp, window: &Window, cx: &mut Context<MicApp>) -> Div {
    let size = window.viewport_size();
    let small = header::narrow(window);
    let gap = px(if small { 10. } else { 16. });
    let xdm = app.sound_of == Source::Xdm100;
    let wide = f32::from(size.width) > 1700.0;
    let (offered, below) = (voice_offered(window), voice_below(app, window));
    let tune = app.state.tune.as_ref().filter(|_| xdm);
    if let Some(comparing) = app.comparing.as_ref().filter(|_| xdm && !setting_up(app)) {
        return compare_view::render(app, comparing, window, cx);
    }
    let editor = match tune {
        Some(tune) => tune_view::render(app, tune, small, wide, window, cx),
        None => editors::render(app, window, cx),
    };
    let low = !small && header::low(window);
    let waits = setting_up(app) && xdm;
    let mic = mic_view::input(app, xdm, small, low, offered, cx);
    let phones = xdm.then(|| mic_view::headphones(app, low || small, cx));
    let columns = if small {
        let mic = asleep(mic, waits);
        div()
            .flex()
            .flex_col()
            .gap(gap)
            .child(mic)
            .child(editor)
            .children(phones.map(|phones| {
                let rumble = mic_view::rumble_card(app, cx);
                asleep(div().flex().gap(gap).children([rumble, phones].map(|s| s.flex_1().min_w_0().justify_center())), waits)
            }))
            .child(asleep(panel().child(sounds(app, true, window, cx)), waits))
    } else {
        // The mic with its level takes what the headphones leave.
        let left = asleep(
            div().debug_selector(|| "left-column".into()).flex().flex_col().flex_none().w(px(if header::huge(window) { 380. } else if header::tight(window) { 284. } else { 304. })).gap(gap).child(mic.flex_1().min_h_0().debug_selector(|| "the-mic".into())).children(phones.map(|s| s.flex_none().debug_selector(|| "the-phones".into()))),
            waits,
        );
        // A set height, so that a list in it scrolls and does not push the rest out of the window.
        div()
            .flex()
            .gap(gap)
            .flex_none()
            .h(px(row_height(app, window)))
            .child(left)
            .child(div().flex().flex_col().flex_1().min_w_0().child(editor.flex_1().min_h_0()))
            .child(asleep(panel().flex_none().w(px(if header::huge(window) { 420. } else if header::tight(window) { 284. } else { 320. })).child(sounds(app, false, window, cx)), waits))
    };
    let mut page = div().flex().flex_col().gap(gap);
    if small && !setting_up(app) {
        page = page.children(hero::mic_check(app, true, true, cx));
    }
    div()
        .flex()
        .flex_col()
        .gap(gap)
        .child(chain(app, xdm, window, cx))
        .child(page.child(columns).flex_none())
        .when(offered, |s| s.child(if below { voice(app, window, cx) } else { voice_bar(cx) }))
}

/// What the strip, the steps and the space around them leave of the window.
fn page_height(window: &Window) -> f32 {
    f32::from(window.viewport_size().height) - if header::low(window) { 306.0 } else if header::huge(window) { 414.0 } else { 350.0 }
}

/// The bar that the live voice is closed to.
const BAR: f32 = 46.0;

fn voice_bar(cx: &mut Context<MicApp>) -> Div {
    let open = |app: &mut MicApp, _: &mut Window, cx: &mut Context<MicApp>| {
        app.voice_open = true;
        cx.notify();
    };
    panel()
        .flex_none()
        .h(px(BAR))
        .py_0()
        .flex_row()
        .items_center()
        .gap_4()
        .child(title("Your voice, as every app gets it", 18.).flex_none())
        .child(div().flex_1().min_w_0().child(note("A live picture of how loud each pitch is, from low notes to sharp ones.").truncate()))
        .child(button("voice-show", Some("chevron-up"), "Show", Look::Quiet, cx, open))
}

fn voice(app: &MicApp, window: &Window, cx: &mut Context<MicApp>) -> Div {
    let close = |app: &mut MicApp, _: &mut Window, cx: &mut Context<MicApp>| {
        app.voice_open = false;
        cx.notify();
    };
    editors::voice(app)
        .flex_none()
        .h(px(voice_height(window)))
        .child(div().absolute().top(px(10.)).right(px(14.)).child(button("voice-hide", Some("chevron-down"), "Hide", Look::Quiet, cx, close)))
}

fn voice_height(window: &Window) -> f32 {
    (page_height(window) * 0.28).clamp(260.0, 360.0)
}

/// The height of the mic, the editor and the sounds beside each other.
pub fn row_height(app: &MicApp, window: &Window) -> f32 {
    let under = match (voice_offered(window), app.voice_open) {
        (false, _) => 0.0,
        (true, false) => BAR + 16.0,
        (true, true) => voice_height(window) + 16.0,
    };
    (page_height(window) - under).max(494.0)
}

/// Whether the live voice stands open under the open step.
pub fn voice_below(app: &MicApp, window: &Window) -> bool {
    app.voice_open && voice_offered(window)
}

/// Whether there is room for it.
fn voice_offered(window: &Window) -> bool {
    let size = window.viewport_size();
    f32::from(size.height) >= TALL && !header::narrow(window)
}

/// Whether the voice set-up listens now. It runs a mic check of its own, so no other may show.
pub fn setting_up(app: &MicApp) -> bool {
    matches!(app.state.tune, Some(Tune::Quiet { .. } | Tune::Speak { .. }))
}

/// The set-up is done, and the old and the new sound wait for a choice.
pub fn two_sounds(app: &MicApp) -> bool {
    app.before_tune.is_some() && matches!(app.state.tune, Some(Tune::Done(_)))
}

/// A part that cannot be used while the set-up listens, so that nothing is changed under it.
fn asleep(part: Div, asleep: bool) -> Div {
    part.when(asleep, |s| s.relative().opacity(0.45).child(div().id("asleep").absolute().inset_0().occlude()))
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
    let huge = header::huge(window);
    // The mic stands away from the edge, so that the voice can be seen on its way into it.
    let (mic, aside) = if low { (224.0, if header::tight(window) { 26.0 } else { 40.0 }) } else if huge { (350.0, 84.0) } else { (270.0, 48.0) };
    let (left, right) = if small { (10.0, 10.0) } else { (mic + aside, 14.0) };
    // Steps stand close together, and apart from those that run somewhere else.
    let (close, apart) = if small { (4.0, 10.0) } else { (6.0, 18.0) };
    let wide = (whole - left - right - 2.0 * apart - 7.0 * close) / 10.0;
    let light_at = if small { 52.0 } else if low { 63.0 } else if huge { 110.0 } else { 80.0 };
    let short = small && f32::from(window.viewport_size().height) < 700.0;
    let tall = if short { 136.0 } else if small { 164.0 } else if low { 196.0 } else if huge { 304.0 } else { 240.0 };
    let there = app.state.mic.is_some();
    let muted = app.muted();
    let start = if small { 0.0 } else { (mic * hero::TAIL.0 + aside) / whole };
    let place = |i: usize| {
        let group = place_of(i) as f32;
        (left + wide * (i as f32 + 0.5) + close * (i as f32 - group) + apart * group) / whole
    };
    // The set-up measures the mic itself, before the steps on this computer.
    let listens = setting_up(app);
    let stops = Step::ALL
        .into_iter()
        .enumerate()
        .map(|(i, step)| Stop { at: place(i), colour: (there && step.is_on(app) && !(listens && (4..8).contains(&i))).then(|| light::rgb(step.colour())) })
        .collect();
    let mic_height = mic * hero::TALL;
    let front = (!small).then_some(Front {
        x: aside + mic * hero::HEAD.0,
        y: light_at - mic_height * (hero::TAIL.1 - hero::HEAD.1),
        reach: mic * hero::HEAD.2,
    });
    let way = Way {
        start,
        front,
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
    let shown = |kind, colour, strength: f32| hero::shown(kind, colour, mic, window).opacity(strength);
    let mut master = || {
        toggle(
            "studio",
            "On this computer: all off",
            app.studio.on,
            on_rack(theme::live()),
            cx,
            studio_view::flip_all,
        )
        .py_0()
        .tooltip(tip(
            "Switches the steps under this line on again.",
        ))
        .into_any_element()
    };
    let words = |name: &'static str| {
        div()
            .text_size(px(if small { 12. } else { 13.5 }))
            .line_height(px(16.))
            .whitespace_nowrap()
            // Over the light, which is bright just here on a laptop.
            .px(px(5.))
            .rounded_sm()
            .bg(theme::well().opacity(0.72))
            .text_color(theme::text().opacity(0.9))
            .child(name)
            .into_any_element()
    };
    let heads = [
        words("Inside the mic"),
        if xdm && !small && !app.studio.on { master() } else { words("On this computer") },
        words(if small { "Out" } else { "Going out" }),
    ];
    // A bracket over the steps that run in one place.
    let mut steps = div().flex().gap(px(apart));
    for (group, head) in heads.into_iter().enumerate() {
        let line = || div().h(px(7.)).border_t_1().border_color(theme::text().opacity(0.45));
        let mine: Vec<_> = Step::ALL
            .into_iter()
            .enumerate()
            .filter(|(i, _)| place_of(*i) == group)
            .map(|(_, step)| if small { chip(app, step, xdm, cx) } else { tile(app, step, xdm, header::tight(window), !editors::wide(window), cx) })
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
                .child(div().flex().gap(px(close)).when(!there || setting_up(app), |s| s.opacity(if there { 0.62 } else { 0.8 })).children(mine)),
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
                    .left(px(aside))
                    .top(px(light_at - mic_height * hero::TAIL.1))
                    .w(px(mic))
                    .h(px(mic_height))
                    .when(!there, |s| s.opacity(0.4))
                    .child(shown(Layer::Body, theme::text(), 1.0))
                    .child(shown(Layer::Voice, theme::hot(), (loud * 1.15).min(1.0)))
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
        .child(div().absolute().left(px(left)).right(px(right)).when(!small, |s| s.pl(px(14.))).top(px(if short { 6. } else { 10. })).child(tools(app, xdm, small, editors::wide(window), cx)))
        .child(div().absolute().left(px(left)).right(px(right)).bottom(px(if short { 6. } else if small { 10. } else { 12. })).child(steps))
}

/// What helps to judge the sound: hear it, let it be set, compare it, take a change back.
fn tools(app: &MicApp, xdm: bool, small: bool, roomy: bool, cx: &mut Context<MicApp>) -> Div {
    let there = app.connected && app.state.mic.is_some();
    let checking = app.state.check.is_some();
    let busy = checking || app.state.tune.is_some();
    let row = div().flex().map(|s| if checking { s.items_start() } else { s.items_center() }).gap_2().children(mic_view::which_mic(app, cx));
    if !xdm {
        return row.child(note("This mic has no steps of its own, so the first four run in the mixer."));
    }
    // What needs a voice waits in the same way without a mic and while muted.
    let silent = if !there { Some("The mic is not connected") } else { app.muted().then_some("You are muted, so there is nothing to hear") };
    let hear = if small { "Hear yourself" } else { "Hear yourself back" };
    let row = if let Some(why) = silent.filter(|_| !checking) {
        row.child(blocked("mic-check", hear, why))
            .child(blocked("tune", if small { "Set up" } else { "Set up my voice" }, why))
            .when(there && !small, |s| s.children(aside_view::either("private-on", false, app, cx)))
    } else if app.confirm == Some(Confirm::TuneInCall) && !busy {
        let who = app.hearing().join(" and ");
        let other = app.other_mic_in_use();
        let words = if other {
            "Another microphone is in use. Mute it in the other app first.".to_owned()
        } else if who.is_empty() {
            "Other apps may hear you during set-up.".to_owned()
        } else if small {
            format!("{who} will hear this.")
        } else {
            format!("{who} will hear you during the set-up, unless you start in private.")
        };
        // The answers belong to the question, so they follow it at once. Without the room they go under it together.
        let answers = div()
            .flex()
            .flex_none()
            .gap_2()
            .when(!other, |s| s.child(aside_view::keep_out("tune-private", if small { "In private" } else { "Start in private" }, Look::Lit(theme::amber()), app, cx)))
            .child(button("tune-yes", None, "Let them hear it", Look::Quiet, cx, |app, _, _| tune_view::begin(app)))
            .child(button("tune-no", None, "Not now", Look::Quiet, cx, |app, _, cx| {
                app.confirm = None;
                cx.notify();
            }));
        return div()
            .debug_selector(|| "tune-asks".into())
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(px(20.))
            .gap_y(px(4.))
            .px_3()
            .py(px(5.))
            .rounded_md()
            .bg(theme::panel())
            .border_2()
            .border_color(theme::amber())
            .child(
                div()
                    .debug_selector(|| "tune-asks-what".into())
                    .flex()
                    .items_center()
                    .gap_2()
                    .max_w_full()
                    .child(icon("triangle-alert", 20., theme::amber()).flex_none())
                    .child(title(words, if small { 16. } else { 18. }).min_w_0().truncate()),
            )
            .child(answers);
    } else if !small && checking && !setting_up(app) {
        // Over the light, so that nothing under it moves when a check starts.
        row.children(hero::mic_check(app, false, !roomy, cx).map(|c| c.flex_1().min_w_0()))
    } else if busy {
        // After the set-up the steps under this are of the sound that goes out, which need not be the new one.
        row.when(two_sounds(app), |s| {
            let (which, whose) = if app.kept.is_some() { ("Old sound", theme::cream()) } else { ("New sound", theme::live()) };
            let to = match app.hearing().as_slice() {
                [] if app.private() => "only this app hears it".to_owned(),
                [] => "going out now".to_owned(),
                [one] => format!("{one} hears it now"),
                more => format!("{} apps hear it now", more.len()),
            };
            s.child(
                div()
                    .debug_selector(|| "which-steps".into())
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py(px(3.))
                    .rounded_md()
                    .bg(theme::well().opacity(0.8))
                    .child(title(which, 18.).text_color(whose))
                    .child(div().text_size(px(14.)).child(to)),
            )
        })
    } else {
        row.child(
            button("mic-check", Some("play"), hear, Look::Lit(theme::amber()), cx, |app, _, _| {
                app.send(xdm100_core::ipc::Request::MicCheck(true))
            })
            .tooltip(tip("Say something, and it plays back what you sounded like, again and again while you turn dials.")),
        )
        .child(button("tune", Some("wand"), if small { "Set up" } else { "Set up my voice" }, Look::Quiet, cx, tune_view::start).tooltip(tip(
            "Read a few lines aloud. It listens to your room and your voice, and sets the gain, the equaliser and \
             the rest to match. You can go back.",
        )))
        .when(!small, |s| s.children(aside_view::either("private-on", false, app, cx)))
    };
    let back = app.going_back(false);
    let says = back.clone().filter(|_| roomy && !busy).map(|what| {
        div()
            .min_w_0()
            .truncate()
            .px(px(6.))
            .rounded_sm()
            .bg(theme::well().opacity(0.72))
            .text_size(px(13.5))
            .text_color(theme::text().opacity(0.8))
            .child(format!("Last change: {what}"))
    });
    // The two that go back stand at the end of the row at every size, also during a check.
    row.when(!busy, |s| {
        let compare = compare(app, small, cx);
        // It keeps its place while there is nothing to compare.
        s.child(match silent.filter(|_| app.kept.is_none()) {
            None => compare,
            Some(why) => div()
                .relative()
                .flex_none()
                .opacity(0.5)
                .child(compare)
                .child(div().id("compare-waits").absolute().inset_0().occlude().cursor_not_allowed().tooltip(tip(why))),
        })
        // Without a mic the picture under it says what to do.
        .when(there && roomy && silent.is_some(), |s| {
            s.child(div().ml_2().px(px(6.)).rounded_sm().bg(theme::well().opacity(0.72)).text_size(px(14.)).child("Unmute to use these."))
        })
    })
    // In a narrow window the gap before the two arrows is just wide enough for it.
    .when(small && !busy && silent.is_none(), |s| s.child(div().flex_1()).children(aside_view::either("private-on", true, app, cx)))
    .when(small || !checking, |s| s.child(div().flex_1()))
    .children(says)
    .child(turn_back("undo", false, back, cx))
    .child(turn_back("redo", true, app.going_back(true), cx))
}

pub(crate) fn output_label(app: &MicApp, small: bool) -> String {
    match app.hearing().as_slice() {
        [] if app.private() => "Private:".into(),
        [] if small => "Output".into(),
        [] => "Going out:".into(),
        [one] if small && one.len() <= 5 => format!("{one}:"),
        [_] if small => "1 app:".into(),
        more if small => format!("{} apps:", more.len()),
        [one] if one.len() <= 18 => format!("{one} hears:"),
        [_] => "1 app hears:".into(),
        more => format!("{} apps hear:", more.len()),
    }
}

/// Your sound against the plain mic. Saved sounds are compared on a page of their own, from one take.
fn compare(app: &MicApp, small: bool, cx: &mut Context<MicApp>) -> Div {
    let other = app.kept.is_some();
    // What is chosen here is what goes out, so it says to whom.
    let to = output_label(app, small);
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap_1()
        .when(!small, |s| s.ml(px(10.)))
        .child(div().px(px(if small { 3. } else { 6. })).rounded_sm().bg(theme::well().opacity(0.72)).text_size(px(14.)).map(|s| if small { s.w(px(66.)).text_right() } else { s.max_w(px(220.)) }).truncate().child(to))
        .child(
            choices(
                "compare",
                [(false, "Your sound".into()), (true, "Plain mic".into())],
                &other,
                if other { theme::amber() } else { theme::cream() },
                cx,
                |app, plain, cx| app.hear_plain(plain, cx),
            )
            .id("compare")
            .tooltip(tip(if app.private() {
                "You are private, so only this app gets the one that is lit."
            } else {
                "Everyone in a call hears the one that is lit, so switch back when you are done."
            })),
        )
}

fn turn_back(id: &'static str, forward: bool, what: Option<String>, cx: &mut Context<MicApp>) -> Div {
    let (glyph, does, keys) =
        if forward { ("redo-2", "Do again", "Ctrl+Shift+Z") } else { ("undo-2", "Take back", "Ctrl+Z") };
    let able = what.is_some();
    let words = match what {
        Some(what) => format!("{does}: {what} ({keys})"),
        None if forward => "Nothing to do again".into(),
        None => "Nothing to take back yet".into(),
    };
    let button = button(id, Some(glyph), "", Look::Quiet, cx, move |app, _, cx| app.go_back(forward, cx))
        .bg(theme::panel())
        .when(able, |s| s.border_color(theme::dim()))
        .when(!able, |s| s.opacity(0.7))
        .tooltip(tip(words));
    // The light runs behind them, so they need a ground of their own.
    div().flex_none().rounded_md().bg(theme::well()).child(button)
}

fn is_open(app: &MicApp, step: Step) -> bool {
    app.step == step && app.state.tune.is_none()
}


/// What a tile and a chip have in common: it opens its step.
fn opens(app: &MicApp, step: Step, xdm: bool, cx: &mut Context<MicApp>) -> Stateful<Div> {
    let i = Step::ALL.into_iter().position(|s| s == step).unwrap_or(0);
    // While the set-up listens no step is open.
    let (open, on, colour) = (is_open(app, step), step.is_on(app), step.colour());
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
        .map(|s| if open { s.border_2() } else { s.border_1() })
        .border_color(if open { colour } else if on { colour.opacity(0.7) } else { theme::line() })
        .text_color(if is_open(app, step) { theme::ink() } else { theme::text() })
        .map(|s| {
            if open {
                // As pale as its plate below while it is off.
                let colour = if on || matches!(step, Step::Effects | Step::Out) { colour } else { theme::faded(colour) };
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

/// How much the step does now, as the lamps of a meter. A plain bar looks like something to drag.
fn gauge(app: &MicApp, step: Step, part: f32) -> Div {
    const LAMPS: usize = 8;
    let lit = (part.clamp(0.0, 1.0) * LAMPS as f32).ceil() as usize;
    let on = is_open(app, step);
    let (full, empty) = if on { (theme::ink(), theme::ink().opacity(0.2)) } else { (step.colour(), theme::text().opacity(0.13)) };
    div().flex().gap(px(2.)).children((0..LAMPS).map(|i| {
        div().flex_1().h(px(6.)).rounded(px(1.5)).bg(if i < lit { full } else { empty })
    }))
}

/// The mark of a step: lamps for what it does now, and for the three that only shape the tone their shape, which moves
/// with their dials and not with the voice.
fn sign(app: &MicApp, step: Step, part: f32) -> Div {
    if !step.is_on(app) || !matches!(step, Step::Exciter | Step::BigBottom | Step::Equaliser) {
        return gauge(app, step, part);
    }
    let colour = if is_open(app, step) { theme::ink() } else { step.colour() };
    // The mic does not say how much it adds in dB, so the first two show where and roughly how much. Muted they stay.
    let part = match step {
        Step::Exciter => app.sound().get(Param::ExciterMix) as f32 / 100.0,
        Step::BigBottom => app.sound().get(Param::BigBottomDrive) as f32 / 100.0,
        _ => part,
    };
    let heights: Vec<f32> = match step {
        Step::Equaliser => studio_view::curve_of(&app.studio.eq.bands),
        _ => (0..=24)
            .map(|i| {
                let x = i as f32 / 24.0;
                let x = if step == Step::Exciter { x } else { 1.0 - x };
                0.12 + part.clamp(0.0, 1.0) * 0.8 / (1.0 + (-(x - 0.68) * 16.0).exp())
            })
            .collect(),
    };
    div().h(px(14.)).child(
        canvas(|_, _, _| (), move |area, (), window, _| {
            let at = |i: usize| {
                gpui::point(
                    area.left() + area.size.width * (i as f32 / (heights.len() - 1) as f32),
                    area.bottom() - area.size.height * heights[i].clamp(0.04, 0.96),
                )
            };
            let line: Vec<_> = (0..heights.len()).map(at).collect();
            history::stroke(&line, 2.0, colour, window);
        })
        .size_full(),
    )
}

/// Its name and what it does, for where a long word would be cut off.
pub fn briefly(step: Step, now: &str) -> (&'static str, String) {
    let name = match step {
        Step::Compressor => "Comp.",
        Step::Equaliser => "EQ",
        _ => step.name(),
    };
    // An app's name stands alone.
    let now = match now {
        "None listens" => "None".into(),
        "Call on other mic" => "Other mic".into(),
        "Hear nothing" => "Silent".into(),
        // The colour and the lights say that it is a cut.
        _ => match now.strip_prefix("Cuts ") {
            Some("0 dB") => "0 dB".into(),
            Some(cut) => format!("\u{2212}{cut}"),
            None => now.trim_end_matches(" hears").replace(" and ", "/"),
        },
    };
    (name, if step == Step::Equaliser { now.trim_end_matches(" dB").into() } else { now })
}

/// One step: its name, what it does now, and its switch.
/// `stack` puts its mark in a row of its own.
fn tile(app: &MicApp, step: Step, xdm: bool, tight: bool, stack: bool, cx: &mut Context<MicApp>) -> Stateful<Div> {
    let (open, on) = (is_open(app, step), step.is_on(app));
    let (now, bar) = step.now(app);
    let (name, now) = if tight { briefly(step, &now) } else { (step.name(), now.to_string()) };
    let quiet = !on && !open;
    let flips = !matches!(step, Step::Effects | Step::Out) && (xdm || step.effect().is_some());
    opens(app, step, xdm, cx)
        .tooltip(tip(says(step)))
        .h(px(86.))
        // The frame of the open one is a pixel wider, and its words stay where they were.
        .px(px(if open { 8. } else { 9. }))
        .pt(px(if open { 6. } else { 7. }))
        .pb(px(if open { 5. } else { 6. }))
        .child(
            div()
                .child(title(name, if tight { 15.5 } else { 18. }).truncate().when(quiet, |s| s.text_color(theme::dim())))
                .child(
                    div()
                        .text_size(px(13.5))
                        .line_height(px(18.))
                        .truncate()
                        .when(quiet, |s| s.text_color(theme::dim()))
                        .child(now),
                ),
        )
        // Beside a switch it needs more room than a narrow tile has.
        .when(stack && flips, |s| s.child(sign(app, step, bar)))
        .child(
            div().flex().items_center().gap_2().justify_end().h(px(if stack && flips { 20. } else { 24. }))
                .when(!(stack && flips), |s| s.child(sign(app, step, bar).flex_1())).when(flips, |s| {
                s.child(
                    toggle(step.id(), "", on, on_rack(theme::live()), cx, move |app, cx| step.flip(app, cx))
                        .tooltip(tip(format!("{} {}", step.name(), if on { "off" } else { "on" }))),
                )
            }),
        )
}

/// The same words in the middle of a sentence. Only the first letter changes, as "dB" has a capital of its own.
pub fn small_first(words: &str) -> String {
    let mut letters = words.chars();
    letters.next().map_or(String::new(), |first| first.to_lowercase().chain(letters).collect())
}

/// What a tile is for. What it does now stands on it already, and a tip that changes cannot be read.
fn says(step: Step) -> String {
    let does = match step {
        Step::Gate => "silent between your words",
        Step::Compressor => "turns loud words down",
        Step::Exciter => "adds sparkle",
        Step::BigBottom => "adds depth",
        Step::Clean => "takes out fans and keys",
        Step::Deess => "softens sharp S sounds",
        Step::Equaliser => "deep, middle and sharp notes",
        Step::Steady => "keeps you equally loud",
        Step::Effects => "echo, robot and others",
        Step::Out => "who hears you",
    };
    format!("{}: {does}", step.name())
}

/// The same in a small window. Its switch is in the editor.
fn chip(app: &MicApp, step: Step, xdm: bool, cx: &mut Context<MicApp>) -> Stateful<Div> {
    let (now, bar) = step.now(app);
    let quiet = !step.is_on(app) && !is_open(app, step);
    opens(app, step, xdm, cx)
        .h(px(52.))
        .px(px(if is_open(app, step) { 2. } else { 3. }))
        .pt(px(if is_open(app, step) { 3. } else { 4. }))
        .pb(px(if is_open(app, step) { 5. } else { 6. }))
        .tooltip(tip(says(step)))
        .child(title(briefly(step, "").0, 13.).text_center().truncate().when(quiet, |s| s.text_color(theme::dim())))
        .child(
            div()
                .text_size(px(11.5))
                .line_height(px(13.))
                .text_center()
                .truncate()
                .when(quiet, |s| s.text_color(theme::dim()))
                .child(briefly(step, &now).1),
        )
        .child(sign(app, step, bar))
}

/// The saved sounds, as a list to click.
fn sounds(app: &MicApp, small: bool, window: &Window, cx: &mut Context<MicApp>) -> Div {
    let xdm = app.sound_of == Source::Xdm100;
    let (base, changed) = app.sound_name();
    let tight = !small && header::tight(window);
    let list = div().id("sounds").flex().flex_col().gap(px(5.));
    let mut list = if small { list } else { list.flex_shrink_1().max_h_full().min_h(px(130.)) };
    let names = app.sound_names();
    // Where nothing stands under the list, its rows take some of the room.
    let left = row_height(app, window) - 100.0 - 58.0 * names.len() as f32;
    let airy = if !small && header::low(window) { (4.0 + (left - 6.0) / 2.0 / names.len() as f32).clamp(4.0, 11.0) } else { 4.0 };
    let tall_airy = !small && !header::low(window) && left > 400.0;
    // Without a voice there is nothing to compare, except a take from before.
    let live = !app.muted() && app.state.mic.is_some();
    let able = live || app.state.compare.take.is_some();
    for name in names {
        let own = app.presets.contains_key(&name);
        let on = if xdm { base == name } else { app.presets.get(&name).is_some_and(|p| p.sound == *app.sound()) };
        list = list.child(sound_row(app, name, own, on, changed && xdm, window, cx).py(px(airy)).when(tall_airy, |s| s.py(px(8.))));
    }
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .gap_3()
        .child(
            div().flex().flex_none().items_center().gap(px(6.)).child(title("Sounds", 23.).flex_1()).when(app.naming.is_none(), |s| {
                s.when(xdm, |s| {
                    s.child(if !able {
                        blocked("compare-sounds", "Compare", "It needs your voice. Unmute the mic first.")
                    } else {
                        button("compare-sounds", (!tight).then_some("headphones"), "Compare", if live { Look::Lit(theme::amber()) } else { Look::Quiet }, cx, |app, window, cx| {
                            window.focus(&app.ground, cx);
                            app.open_compare(cx)
                        })
                        .tooltip(tip(if !live {
                            "Plays the words you said before through every sound."
                        } else {
                            "Talk once, and hear the same words through every sound."
                        }))
                    })
                })
                .child(
                    button("save-preset", Some("plus"), if tight { "New" } else { "Save new" }, Look::Quiet, cx, |app, window, cx| {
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
        .child(if small { list } else { list.scrolls("sounds") })
        // On a laptop the tiles over it say the same, and the list needs the height.
        .when(xdm && if small { f32::from(window.viewport_size().height) > 1380.0 } else { !header::low(window) }, |s| s.child(inside(app, &base, !small && left > 620.0, app.step == Step::Out, cx)))
        .when(xdm && !small && left > 520.0 && app.step != Step::Out, |s| s.child(does(app)))
}

/// What all the steps came to for the voice, where the column has room for it.
fn does(app: &MicApp) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_none()
        .gap(px(5.))
        .px(px(8.))
        .pt(px(8.))
        .border_t_1()
        .border_color(theme::line())
        .child(title("What the steps did, last 8 s", 18.))
        .children(editors::outcome(app).map(|(name, numbers, words)| {
            div()
                .child(div().flex().items_center().justify_between().gap_2().child(title(name, 16.)).child(div().text_size(px(14.)).whitespace_nowrap().child(numbers)))
                .child(note(words).text_size(px(13.)).line_height(px(16.)))
        }))
}

/// Every step of the sound in use and what it is set to. A lamp marks what is not as it was saved.
/// `alone` says that nothing stands under it.
fn inside(app: &MicApp, name: &str, roomy: bool, alone: bool, cx: &mut Context<MicApp>) -> Div {
    // The set-up turns steps off while it listens. The sound is still the one from before.
    let now = match &app.before_tune {
        Some(before) if setting_up(app) => before.clone(),
        // With two to choose from it shows the one that goes out, as the steps over it do.
        _ if two_sounds(app) => app.whole(),
        _ => app.in_use(),
    };
    let saved = app.saved(name);
    let rows = Step::ALL[..8].iter().map(|step| {
        let (step, set) = (*step, step.set_to(&now));
        let was = saved.as_ref().map(|w| step.set_to(w)).filter(|was| *was != set);
        let words = match &was {
            Some(was) => format!("Saved as: {}", small_first(was.as_deref().unwrap_or("off"))),
            None => format!("Open the {}", step.name()),
        };
        div()
            .id(SharedString::from(format!("inside-{}", step.id())))
            .debug_selector(move || format!("inside-{}", step.id()))
            .role(Role::Button)
            .aria_label(step.name())
            .flex()
            .items_center()
            .gap_2()
            .flex_1()
            .min_h(px(22.))
            .max_h(px(if roomy && !alone { 36. } else { 52. }))
            .px(px(8.))
            .rounded_sm()
            .cursor_pointer()
            .hover(|s| s.bg(theme::raised()))
            .tooltip(tip(words))
            .on_click(cx.listener(move |app, _, _, cx| {
                app.step = step;
                cx.notify();
            }))
            .child(
                div()
                    .w(px(7.))
                    .h(px(13.))
                    .rounded(px(2.))
                    .border_1()
                    .border_color(theme::text().opacity(if set.is_some() { 0.6 } else { 0.28 }))
                    .when(set.is_some(), |s| s.bg(step.colour())),
            )
            .child(title(step.name(), 16.).flex_1().when(set.is_none(), |s| s.text_color(theme::dim())))
            .when(was.is_some(), |s| s.child(div().size(px(7.)).rounded_full().bg(theme::amber())))
            .child(
                div()
                    .text_size(px(14.))
                    .whitespace_nowrap()
                    .text_color(if was.is_some() { theme::amber() } else if set.is_some() { theme::text() } else { theme::dim() })
                    .child(set.unwrap_or_else(|| "Off".into())),
            )
    });
    let heading = if two_sounds(app) {
        if app.kept.is_some() { "In the old sound" } else { "In the new sound, not kept yet" }.to_owned()
    } else if name.is_empty() {
        "In use now".to_owned()
    } else {
        format!("In {name}")
    };
    div()
        .flex()
        .flex_col()
        .flex_1()
        // The list of sounds comes first, and this takes what it leaves.
        .min_h(px(216.))
        .pt(px(6.))
        .border_t_1()
        .border_color(theme::line())
        .child(title(heading, 18.).flex_none().px(px(8.)).pb(px(4.)))
        .children(rows)
        // A high window has room for the shape of the tone too.
        .when(roomy && Step::Equaliser.set_to(&now).is_some(), |s| {
            s.child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h(px(110.))
                    .max_h(px(240.))
                    .mx(px(8.))
                    .mt_3()
                    .p_3()
                    .rounded_md()
                    .bg(theme::well())
                    .child(div().text_size(px(13.)).text_color(theme::dim()).child("What its equaliser adds"))
                    .child(studio_view::marked_curve(now.studio.eq.bands).flex_1().min_h_0()),
            )
        })
}

/// When to use a sound, for the menu of the strip.
pub fn purpose(app: &MicApp, name: &str) -> String {
    match name {
        "RØDE factory" if !app.presets.contains_key(name) => "As it left the factory".into(),
        "No typing noise" if !app.presets.contains_key(name) => "RØDE's sound, without keys and noise".into(),
        _ => {
            let own_studio = app.presets.get(name).is_some_and(|p| p.studio.is_some());
            app.saved(name).map(|w| about_sound(&w, own_studio)).unwrap_or_default()
        }
    }
}

/// A saved sound in a few words. `own_studio` is false for one from before there were steps on this computer, which
/// leaves those as they are.
fn about_sound(whole: &crate::app::Whole, own_studio: bool) -> String {
    let (sound, studio) = (&whole.sound, &whole.studio);
    let on = |effect| sound.enabled.contains(&effect);
    let studio = Some(studio).filter(|s| own_studio && s.on);
    let mut parts = vec![];
    match studio.filter(|s| s.clean.on).map(|s| s.clean.amount) {
        Some(much) if much >= 75.0 => parts.push("for a noisy room"),
        Some(_) => parts.push("cuts noise"),
        None => {}
    }
    if on(Effect::Gate) {
        parts.push("silent between words");
    }
    match (on(Effect::Compressor), studio.is_some_and(|s| s.steady.on)) {
        (_, true) => parts.push("even volume"),
        (true, _) => parts.push("evens you out"),
        _ => {}
    }
    match (on(Effect::BigBottom), on(Effect::Exciter)) {
        (true, true) => parts.push("warm and crisp"),
        (true, _) => parts.push("warm"),
        (_, true) => parts.push("crisp"),
        _ if studio.is_some_and(|s| s.deess.on) => parts.push("soft S"),
        _ => {}
    }
    if parts.is_empty() {
        return "The mic as it is, every step off".into();
    }
    let words = parts.join(", ");
    words[..1].to_uppercase() + &words[1..]
}

/// Which steps a sound has on, as lamps in the order of the chain.
pub fn steps_of(whole: &crate::app::Whole, ink: Hsla) -> Stateful<Div> {
    let studio = &whole.studio;
    let on = |step: Step| match step {
        Step::Clean => studio.on && studio.clean.on,
        Step::Deess => studio.on && studio.deess.on,
        Step::Equaliser => studio.on && studio.eq.on,
        Step::Steady => studio.on && studio.steady.on,
        _ => step.effect().is_some_and(|e| whole.sound.enabled.contains(&e)),
    };
    let lit: Vec<_> = Step::ALL[..8].iter().filter(|s| on(**s)).map(|s| s.name()).collect();
    let words = if lit.is_empty() { "Every step is off".to_owned() } else { format!("On: {}", lit.join(", ")) };
    div()
        .id("steps-of")
        .flex()
        .flex_none()
        .gap(px(3.))
        .tooltip(tip(words))
        .children(Step::ALL[..8].iter().map(|step| {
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

fn sound_row(
    app: &MicApp,
    name: String,
    own: bool,
    on: bool,
    changed: bool,
    window: &Window,
    cx: &mut Context<MicApp>,
) -> Stateful<Div> {
    let (id, group) = (format!("preset-{name}"), SharedString::from(format!("sound-{name}")));
    let (pick, delete, keep, drop, rename) = (name.clone(), name.clone(), name.clone(), name.clone(), name.clone());
    let sure = app.confirm == Some(crate::app::Confirm::ForgetSound(name.clone()));
    let typing = app.renaming_sound.as_ref().is_some_and(|(from, _)| *from == name);
    let whole = app.saved(&name);
    // After a set-up its page asks what to do with the new sound, and one place is enough.
    let changed = on && changed;
    let asks = changed && app.state.tune.is_none();
    let what = if on && two_sounds(app) {
        if app.kept.is_some() { "Old one on, new one not kept" } else { "New one on, not kept yet" }.into()
    } else if changed {
        "Changed, and not saved yet".into()
    } else {
        purpose(app, &name)
    };
    // The sound in use shows its steps as they are now.
    let whole = if on && app.sound_of == Source::Xdm100 { Some(if two_sounds(app) { app.whole() } else { app.in_use() }) } else { whole };
    let ink = if on { theme::ink() } else { theme::text() };
    let look = if on { Look::Ink } else { Look::Quiet };
    // Shown for the chosen sound and the one under the mouse.
    let small_button = |act: &str, glyph: &'static str, words: String| {
        let id = format!("{act}-{name}");
        let selector = id.clone();
        div()
            .id(SharedString::from(id))
            .debug_selector(move || selector)
            .role(Role::Button)
            .aria_label(words.clone())
            .p(px(5.))
            .rounded_md()
            .when(!on, |s| s.opacity(0.0).group_hover(group.clone(), |s| s.opacity(1.0)))
            .hover(move |s| s.bg(ink.opacity(0.18)))
            .tooltip(tip(words))
            .child(icon(glyph, 15., ink))
    };
    let tools = div().flex().flex_none().child(small_button("rename", "pencil", format!("Rename \"{name}\"")).on_click(cx.listener({
            let rename = rename.clone();
            move |app, _, window, cx| {
                cx.stop_propagation();
                app.renaming_sound = Some((rename.clone(), rename.clone()));
                app.type_over(InputField::SoundName, window, cx);
            }
        })))
        .child(small_button("forget", "trash-2", format!("Delete \"{name}\"")).on_click(cx.listener(move |app, _, _, cx| {
            cx.stop_propagation();
            app.confirm = Some(crate::app::Confirm::ForgetSound(delete.clone()));
            cx.notify();
        })));
    let head = div().flex().flex_none().items_center().gap_2().min_h(px(26.));
    let head = if typing {
        head
            .child(app.text_field("sound-name", InputField::SoundName, "Another name", px(190.), window, cx))
            .child(button("rename-yes", Some("check"), "", look, cx, |app, _, cx| {
                cx.stop_propagation();
                app.accept(InputField::SoundName, cx)
            }).tooltip(tip("Use this name")))
    } else if sure {
        head
            .child(title("Delete it?", 18.).flex_1().min_w_0().truncate())
            .child(button("forget-yes", None, "Delete", Look::Lit(theme::red()), cx, {
                let name = name.clone();
                move |app, _, cx| {
                    cx.stop_propagation();
                    app.confirm = None;
                    app.presets.remove(&name);
                    app.store_presets(cx);
                }
            }))
            .child(button("forget-no", None, "Keep", look, cx, |app, _, cx| {
                cx.stop_propagation();
                app.confirm = None;
                cx.notify();
            }))
    } else {
        head.child(title(name.clone(), 19.).flex_1().min_w_0().truncate())
            .when(own, |s| s.child(tools))
            .children(whole.map(|w| steps_of(&w, ink)))
    };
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
        .gap(px(1.))
        .px_3()
        .py(px(4.))
        .rounded_md()
        .cursor_pointer()
        .text_color(ink)
        .bg(if on { theme::cream() } else { theme::raised().opacity(0.55) })
        .when(!on, |s| s.hover(|s| s.bg(theme::raised())))
        .focus_visible(|s| s.border_2().border_color(theme::amber()))
        .on_click(cx.listener(move |app, _, _, cx| {
            if app.renaming_sound.is_some() {
                return;
            }
            if app.sound_of == Source::Xdm100 {
                app.use_sound(&pick, cx);
            } else if let Some(sound) = sound_called(app, &pick) {
                app.edit_sound(cx, |s| *s = sound);
            }
        }))
        .child(head)
        .child(div().flex().flex_none().child(div().flex_1().min_w_0().text_size(px(14.)).line_height(px(18.)).opacity(0.88)
            .when(on, |s| s.debug_selector(|| "chosen-description".into())).child(what)))
        .when(asks && !sure && !typing, |s| {
            s.child(
                div()
                    .flex()
                    .flex_none()
                    .gap_2()
                    .pt(px(4.))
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
    let built_in = || settings::builtin_presets().into_iter().find(|(n, _)| *n == name).map(|(_, p)| p.sound);
    app.presets.get(name).map(|p| p.sound.clone()).or_else(built_in)
}
