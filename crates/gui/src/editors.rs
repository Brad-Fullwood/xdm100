//! The open step on the Sound page: a live picture that can be dragged, its dials, and settings to
//! start from.
use crate::{
    app::{MicApp, Page},
    chart::{Frame, Marks, Row, key, pitches},
    controls::{
        Control, Look, about, button, dial, format, lamp, needle, note, on_plate, plate, swing, tip, title, toggle,
    },
    header,
    history::{self, Change, FLOOR, View, level_height},
    hero::Shared,
    lab_view, light, mic_view,
    sound_view::Step,
    studio_view::{self, Module},
    theme,
};
use gpui::{
    Bounds, Context, Div, DragMoveEvent, Empty, Hsla, MouseButton, Pixels, Point, Role,
    SharedString, Stateful, Window, canvas, div, fill, point, prelude::*, px, relative, size,
};
use xdm100_core::{
    mixer::Source,
    settings::Param::{self, *},
    settings::HighPass,
    studio::EQ_FREQ,
};

/// Settings to start from: a name, when to pick it, and the dials.
type Start = (&'static str, &'static str, &'static [(Param, f64)]);

struct Face {
    about: &'static str,
    dials: &'static [Param],
    starts: &'static [Start],
}

fn face_of(step: Step) -> Face {
    match step {
        Step::Gate => Face {
            about: "Turns the mic down while you are not talking, so keyboards and fans stay out.",
            dials: &[GateThreshold, GateRange, GateAttack, GateHold, GateRelease, GateHysteresis],
            starts: &[
                ("Gentle", "Only softens the room between words. Hard to notice.", &[
                    (GateThreshold, -46.0), (GateRange, 9.0), (GateAttack, 5.0), (GateHold, 200.0), (GateRelease, 350.0), (GateHysteresis, 30.0),
                ]),
                ("Keyboard", "For a loud keyboard beside the mic.", &[
                    (GateThreshold, -36.0), (GateRange, 22.0), (GateAttack, 2.0), (GateHold, 150.0), (GateRelease, 200.0), (GateHysteresis, 35.0),
                ]),
                ("Silence", "Nothing at all between words.", &[
                    (GateThreshold, -38.0), (GateRange, 60.0), (GateAttack, 2.0), (GateHold, 250.0), (GateRelease, 300.0), (GateHysteresis, 40.0),
                ]),
            ],
        },
        Step::Compressor => Face {
            about: "Evens out your voice: quiet words come up, loud ones come down.",
            dials: &[CompressorThreshold, CompressorRatio, CompressorAttack, CompressorRelease, CompressorGain],
            starts: &[
                ("Gentle", "Only catches the loudest words.", &[
                    (CompressorThreshold, -18.0), (CompressorRatio, 2.0), (CompressorAttack, 5.0), (CompressorRelease, 120.0), (CompressorGain, 1.0),
                ]),
                ("Calls", "Every word easy to follow, still natural.", &[
                    (CompressorThreshold, -22.0), (CompressorRatio, 3.0), (CompressorAttack, 5.0), (CompressorRelease, 120.0), (CompressorGain, 2.0),
                ]),
                ("Radio", "Close and dense, like a presenter.", &[
                    (CompressorThreshold, -30.0), (CompressorRatio, 4.0), (CompressorAttack, 2.0), (CompressorRelease, 80.0), (CompressorGain, 5.0),
                ]),
            ],
        },
        Step::Exciter => Face {
            about: "Adds new high tones made from your own voice, so words are crisp and easy to follow.",
            dials: &[ExciterMix, ExciterTune],
            starts: &[
                ("A touch", "You notice it only when it is gone.", &[(ExciterMix, 25.0), (ExciterTune, 3500.0)]),
                ("Crisp", "Clear edges on every word.", &[(ExciterMix, 50.0), (ExciterTune, 3000.0)]),
                ("Airy", "Only the very top, like a studio mic.", &[(ExciterMix, 60.0), (ExciterTune, 5000.0)]),
            ],
        },
        Step::BigBottom => Face {
            about: "Adds weight under your voice, like a radio presenter close to the mic.",
            dials: &[BigBottomDrive, BigBottomTune],
            starts: &[
                ("A touch", "A little fuller, safe on every call.", &[(BigBottomDrive, 25.0), (BigBottomTune, 90.0)]),
                ("Warm", "For a thin or bright voice.", &[(BigBottomDrive, 45.0), (BigBottomTune, 140.0)]),
                ("Radio", "Deep and heavy. Small speakers do not play it.", &[(BigBottomDrive, 80.0), (BigBottomTune, 80.0)]),
            ],
        },
        _ => Face { about: "", dials: &[], starts: &[] },
    }
}

pub fn render(app: &MicApp, window: &Window, cx: &mut Context<MicApp>) -> Div {
    let xdm = app.sound_of == Source::Xdm100;
    let step = if xdm || app.step.effect().is_some() { app.step } else { Step::Compressor };
    let small = header::narrow(window);
    match step {
        Step::Gate | Step::Compressor | Step::Exciter | Step::BigBottom => inside(app, step, window, cx),
        Step::Clean => one_dial(app, step, Module::Clean, window, cx),
        Step::Deess => one_dial(app, step, Module::Deess, window, cx),
        Step::Steady => one_dial(app, step, Module::Steady, window, cx),
        Step::Equaliser => {
            let starts = choose(studio_view::curves(app), match () {
                () if small => Starts::Row,
                // On a laptop the picture needs the height more than their words do.
                () if wide(window) && crate::page::tall(window) => Starts::Cards,
                () => Starts::Line,
            }, cx);
            let (above, below) = if small { (Some(starts), None) } else { (None, Some(starts)) };
            sheet(app, step, "Shapes the tone. Drag a point up for more of it, down for less.", None, above, small, cx)
                .child(studio_view::equaliser(app, below, window, small, cx).flex_1().min_h_0())
        }
        Step::Effects => mic_view::pedals(app, small, window, cx),
        Step::Out => out(app, small, window, cx),
    }
}

/// A needle meter and what it shows. Without words in a tight window, where the tile over it says the same.
struct Meter {
    face: Div,
    words: SharedString,
}

/// Whether the settings to start from fit beside six dials.
pub fn wide(window: &Window) -> bool {
    f32::from(window.viewport_size().width) > 1700.0
}

impl Meter {
    fn fit(self, window: &Window) -> Self {
        if header::tight(window) { Self { words: "".into(), ..self } } else { self }
    }
}

/// Whether a narrow window has the height for the picture over the dials, as everywhere else. In a low one the dials
/// must be in sight.
pub fn picture_first(window: &Window) -> bool {
    f32::from(window.viewport_size().height) >= 900.0
}

/// How low a picture may get before the page scrolls.
pub fn lowest(window: &Window) -> f32 {
    if header::low(window) { 150.0 } else { 190.0 }
}

/// All dials of the page are this large, and smaller in a small window.
pub fn dial_size(small: bool, window: &Window) -> f32 {
    if small { 58.0 } else if header::huge(window) { 96.0 } else if header::low(window) { 66.0 } else { 72.0 }
}

/// The painted plate every editor sits on, with its name, what it does and its switch. In a small window the settings
/// to start from are beside the name.
fn sheet(app: &MicApp, step: Step, words: &'static str, meter: Option<Meter>, starts: Option<Div>, small: bool, cx: &mut Context<MicApp>) -> Div {
    let on = step.is_on(app);
    let works = on && (app.state.mic.is_some() || app.sound_of != Source::Xdm100);
    // The colour marks the step. At full strength a plate this large outshines the picture on it.
    let colour = theme::mix(step.colour(), theme::cream(), 0.22);
    let colour = if works { colour } else { theme::faded(colour) };
    let id: SharedString = format!("{}-here", step.id()).into();
    let switch = toggle(id, if on { "On" } else { "Off" }, on, on_plate(), cx, move |app, cx| step.flip(app, cx));
    if small {
        return plate(colour).px(px(18.)).py(px(8.)).gap(px(6.)).child(
            div()
                .id("what")
                .flex()
                .flex_none()
                .items_center()
                .gap_3()
                .tooltip(tip(words))
                .child(title(step.name(), 21.))
                .when(matches!(step, Step::Gate | Step::Compressor) && on, |s| s.child(about(step.now(app).0).whitespace_nowrap()))
                .child(div().flex_1())
                .children(starts)
                .child(switch),
        );
    }
    plate(colour).px(px(22.)).pt(px(14.)).pb(px(14.)).gap_3().child(
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_4()
            .min_h(px(50.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(title(step.name(), 28.))
                    .child(about(words)),
            )
            .children(meter.map(|m| {
                div()
                    .id("meter")
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .when(!m.words.is_empty(), |s| {
                        // The switch beside it says that it is off.
                        let does = on.then(|| title(step.now(app).0, 20.));
                        let words = if on && (app.muted() || app.state.mic.is_none()) { "Nothing to do now".into() } else { m.words };
                        s.child(div().text_right().children(does).child(about(words)))
                    })
                    .child(m.face)
            }))
            .children(starts)
            .child(switch),
    )
}

/// What a step that is off would do.
fn idle(app: &MicApp, step: Step) -> String {
    let sound = app.sound();
    match step {
        Step::Gate => format!("Would close under {:.0} dB", sound.get(GateThreshold)),
        _ => format!("Would turn down above {:.0} dB", sound.get(CompressorThreshold)),
    }
}

fn inside(app: &MicApp, step: Step, window: &Window, cx: &mut Context<MicApp>) -> Div {
    let face = face_of(step);
    let on = step.is_on(app);
    let in_mic = app.sound_of == Source::Xdm100;
    let effect = step.effect().expect("a step inside the mic");
    let old = in_mic && app.firmware().is_some_and(|f| !f.can_set(effect));
    let small = header::narrow(window);
    let width = f32::from(window.viewport_size().width);
    let wide = wide(window);
    let levels = matches!(step, Step::Gate | Step::Compressor);
    let stacked = levels && stacked(app, window);
    let taken = match step {
        Step::Gate => app.needles.gate,
        _ => app.needles.compressor,
    };
    let meter = (levels && in_mic).then(|| Meter { face: needle(on.then_some(taken)), words: if on { step.held().unwrap_or_default().into() } else { idle(app, step).into() } }.fit(window));
    let rows = stacked && !wide && rule_height(app, window) > 700.0;
    let picture = if rows {
        // On half of a large monitor the voice goes over the whole width, and what the step did stands under it.
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(levels_plot(app, step, small, window, cx).flex_1().min_h_0())
            .child(
                div()
                    .flex()
                    .flex_none()
                    .gap_3()
                    .h(px(360.))
                    .child(rule_plot(app, step).flex_1().min_w_0())
                    .child(sums(app, step).min_w_0()),
            )
    } else if levels {
        div()
            .flex()
            .gap_3()
            .child(levels_plot(app, step, small, window, cx).flex_1().min_w_0())
            .when(width > 1300.0, |s| {
                // It stays about square, so that no change is a line of 45 degrees. A high window has what the step came
                // to under it.
                let wide = square(app, window);
                s.child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_none()
                        .gap_3()
                        .w(px(wide))
                        .child(rule_plot(app, step).flex_1().min_h_0().max_h(px(wide * 1.15)))
                        .when(stacked, |s| s.child(sums(app, step))),
                )
            })
    } else {
        tone_plot(app, step, small, cx)
    };
    let picture = picture.map(|s| if small { s.flex_none().h(px(narrow_picture(window))) } else { s.flex_1().min_h(px(lowest(window))) }.when(!on, |s| s.opacity(0.9)));
    let sound = app.sound();
    let few = face.dials.len() < 3;
    let diameter = dial_size(small, window);
    let mut dials = div().flex().flex_none().items_center().gap_x(px(if small { 2. } else if wide { 8. } else { 3. }))
        // On a line of their own they stand under the whole picture.
        .when(!wide && !few, |s| s.w_full().justify_between());
    for &param in face.dials {
        dials = dials.child(dial(Control::Param(param), Some(sound.get(param)), diameter, on_plate().lit(on), cx));
    }
    let starts = choose(start_choices(app, step, face.starts), match () {
        () if small => Starts::Row,
        () if wide => Starts::Cards,
        () if few => Starts::Stack,
        () => Starts::Line,
    }, cx);
    let row = div().flex().flex_none().items_center();
    if small {
        return sheet(app, step, face.about, meter, Some(starts), small, cx)
            .map(|s| if picture_first(window) { s.child(picture).child(row.child(dials)) } else { s.child(row.child(dials)).child(picture) });
    }
    sheet(app, step, face.about, meter, None, small, cx)
        .child(picture)
        .map(|s| {
            // Two dials leave room beside them on a laptop too.
            if wide || few { s.child(row.gap_6().child(dials).child(starts.flex_1().min_w_0())) } else { s.child(dials).child(starts.flex_none()) }
        })
        .when(old, |s| {
            s.child(about("These dials reach other apps after the firmware update. Until then they work in the mixer and in recordings."))
        })
}

/// The width at which the picture of the rule is as wide as it is high, from what the page leaves for it.
fn square(app: &MicApp, window: &Window) -> f32 {
    let width = f32::from(window.viewport_size().width);
    let high = rule_height(app, window) - if stacked(app, window) { SUMS } else { 0.0 };
    // The voice itself keeps the larger part.
    high.min((width - 860.0) * 0.42).clamp(230.0, 420.0)
}

/// The least height of what a step came to: three numbers and how often each loudness was there.
const SUMS: f32 = 264.0;

/// Whether those stand under the picture of the rule.
fn stacked(app: &MicApp, window: &Window) -> bool {
    f32::from(window.viewport_size().width) > 1300.0 && rule_height(app, window) > SUMS + 230.0
}

/// What the page leaves for the pictures of an editor.
fn rule_height(app: &MicApp, window: &Window) -> f32 {
    let height = crate::sound_view::row_height(app, window);
    height - if header::huge(window) { 264.0 } else { 240.0 } - if wide(window) { 0.0 } else { 62.0 }
}

/// What a gate or a compressor came to over the last seconds.
fn sums(app: &MicApp, step: Step) -> Div {
    let past = app.history.borrow();
    let heard = app.state.mic.is_some() && !app.muted() && step.is_on(app);
    let db = |level: Option<f32>| level.filter(|_| heard).map_or("...".to_owned(), |db| format!("{db:.0} dB"));
    fn pair(r: &history::Reading, step: Step) -> [f32; 2] {
        if step == Step::Gate { r.gate } else { r.compressor }.unwrap_or([r.input; 2])
    }
    let (what, before, after) = match step {
        Step::Gate => (
            "Your room, last 8 s",
            past.under(0.1, |r| pair(r, step)[0]),
            past.under(0.1, |r| pair(r, step)[1]).map(|db| db.max(FLOOR)),
        ),
        _ => ("Your words, last 8 s", past.words(|r| pair(r, step)[0]), past.words(|r| pair(r, step)[1])),
    };
    let most = Some(past.deepest(|r| if step == Step::Gate { history::taken(pair(r, step)) } else { r.squeezed }));
    let shares = [0, 1].map(|i| if heard { past.shares(|r| pair(r, step)[i]) } else { vec![] });
    let colour = step.colour();
    let plot = canvas(|_, _, _| (), move |area, (), window, _| {
        for (levels, colour, width) in [(&shares[0], theme::text().opacity(0.6), 1.5), (&shares[1], colour, 2.5)] {
            let count = levels.len();
            let line: Vec<_> = levels
                .iter()
                .enumerate()
                .map(|(i, part)| {
                    let across = level_height(FLOOR * (1.0 - (i as f32 + 0.5) / count as f32));
                    point(area.left() + area.size.width * across, area.bottom() - area.size.height * *part * 0.94)
                })
                .collect();
            history::stroke(&line, width, colour, window);
        }
    });
    let picture = Frame {
        keys: vec![(theme::text().opacity(0.6), "Before".into()), (colour, "After".into())],
        corner: None,
        rows: vec![Row { plot: Some(plot.absolute().inset_0().into_any_element()), left: vec![(0.96, "Often".into()), (0.03, "Never".into())], ..Row::default() }],
        below: vec![(level_height(-48.0), "-48".into()), (level_height(-24.0), "-24".into()), (1.0, "0 dB".into())],
    };
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(SUMS - 12.0))
        .gap_3()
        .child(
            div()
                .flex_none()
                .px_3()
                .py_2()
                .rounded_md()
                .bg(theme::well())
                .text_color(theme::text())
                .child(title(what, 18.))
                .child(div().flex().gap_2().children([("Before", before), ("After", after), ("Most cut", most)].map(|(name, value)| {
                    div().flex_1().min_w_0().child(title(db(value), 24.)).child(note(name))
                }))),
        )
        .child(
            div()
                .id("shares")
                .flex()
                .flex_1()
                .min_h_0()
                .tooltip(tip("How often you had each loudness. A narrow hill is an even voice, and a hill further right is a louder one."))
                .flex_col()
                .rounded_md()
                .bg(theme::well())
                .text_color(theme::text())
                .child(title("How often you were this loud", 18.).flex_none().px_3().pt_2())
                .child(picture.build().flex_1().min_w_0()),
        )
}

/// What all the steps together did to the voice: a name, before and after, and what that means.
pub fn outcome(app: &MicApp) -> [(&'static str, String, String); 3] {
    let past = app.history.borrow();
    let heard = app.state.mic.is_some() && !app.muted();
    let two = |of: &dyn Fn(usize) -> Option<f32>| match (of(0), of(1)) {
        (Some(a), Some(b)) if heard => Some([a.max(FLOOR), b.max(FLOOR)]),
        _ => None,
    };
    let say = |pair: Option<[f32; 2]>, more: &str, less: &str| match pair {
        None => ("...".to_owned(), "Say something.".to_owned()),
        Some([a, b]) => {
            // The difference of the numbers as they are written.
            let by = b.round() - a.round();
            let words = if by == 0.0 { "No different.".into() } else { format!("{:.0} dB {}.", by.abs(), if by > 0.0 { more } else { less }) };
            (format!("{a:.0} \u{2192} {b:.0} dB"), words)
        }
    };
    let words = say(two(&|i| past.words(|r| r.ends()[i])), "louder", "quieter");
    let room = say(two(&|i| past.under(0.1, |r| r.ends()[i])), "more room noise", "less room noise");
    // Closer together is what a listener wants, so the other way names the step that does it. A few seconds move it by
    // a dB or two on their own, and advice that comes and goes helps nobody.
    let apart = if Step::Steady.is_on(app) { "wider. Turn Steady up" } else { "wider. Turn Steady on" };
    let spread = two(&|i| past.spread(|r| r.ends()[i]));
    let mut even = say(spread, apart, "closer, which is good");
    if spread.is_some_and(|[a, b]| (b.round() - a.round()).abs() < 3.0) {
        even.1 = "About the same.".into();
    }
    [("Your words", words.0, words.1), ("Between words", room.0, room.1), ("Gap, loud to soft words", even.0, even.1)]
}

/// Large numbers beside each other, each with its name.
fn numbers(all: impl IntoIterator<Item = (&'static str, String)>) -> Div {
    div().flex().flex_none().gap_6().children(all.into_iter().map(|(name, value)| {
        div()
            .pl_4()
            .border_l_1()
            .border_color(theme::ink().opacity(0.3))
            .child(title(value, 28.))
            .child(about(name).whitespace_nowrap())
    }))
}

/// The height of a picture in a small window, so that a whole step fits in one.
pub(crate) fn narrow_picture(window: &Window) -> f32 {
    // In a very low window the dials under it must still be in sight.
    if f32::from(window.viewport_size().height) < 700.0 { 98.0 } else { 128.0 }
}

type Pick = Box<dyn Fn(&mut MicApp, &mut Context<MicApp>)>;

/// One set of dials to start from.
pub struct Choice {
    pub id: String,
    pub name: &'static str,
    pub words: &'static str,
    pub chosen: bool,
    pub pick: Pick,
}

/// How the settings to start from stand.
#[derive(Clone, Copy, PartialEq)]
pub enum Starts {
    /// Only their names.
    Row,
    /// All in one line, with when to pick the one in use.
    Line,
    /// The same on a dark panel.
    Dark,
    /// The choices alone on a dark panel.
    Bare,
    /// The same in two.
    Stack,
    /// Each with when to pick it in sight, over the width that is left.
    Cards,
}

/// A choice with its words in sight, on paint or on the dark rack.
pub fn choice_card(choice: Choice, dark: bool, cx: &mut Context<MicApp>) -> Stateful<Div> {
    let Choice { id, name, words, chosen, pick } = choice;
    let selector = id.clone();
    let (ground, ink, edge) = match (dark, chosen) {
        (true, true) => (theme::phones(), theme::ink(), theme::line()),
        (true, false) => (theme::raised(), theme::text(), theme::line()),
        (false, true) => (theme::ink(), theme::cream(), theme::ink()),
        (false, false) => (gpui::transparent_black(), theme::ink(), theme::ink().opacity(0.45)),
    };
    div()
        .id(SharedString::from(id))
        .debug_selector(move || selector)
        .role(Role::Button)
        .aria_label(name)
        .tab_index(0)
        .flex_1()
        .min_w_0()
        .px_3()
        .py_2()
        .rounded_md()
        .cursor_pointer()
        .bg(ground)
        .text_color(ink)
        .border_1()
        .border_color(edge)
        .hover(move |s| s.border_color(ink))
        .focus_visible(|s| s.border_2().border_color(theme::amber()))
        .on_click(cx.listener(move |app, _, _, cx| pick(app, cx)))
        .child(title(name, 19.))
        .child(div().text_size(px(14.)).line_height(px(18.)).child(words))
}

/// Every step shows them the same way: the names in a row, and when to pick the one in use.
pub fn choose(choices: Vec<Choice>, shape: Starts, cx: &mut Context<MicApp>) -> Div {
    let said = choices.iter().find(|c| c.chosen).map(|c| c.words);
    if shape == Starts::Cards {
        let own = said.is_none().then(|| about("Now: set by hand"));
        return div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(div().flex().items_center().gap_3().child(title("Start from", 18.)).children(own))
            .child(div().flex().gap_2().children(choices.into_iter().map(|c| choice_card(c, false, cx).max_w(px(520.)))));
    }
    let dark = matches!(shape, Starts::Dark | Starts::Bare);
    let row = div().flex().flex_none().gap_2().children(choices.into_iter().map(|Choice { id, name, words, chosen, pick }| {
        let look = match (dark, chosen) {
            (true, true) => Look::Lit(theme::phones()),
            (true, false) => Look::Quiet,
            (false, true) => Look::InkChosen,
            (false, false) => Look::Ink,
        };
        button(id, None, name, look, cx, move |app, _, cx| pick(app, cx))
            .tooltip(tip(words))
    }));
    let head = title("Start from", 18.).flex_none();
    let said = if dark { note(said.unwrap_or("Several effects at once.")) } else { about(said.unwrap_or("Now: set by hand")) };
    let said = said.flex_1().min_w_0().truncate();
    match shape {
        Starts::Row | Starts::Bare => row,
        Starts::Line | Starts::Dark => div().flex().items_center().gap_3().child(head).child(row).child(said),
        _ => div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(div().flex().items_center().gap_3().child(head).child(said))
            .child(row),
    }
}

/// What a step came to over the last seconds, as numbers that stand still enough to read.
fn facts(app: &MicApp, module: Module) -> Div {
    let past = app.history.borrow();
    let db = |level: Option<f32>| level.map_or("...".to_owned(), |db| format!("{db:.0} dB"));
    let heard = |level: Option<f32>| if app.muted() || app.state.mic.is_none() { None } else { level };
    let two = match module {
        Module::Clean => [
            ("Room noise, plain mic", db(heard(past.under(0.1, |r| r.studio[0])))),
            ("Room noise, after this step", db(heard(past.under(0.1, |r| r.studio[0] - r.clean)))),
        ],
        Module::Deess => [
            ("S sounds softened, last 8 seconds", past.catches(|r| r.deess).to_string()),
            ("The sharpest, softened by", db(heard(Some(past.deepest(|r| r.deess))))),
        ],
        Module::Steady => [
            ("Your words, before this step", db(heard(past.words(|r| r.studio[1] - r.steady)))),
            ("After this step", db(heard(past.words(|r| r.studio[1])))),
        ],
    };
    numbers(two)
}

fn start_id(name: &str) -> String {
    format!("start-{}", name.to_lowercase().replace(' ', "-"))
}

fn start_choices(app: &MicApp, step: Step, starts: &'static [Start]) -> Vec<Choice> {
    let sound = app.sound();
    let effect = step.effect();
    starts
        .iter()
        .map(|(name, words, dials)| Choice {
            id: start_id(name),
            name,
            words,
            chosen: dials.iter().all(|(param, value)| (sound.get(*param) - value).abs() < 0.01),
            pick: Box::new(move |app, cx| {
                app.edit_sound(cx, |s| {
                    for (param, value) in *dials {
                        s.set(*param, *value);
                    }
                    s.enabled.extend(effect);
                })
            }),
        })
        .collect()
}

fn one_dial(app: &MicApp, step: Step, module: Module, window: &Window, cx: &mut Context<MicApp>) -> Div {
    let small = header::narrow(window);
    let on = step.is_on(app);
    let amount = module.read(&app.studio).amount;
    let (words, meter, parts): (_, _, [(&str, &str, f64); 3]) = match module {
        Module::Clean => (
            "Takes out fans, keyboards and traffic, also while you talk.",
            Meter { face: needle(on.then_some(app.needles.clean)), words: step.held().unwrap_or_default().into() },
            [("A little", "For a quiet room.", 35.0), ("Normal", "For an office or a fan.", 60.0), ("All of it", "For a very noisy place. Your voice can get thinner.", 100.0)],
        ),
        Module::Deess => (
            "Softens sharp S and T sounds. A white dot marks each one it catches.",
            Meter { face: needle(on.then_some(app.needles.deess)), words: step.held().unwrap_or_default().into() },
            [("A little", "Only the sharpest.", 35.0), ("Normal", "For most voices.", 60.0), ("Strong", "For a very sharp S.", 90.0)],
        ),
        Module::Steady => (
            "Keeps you at one loudness when you lean back or turn away.",
            Meter { face: swing(on.then_some(app.needles.steady)), words: "Up or down, now".into() },
            [("A little", "Keeps most of your own ups and downs.", 40.0), ("Normal", "Even, still lively.", 70.0), ("Strong", "The same loudness all the time.", 100.0)],
        ),
    };
    let choices = parts
        .into_iter()
        .map(|(name, words, to)| Choice {
            id: start_id(name),
            name,
            words,
            chosen: (amount - to).abs() < 0.5,
            pick: Box::new(move |app, cx| {
                app.edit_studio(cx, |s| {
                    studio_view::switch(s, |s| module.of(s).on = true);
                    module.of(s).amount = to;
                })
            }),
        })
        .collect();
    let gate_too = module == Module::Clean && on && Step::Gate.is_on(app);
    let turn = dial(Control::Studio(module), Some(amount), dial_size(small, window), on_plate().lit(on), cx);
    let picture = levels_plot(app, step, small, window, cx);
    let row = div().flex().flex_none().items_center();
    let sheet = if small {
        // The meter has no room in the heading here, and the row has.
        let row = row.gap_3().child(turn).child(div().flex_1()).child(about(meter.words)).child(meter.face);
        sheet(app, step, words, None, Some(choose(choices, Starts::Row, cx)), small, cx).map(|s| {
            let picture = picture.flex_none().h(px(narrow_picture(window)));
            if picture_first(window) { s.child(picture).child(row) } else { s.child(row).child(picture) }
        })
    } else {
        sheet(app, step, words, Some(meter.fit(window)), None, small, cx)
            .child(picture.flex_1().min_h(px(lowest(window))))
            .child(
                row.gap_6()
                    .child(turn)
                    .child(choose(choices, if wide(window) { Starts::Cards } else { Starts::Stack }, cx).flex_1().min_w_0())
                    .when(on && f32::from(window.viewport_size().width) > 1500.0, |s| s.child(facts(app, module))),
            )
    };
    sheet.when(gate_too, |s| {
        s.child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(about("The noise gate is on too. You need only one of the two."))
                .child(button("gate-off", None, "Turn off the gate", Look::Ink, cx, |app, _, cx| Step::Gate.flip(app, cx))),
        )
    })
}

fn mark(text: impl Into<SharedString>) -> Div {
    div().absolute().text_size(px(12.)).line_height(px(14.)).text_color(theme::dim()).child(text.into())
}

/// A threshold being dragged over the levels.
struct Line(Param);

pub fn level_marks(small: bool) -> Marks {
    let levels: &[f32] = if small { &[0.0, -24.0, -48.0] } else { &[0.0, -12.0, -24.0, -36.0, -48.0, -60.0] };
    levels.iter().map(|db| (level_height(*db), if *db == 0.0 { "0 dB".into() } else { format!("{db:.0}").into() })).collect()
}

/// S sounds alone are this much quieter than a voice, so their picture is raised by it.
const QUIETER: f32 = 24.0;

/// The last seconds, scrolling by, and under them what this step does to the level.
pub fn levels_plot(app: &MicApp, step: Step, small: bool, window: &Window, cx: &mut Context<MicApp>) -> Div {
    let on = step.is_on(app) || step == Step::Out;
    let wide = wide(window);
    // What apps hear is green everywhere, and the tile of this step is too close to the plain voice.
    let colour = if step == Step::Out { theme::live() } else { step.colour() };
    fn less([a, b]: [f32; 2]) -> f32 {
        if a < FLOOR { 0.0 } else { (b - a).min(0.0) }
    }
    let view = |levels| View { levels, colour, on };
    // Small changes get the whole height, until a large one needs it.
    let cut = |of: fn(&history::Reading) -> f32, bottom: f32| {
        let bottom = if app.history.borrow().deepest(of) < -bottom / 2.0 - 0.5 { bottom / 2.0 } else { bottom };
        Change { of: Box::new(of), top: 0.0, bottom, colour, marks: false }
    };
    // The computer measures the voice before its first step and after its last, so what a step in
    // between leaves is worked out from what it says it does.
    let (view, change) = match step {
        Step::Gate => (view(|r| r.gate.unwrap_or([r.input; 2])), cut(|r| r.gate.map_or(0.0, less), -36.0)),
        Step::Compressor => (view(|r| r.compressor.unwrap_or([r.input; 2])), cut(|r| -r.squeezed, -24.0)),
        Step::Clean => (view(|r| [r.studio[0], r.studio[0] - r.clean]), cut(|r| -r.clean, -24.0)),
        Step::Deess => (view(|r| [r.sharp + QUIETER, r.sharp + QUIETER - r.deess]), Change { marks: true, ..cut(|r| -r.deess, -24.0) }),
        Step::Out => {
            let of: fn(&history::Reading) -> f32 = |r| {
                let [plain, heard] = r.ends();
                if plain < FLOOR { 0.0 } else { (heard.max(FLOOR) - plain).clamp(-24.0, 24.0) }
            };
            (view(history::Reading::ends), Change { of: Box::new(of), top: 24.0, bottom: -24.0, colour, marks: false })
        }
        _ => (view(|r| [r.studio[1] - r.steady, r.studio[1]]), Change { of: Box::new(|r| r.steady), top: 12.0, bottom: -12.0, colour, marks: false }),
    };
    // What a gate that is off would take, at the threshold it has now.
    let would = (step == Step::Gate && !on).then(|| app.sound().get(GateThreshold) as f32);
    let change = match would {
        Some(under) => {
            let range = app.sound().get(GateRange) as f32;
            let of = move |r: &history::Reading| if r.input > FLOOR && r.input < under { -range } else { 0.0 };
            Change { of: Box::new(of), top: 0.0, bottom: if range < 17.5 { -18.0 } else { -36.0 }, colour: colour.opacity(0.6), marks: false }
        }
        None => change,
    };
    let threshold = match step {
        Step::Gate => Some((GateThreshold, "Closes below")),
        Step::Compressor => Some((CompressorThreshold, "Turns down above")),
        _ => None,
    };
    let heard = match step {
        Step::Deess => "Your S sounds",
        Step::Out => "Plain mic",
        _ => "Your voice",
    };
    let lane: SharedString = match step {
        Step::Steady | Step::Out => "Turned up or down",
        Step::Clean => "Noise taken out",
        Step::Deess => "Softened",
        _ => "Turned down",
    }
    .into();
    let place = |db: f32| 1.0 - (change.top - db) / (change.top - change.bottom);
    // On a laptop the voice itself keeps the larger part of the picture.
    let low = header::low(window);
    let ends = match change.top > 0.0 {
        true => vec![change.top, 0.0, change.bottom],
        false if low => vec![0.0, change.bottom],
        false => vec![0.0, change.bottom / 2.0, change.bottom],
    };
    let lane_marks = ends
        .into_iter()
        .map(|db| (place(db), if db == 0.0 { "0 dB".into() } else { format!("{}{db:.0}", if db > 0.0 { "+" } else { "" }).into() }))
        .collect();
    let there = app.state.mic.is_some();
    // Without a mic the last voice does not stay on the screen as if it were heard.
    let past: Shared<history::History> = if there { app.history.clone() } else { Shared::default() };
    let (levels, changes) = (past.clone(), past);
    let plot = div()
        .id("levels")
        .debug_selector(|| "levels".into())
        .size_full()
        .role(Role::Image)
        .aria_label("How loud you were over the last 8 seconds, before and after this step")
        .on_drag_move(cx.listener(|app, event: &DragMoveEvent<Line>, _, cx| {
            let param = event.drag(cx).0;
            let up = (event.bounds.bottom() - event.event.position.y) / event.bounds.size.height;
            let spec = param.spec();
            let to = f64::from(FLOOR * (1.0 - up)).clamp(spec.min, spec.max);
            app.turn_to(Control::Param(param), spec.position(to) as f32, cx);
        }))
        .child(
            canvas(|_, _, _| (), move |area, (), window, _| {
                history::paint(area, &levels.borrow(), &view, window);
                if let Some(under) = would {
                    history::paint_under(area, &levels.borrow(), under, colour, window);
                }
            })
                .absolute()
                .inset_0(),
        )
        .children(threshold.map(|(param, _)| {
            let value = app.sound().get(param);
            let light = if on { theme::glow() } else { theme::faded(theme::glow()) };
            div()
                .id("threshold")
                .debug_selector(|| "threshold".into())
                .absolute()
                .left_0()
                .right_0()
                .top(relative(1.0 - level_height(value as f32)))
                .mt(px(-9.))
                .h(px(18.))
                .flex()
                .items_center()
                .cursor_ns_resize()
                .on_mouse_down(MouseButton::Left, |_, _, _| {})
                .on_drag(Line(param), |_, _, _, cx| cx.new(|_| Empty))
                .tooltip(tip("Drag this line up or down"))
                .child(div().w(px(10.)).h(px(2.)).bg(light))
                // Something to hold, on the side of the oldest voice, so that it never covers the newest.
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap(px(2.))
                        .w(px(34.))
                        .h(px(18.))
                        .rounded_sm()
                        .bg(light)
                        .children([0, 1, 2].map(|_| div().w(px(14.)).h(px(1.5)).bg(theme::ink()))),
                )
                .child(div().flex_1().h(px(2.)).bg(light))
        }))
        .into_any_element();
    let below = canvas(|_, _, _| (), move |area, (), window, _| {
        if on || would.is_some() {
            history::paint_change(area, &changes.borrow(), &change, window)
        }
    })
    .absolute()
    .inset_0()
    .into_any_element();
    let mut left = level_marks(small || f32::from(window.viewport_size().height) < 840.0);
    if step == Step::Deess {
        left = left.into_iter().map(|(at, _)| (at, format!("{:.0}", FLOOR * (1.0 - at) - QUIETER).into())).collect();
    }
    let mut rows = vec![Row { left, plot: Some(plot), ..Row::default() }];
    if !small {
        let plot = div().size_full().relative().child(below).child(mark(lane).left(px(4.)).bottom(px(2.)).px(px(4.)).rounded_sm().bg(theme::well().opacity(0.8)).text_color(theme::text())).into_any_element();
        rows.push(Row { left: lane_marks, height: Some(if low { 40. } else { 68. }), plot: Some(plot), ..Row::default() });
    }
    let before = theme::text().opacity(0.8);
    let mut keys = vec![];
    if !small {
        keys.push((before, heard.into()));
        if on {
            keys.push((colour, if step == Step::Out { "After all steps" } else { "After this step" }.into()));
        }
        if would.is_some() {
            keys.push((colour, "Would be turned down".into()));
        }
        // The dial says the same where there is no room for it here.
        keys.extend(threshold.filter(|_| wide).map(|(param, words)| {
            (theme::glow(), format!("{words} {}", format(&param.spec(), app.sound().get(param))).into())
        }));
    }
    Frame {
        keys,
        corner: match (small, there, on) {
            (true, ..) => None,
            // The strip over it says it in large words.
            (_, false, _) => None,
            // The key says what it would do.
            _ if would.is_some() => None,
            (_, _, false) => Some("Off: your voice goes through as it is".into()),
            _ => None,
        },
        rows,
        below: vec![(0.0, "8 seconds ago".into()), (0.5, "4".into()), (1.0, "Now".into())],
    }
    .build()
}

/// The rule that a gate or a compressor follows, with the voice as a ball on it.
fn rule_plot(app: &MicApp, step: Step) -> Stateful<Div> {
    let sound = app.sound();
    let get = |p: Param| sound.get(p) as f32;
    let (threshold, ratio, gain, range) =
        (if step == Step::Gate { get(GateThreshold) } else { get(CompressorThreshold) }, get(CompressorRatio), get(CompressorGain), get(GateRange));
    let (gate, on) = (step == Step::Gate, step.is_on(app));
    let out = move |db: f32| match db {
        _ if gate && db < threshold => db - range,
        _ if gate => db,
        _ if db > threshold => threshold + (db - threshold) / ratio + gain,
        _ => db + gain,
    };
    let now = if gate { &app.gate } else { &app.compressor };
    let (now, colour) = ((on && app.state.mic.is_some()).then(|| [now[0].level, now[1].level]), if on { step.colour() } else { theme::dim() });
    let plot = canvas(|_, _, _| (), move |area, (), window, _| history::paint_rule(area, out, now, colour, window))
        .absolute()
        .inset_0()
        .into_any_element();
    let frame = Frame {
        keys: vec![(colour, if on { "Loudness in and out" } else { "What it does when it is on" }.into())],
        corner: None,
        rows: vec![Row { left: level_marks(false), plot: Some(plot), ..Row::default() }],
        below: vec![(level_height(-48.0), "-48".into()), (level_height(-24.0), "-24".into()), (1.0, "In, dB".into())],
    };
    div()
        .id("rule")
        .flex()
        .flex_col()
        .tooltip(tip("Along: how loud you are. Up: how loud it leaves this step. The thin line is no change."))
        .child(frame.build().flex_1())
}

struct Tone;

/// The low part that "Cut rumble" takes out, for a picture with pitches along it.
/// `short` leaves the words out, where the first point stands on them.
pub fn rumble(app: &MicApp, short: bool) -> Option<Div> {
    let freq = match app.sound().high_pass {
        HighPass::Off => return None,
        HighPass::Low => 75.0,
        HighPass::High => 150.0,
    };
    Some(
        div()
            .absolute()
            .left_0()
            .top_0()
            .bottom_0()
            .w(relative(EQ_FREQ.position(freq) as f32))
            .bg(theme::well().opacity(0.62))
            .border_r_1()
            .border_color(theme::text().opacity(0.55))
            .child(mark(if short { "Cut".into() } else { format!("Rumble cut, under {freq:.0} Hz") }).left(px(6.)).top(px(6.)).w(px(76.))),
    )
}

/// The live spectrum, with the part that the step adds to. The point sets how much and from where.
fn tone_plot(app: &MicApp, step: Step, small: bool, cx: &mut Context<MicApp>) -> Div {
    let on = step.is_on(app);
    let (amount, tune) =
        if step == Step::Exciter { (ExciterMix, ExciterTune) } else { (BigBottomDrive, BigBottomTune) };
    let sound = app.sound();
    let (part, freq) = (sound.get(amount) as f32 / 100.0, sound.get(tune));
    let at = EQ_FREQ.position(freq) as f32;
    let (levels, tube, colour) = (app.studio_meters.before.clone(), app.tube.clone(), step.colour());
    let high = step == Step::Exciter;
    // What "Cut rumble" takes out of the weight again.
    let under = match app.sound().high_pass {
        HighPass::Off => 0.0,
        HighPass::Low => 75.0,
        HighPass::High => 150.0,
    };
    let hidden = (!high && under > 0.0).then(|| EQ_FREQ.position(under) as f32);
    let corner = match (on, high) {
        (false, _) => Some("Off: nothing is added".to_owned()),
        (_, true) => None,
        _ if under == 0.0 => Some(format!("Weight sits under {freq:.0} Hz")),
        _ if freq > under + 5.0 => Some(format!("Weight sits between {under:.0} and {freq:.0} Hz")),
        _ => Some("\"Cut rumble\" takes all of this out again".into()),
    };
    let plot = div()
        .id("tone")
        .debug_selector(|| "tone".into())
        .size_full()
        .on_drag_move(cx.listener(move |app, event: &DragMoveEvent<Tone>, _, cx| {
            let (at, area) = (event.event.position, event.bounds);
            let across = ((at.x - area.left()) / area.size.width).clamp(0.0, 1.0);
            let up = ((area.bottom() - at.y) / area.size.height).clamp(0.0, 1.0);
            app.edit_sound(cx, |s| {
                s.set(tune, EQ_FREQ.value_at(f64::from(across)));
                s.set(amount, f64::from(up) * 100.0);
            });
        }))
        .child(
            canvas(|_, _, _| (), move |area, (), window, _| {
                studio_view::paint_spectra(area, &levels, &levels, &tube, window);
                studio_view::paint_pitches(area, window);
                paint_added(area, at, part, high, hidden, if on { colour } else { colour.opacity(0.35) }, window);
            })
            .absolute()
            .inset_0(),
        )
        // Under the weight that is added here.
        .children((!high).then(|| rumble(app, small)).flatten())
        .child(
            div()
                .id("tone-point")
                .debug_selector(|| "tone-point".into())
                .role(Role::Slider)
                .aria_label(if high { "Sparkle" } else { "Weight" })
                .aria_value(format!("{:.0}% from {freq:.0} Hz", part * 100.0))
                .absolute()
                .left(relative(at))
                .top(relative(1.0 - part))
                .ml(px(-13.))
                .mt(px(-13.))
                .size(px(26.))
                .rounded_full()
                .bg(if on { colour } else { theme::faded(colour) })
                .border_2()
                .border_color(theme::text())
                .cursor_grab()
                .on_mouse_down(MouseButton::Left, |_, _, _| {})
                .on_drag(Tone, |_, _, _, cx| cx.new(|_| Empty))
                .tooltip(tip("Drag up for more of it, and sideways for where it starts"))
                // On the side where nothing is added.
                .child(
                    div()
                        .absolute()
                        .top(px(-1.))
                        .map(|s| if high { s.right(px(30.)) } else { s.left(px(30.)) })
                        .px(px(7.))
                        .py(px(2.))
                        .rounded_sm()
                        .bg(theme::well().opacity(0.82))
                        .whitespace_nowrap()
                        .child(title(
                            format!("{:.0}% {} {}", part * 100.0, if high { "from" } else { "under" }, format(&tune.spec(), freq)),
                            16.,
                        ).text_color(theme::text())),
                ),
        )
        .into_any_element();
    let amounts = [0.0, 0.5, 1.0].map(|part: f32| (part, format!("{:.0}%", part * 100.0).into()));
    Frame {
        keys: if small {
            vec![]
        } else {
            vec![(theme::live(), "Your voice now".into()), (colour, if high { "Where sparkle is added" } else { "Where weight is added" }.into())]
        },
        corner: corner.filter(|_| !small).map(Into::into),
        rows: vec![Row {
            left: amounts.into(),
            right: if small { vec![] } else { studio_view::level_scale() },
            tints: [Some(colour), Some(theme::live())],
            height: None,
            plot: Some(plot),
        }],
        below: pitches(),
    }
    .build()
}

fn paint_added(area: Bounds<Pixels>, at: f32, part: f32, high: bool, cut: Option<f32>, colour: Hsla, window: &mut Window) {
    const COUNT: usize = 96;
    // Full on the far side of the point, and gone about an octave before it.
    let shape = |x: f32| {
        let away = if high { x - at } else { at - x };
        light::smooth(-0.13, 0.05, away) * part * cut.map_or(1.0, |cut| light::smooth(cut - 0.06, cut + 0.02, x))
    };
    let place = |i: usize| -> Point<Pixels> {
        let x = i as f32 / COUNT as f32;
        point(area.left() + area.size.width * x, area.bottom() - area.size.height * shape(x))
    };
    let line: Vec<_> = (0..=COUNT).map(place).collect();
    let mut path = gpui::PathBuilder::fill();
    path.move_to(point(area.left(), area.bottom()));
    line.iter().for_each(|p| path.line_to(*p));
    path.line_to(point(area.right(), area.bottom()));
    path.close();
    if let Ok(path) = path.build() {
        window.paint_path(path, colour.opacity(0.30));
    }
    history::stroke(&line, 6.0, colour.opacity(0.2), window);
    history::stroke(&line, 2.4, colour, window);
    let x = area.left() + area.size.width * at;
    window.paint_quad(fill(Bounds::new(point(x, area.top()), size(px(1.), area.size.height)), colour.opacity(0.5)));
}

/// The voice as every program gets it, as a landscape that grows while you talk.
pub fn voice(app: &MicApp) -> Div {
    let (land, clock, ground) = (app.live_land.clone(), app.clock(), [0.070, 0.063, 0.058]);
    let muted = app.muted();
    // The pitches that the open step works on.
    let sound = app.sound();
    let works = (app.page == Page::Mic && app.step.is_on(app)).then_some(app.step).and_then(|step| {
        let name = step.name();
        Some(match step {
            Step::Exciter => (step.colour(), [sound.get(ExciterTune), 16_000.0], name),
            Step::BigBottom => (step.colour(), [50.0, sound.get(BigBottomTune)], name),
            Step::Deess => (step.colour(), [4500.0, 11_000.0], name),
            Step::Equaliser => {
                let band = app.studio.eq.bands[app.band];
                let wide = 2f64.powf(0.5 / band.q.max(0.3));
                (studio_view::band_colour(app.band), [band.freq / wide, band.freq * wide], studio_view::band_name(app.band))
            }
            _ => return None,
        })
    });
    div()
        .relative()
        .rounded_lg()
        .overflow_hidden()
        .bg(theme::well())
        .child(
            canvas(|_, _, _| (), move |area, (), window, cx| {
                land.borrow_mut().paint(area, clock, ground, window);
                lab_view::paint_edges(&land.borrow(), works.map(|(colour, part, _)| (colour, part)), window, cx);
            })
            .absolute()
            .inset_0()
            // No peak reaches the words over it.
            .top(px(34.)),
        )
        .child(
            div()
                .absolute()
                .top(px(12.))
                .left(px(18.))
                .child(title(if muted { "XDM-100 muted" } else { "Your voice through the XDM-100" }, 21.))
                .child(note("Loud is high. Low notes are at the back, sharp ones in front."))
                .children(works.map(|(colour, _, name)| key(colour, format!("Where {name} works, at the right edge")))),
        )
}

fn out(app: &MicApp, small: bool, window: &Window, cx: &mut Context<MicApp>) -> Div {
    let to = |page| move |app: &mut MicApp, _: &mut Window, cx: &mut Context<MicApp>| app.open_page(page, cx);
    let (peak, muted, apps) = (app.trail.borrow().now(), app.muted(), app.hearing());
    let names = match apps.as_slice() {
        [] => String::new(),
        [one] => (*one).to_owned(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    };
    let (lit, words) = if app.call_elsewhere() {
        (theme::amber(), "The call uses another microphone. Open Calls to move it.".into())
    } else if app.other_mic_in_use() {
        (theme::amber(), "Another microphone is live. Apps can still hear it.".into())
    } else if app.state.mic.is_none() {
        (theme::amber(), "Plug in the XDM-100 to see its output.".into())
    } else if let Some(warning) = app.listener_warning() {
        (theme::amber(), format!("{warning}."))
    } else if app.private() {
        (theme::cream(), "Private. Apps hear no XDM-100 audio.".into())
    } else if muted {
        (theme::red(), "The XDM-100 is muted.".into())
    } else {
        let text = match apps.len() {
            0 => "No app listens to this mic right now.".into(),
            1 => format!("{names} hears this now."),
            _ => format!("{names} hear this now."),
        };
        (theme::live(), text)
    };
    div()
        .flex()
        .flex_col()
        .rounded_lg()
        .overflow_hidden()
        .bg(theme::panel())
        .child(
            div()
                .flex()
                .flex_none()
                .flex_col()
                .gap_3()
                .p_4()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(title("Apps that hear you", if small { 21. } else { 28. }))
                                .child(div().flex().items_center().gap_2().pt(px(4.)).child(lamp(muted || peak > 0.12, lit, 12.)).child(note(words))),
                        )
                        .child(
                            button("record-sample", Some("audio-waveform"), "Study your voice", Look::Quiet, cx, to(crate::app::Page::Voice))
                                .tooltip(tip("Opens a recording as a landscape, with what it says about your voice, and other sounds to try on it.")),
                        ),
                )
                .child(mic_view::hearers(app, cx)),
        )
        // The live voice as a landscape stands under all columns where there is the height for it, and on the Voice page.
        // Here is what all the steps did together, in numbers and as it went.
        .child(
            div().flex().flex_none().gap(px(if small { 8. } else { 12. })).mx(px(if small { 12. } else { 16. })).mb_3().children(outcome(app).map(|(name, numbers, words)| {
                div()
                    .flex_1()
                    .min_w_0()
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .bg(theme::raised().opacity(0.55))
                    .child(div().text_size(px(14.)).text_color(theme::dim()).child(name))
                    .child(title(numbers, if small { 19. } else { 26. }))
                    .child(note(words).truncate())
            })),
        )
        .child(levels_plot(app, Step::Out, small, window, cx).map(|s| if small { s.flex_none().h(px(230.)).mx_3().mb_3() } else { s.flex_1().min_h(px(190.)).mx_4().mb_4() }))
}
