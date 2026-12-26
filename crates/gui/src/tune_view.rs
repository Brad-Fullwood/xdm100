//! Voice set-up: it listens to the room and to the voice, and says what it heard and changed.
use crate::bar::Scrolls;
use crate::sound_view::Step;
use crate::{
    app::{Confirm, InputField, MicApp},
    chart::{Frame, Row, key},
    controls::{Look, about, button, choices, icon, lamp, note, panel, plate, tip, title},
    editors::level_marks,
    hero,
    history::{self, View},
    theme,
};
use gpui::{AnyElement, Context, Div, FontWeight, Hsla, PathBuilder, Role, SharedString, Window, canvas, div, point, prelude::*, px};
use xdm100_core::{
    ipc::Request,
    studio::{Finding, Grade, Tune, TuneReport, TuneStep},
};

/// Every sound of English, a few sharp S sounds, and full stops, after which the room is heard.
pub const TEXT: &str = "Good morning, everyone. I'm just checking how I sound today. Six slow ships \
sailed past the old stone bridge, while the moon rose above them. Please look at the budget before \
Thursday, and call me if anything changes. The first choice is usually the right one. That's all \
from me. Thanks for listening.";

const LIGHTS: usize = 40;

pub fn render(app: &MicApp, tune: &Tune, small: bool, wide: bool, window: &gpui::Window, cx: &mut Context<MicApp>) -> Div {
    match tune {
        Tune::Quiet { left } => {
            let part = 1.0 - left / 3.0;
            sheet(0, small, wide, cx)
                .when(brief(window), |s| s.gap(px(10.)))
                .child(says("Stay quiet for a moment", "It hears your room first: fans, the computer, the street.", small, window))
                .children(overheard(app, window, cx))
                .child(lights("Listening to the room", part, format!("{:.0} s left", left.ceil())))
                .child(listening(app, "The room, live", true, small, window))
        }
        Tune::Speak { heard } if *heard < 1.0 => sheet(1, small, wide, cx)
            .when(brief(window), |s| s.gap(px(10.)))
            .child(says("Read this aloud", "Sit where you sit on calls, and talk as loudly as you do there.", small, window))
            // Before the words, as whoever reads them aloud is heard at once.
            .children(overheard(app, window, cx))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .rounded_md()
                    .bg(theme::well())
                    .border_2()
                    .border_color(theme::ink())
                    .text_color(theme::text())
                    .map(|s| if small { s.p_3().text_size(px(17.)).line_height(px(25.)) } else if crate::header::low(window) { s.px_6().py_4().text_size(px(20.)).line_height(px(30.)) } else { s.px_8().py_6().text_size(px(27.)).line_height(px(41.)) })
                    .child(div().flex_1().min_w_0().max_w(px(1080.)).child(TEXT)),
            )
            .child(lights("How much of your voice it has", *heard, match (*heard * 100.0).round() {
                0.0 => "Waiting for your voice".into(),
                part => format!("{part:.0}% of what it needs"),
            }))
            .map(|s| {
                // The words to read take most of a lower window. Where to sit was shown in the step before.
                if small || crate::page::tall(window) {
                    s.child(listening(app, "Your voice, live", false, small, window))
                } else if crate::header::low(window) && !app.hearing().is_empty() {
                    s
                } else {
                    s.child(levels(app, "Your voice, live", false, small, false).min_h(px(60.)))
                }
            }),
        Tune::Speak { .. } => sheet(2, small, wide, cx)
            .child(says("Working out your sound", "This takes a second.", small, window))
            .child(lights("Working out your sound", 1.0, "Nearly done".into()))
            .child(levels(app, "Your voice, live", false, small, false)),
        Tune::Done(report) if small => done(app, report, small, wide, window, cx),
        // GPUI counts the plate's absolute grain layer plus its padding as overflow if the plate itself scrolls.
        Tune::Done(report) => div().flex().flex_col().child(
            div().id("tune-done").flex().flex_col().flex_1().min_h_0()
                .child(crate::page::filled(done(app, report, small, wide, window, cx)))
                .scrolls("tune-done"),
        ),
        Tune::Failed(why) => sheet(0, small, wide, cx)
            .child(says("That did not work", why.clone(), small, window))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .gap_3()
                    .child(button("tune-again", Some("refresh-cw"), "Try again", Look::InkChosen, cx, |app, _, _| begin(app))),
            )
            .child(
                div().flex().flex_none().gap_3().when(small, |s| s.flex_col()).children(
                    [
                        ("mic", "The mic is live", "Not muted here, and not by its own button."),
                        ("volume-x", "Three quiet seconds", "Nobody talks and nothing plays when it starts."),
                        ("captions", "Then read aloud", "About twenty seconds, as loudly as on a call."),
                    ]
                    .map(|(glyph, name, words)| {
                        div()
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .gap_3()
                            .p_3()
                            .rounded_md()
                            .border_1()
                            .border_color(theme::ink().opacity(0.3))
                            .when(small || !crate::header::tight(window), |s| s.child(icon(glyph, 24., theme::ink()).flex_none()))
                            .child(div().flex_1().min_w_0().child(title(name, 19.)).child(about(words)))
                    }),
                ),
            )
            .child(levels(app, "What the mic hears now", false, small, false)),
    }
}

/// What the mic hears, with where to sit beside it, while that still can be changed.
fn listening(app: &MicApp, name: &'static str, room: bool, small: bool, window: &Window) -> Div {
    let tight = !small && crate::header::tight(window);
    let heard = levels(app, name, room, small, tight);
    if small {
        return div().flex().flex_col().flex_none().gap_3().child(heard).child(where_to_speak(true, true, window));
    }
    let zoned = crate::page::tall(window);
    div()
        .flex()
        .flex_1()
        .gap_4()
        .child(heard.flex_1().min_w_0())
        .child(where_to_speak(zoned, app.hearing().is_empty(), window).flex_none().w(px(if zoned { 640. } else if tight { 290. } else { 400. })))
}

/// How far from the mic to speak, drawn to scale. The distances and the end to speak into are from RØDE's own guide.
fn where_to_speak(zoned: bool, alone: bool, window: &Window) -> Div {
    /// Centimetres from one side of the picture to the other.
    const SHOWN: f32 = 34.0;
    let tight = !crate::header::narrow(window) && crate::header::tight(window);
    // The warning that an app listens takes some of the height too.
    let short = tight && !alone && crate::header::low(window);
    let compact = !zoned && !crate::page::tall(window);
    let mic = if short { 80. } else if tight || compact { 100. } else { 150. };
    let zones = [(5.0, theme::amber()), (15.0, theme::live()), (30.0, theme::phones())];
    let picture = canvas(|_, _, _| (), move |area, (), window, _| {
        let scale = f32::from(area.size.width) / SHOWN;
        let from = point(area.right(), area.center().y);
        let at = |cm: f32, turn: f32| point(from.x - px(cm * scale * turn.cos()), from.y + px(cm * scale * turn.sin()));
        // As wide as the height allows for the farthest one, so that no arc is cut.
        let open = (f32::from(area.size.height) * 0.48 / (30.0 * scale)).clamp(0.1, 0.9).asin();
        let arc = |cm: f32| (0..=40).map(move |i| at(cm, open * (i as f32 / 20.0 - 1.0)));
        let mut inner = 0.0;
        for (outer, colour) in zones {
            let mut zone = PathBuilder::fill();
            zone.move_to(at(inner, -open));
            arc(outer).for_each(|p| zone.line_to(p));
            arc(inner).collect::<Vec<_>>().into_iter().rev().for_each(|p| zone.line_to(p));
            zone.close();
            if let Ok(zone) = zone.build() {
                window.paint_path(zone, colour.opacity(if outer == 15.0 { 0.42 } else { 0.16 }));
            }
            let edge: Vec<_> = arc(outer).collect();
            crate::history::stroke(&edge, if outer == 15.0 { 3.0 } else { 1.5 }, colour.opacity(0.9), window);
            inner = outer;
        }
    });
    let mark = |cm: f32, words: &'static str| {
        div()
            .absolute()
            // On the middle line, just inside its arc.
            .top(gpui::relative(0.5))
            .mt(px(-12.))
            .right(gpui::relative(cm / SHOWN))
            .mr(px(-68.))
            .w(px(60.))
            .text_size(px(13.5))
            .font_weight(FontWeight::SEMIBOLD)
            .child(words)
    };
    let zone = |colour: Hsla, name: &'static str, story: &'static str| {
        div()
            .flex_1()
            .min_w(px(110.))
            .child(div().flex().items_center().gap_2().child(lamp(true, colour, 12.)).child(title(name, 18.)))
            .child(note(story).text_size(px(14.)).line_height(px(19.)))
    };
    let zones = [
        zone(theme::phones(), "Further away", "Thinner, and the room and the keys come up."),
        zone(theme::live(), "A hand's width", "Clear, full and even. The best place."),
        zone(theme::amber(), "Closer", "Deep and warm, but P and B pop."),
    ];
    let intro = if tight && crate::header::low(window) {
        "Into the end of the mic. The keyboard goes behind it."
    } else {
        "Into the end of the mic, not its side. It hears least from behind, so that is the place for the keyboard."
    };
    let picture = div()
        .relative()
        .h(px(if short { 100. } else if compact || zoned || !crate::editors::wide(window) { 150. } else { 250. }))
        .rounded_md()
        .bg(theme::well())
        .overflow_hidden()
        // The front of the mic is a third down its picture, where the arcs begin.
        .child(hero::portrait(mic, Some(theme::live()), window).absolute().right(px(10.)).top(gpui::relative(0.5)).mt(px(-0.31 * mic * hero::TALL)))
        .child(div().absolute().top_0().bottom_0().left(px(12.)).right(px(mic + 6.)).child(picture.absolute().size_full()).child(mark(5., "5 cm").mt(px(if short { -40. } else { -52. })).mr(px(-30.))).child(mark(15., "15 cm").child(div().text_color(theme::live()).child("Best"))).child(mark(30., "30 cm")));
    panel().debug_selector(|| "speak-guide".into()).when(compact, |s| s.gap_2().p_3())
        // The plate around it writes in black.
        .text_color(theme::text())
        .child(title("Where to speak", 22.))
        .child(note(intro).max_w_full())
        .child(picture)
        .map(|s| {
            // Under each other in the narrower panel, where the window has the height for it. The warning that an app listens takes it.
            let below = f32::from(window.viewport_size().height) > 950.0 && alone;
            if zoned { s.child(div().flex().gap_3().children(zones)) } else if below { s.child(div().flex().flex_col().gap_2().children(zones.map(|z| z.flex_none()))) } else { s }
        })
}

fn step(step: TuneStep) -> impl Fn(&mut MicApp, &mut gpui::Window, &mut Context<MicApp>) + 'static {
    move |app, _, _| app.send(Request::Tune(step))
}

/// Whoever is in a call hears the set-up, so with an app listening it asks first.
pub fn start(app: &mut MicApp, _: &mut gpui::Window, cx: &mut Context<MicApp>) {
    app.awaiting_private = None;
    if app.safe_to_practise() {
        begin(app);
    } else {
        app.confirm = Some(Confirm::TuneInCall);
        cx.notify();
    }
}

pub fn begin(app: &mut MicApp) {
    app.confirm = None;
    app.before_tune = Some(app.in_use());
    app.send(Request::MicCheck(false));
    app.send(Request::Tune(TuneStep::Start));
}

/// The plate, with how far along it is and a way out.
fn sheet(at: usize, small: bool, wide: bool, cx: &mut Context<MicApp>) -> Div {
    let mark = |i: usize, name: &'static str| {
        let (now, past) = (i == at, i < at);
        div()
            .flex()
            .items_center()
            .gap_2()
            .when(!now && !past, |s| s.opacity(0.55))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(26.))
                    .rounded_full()
                    .border_2()
                    .border_color(theme::ink())
                    .when(now, |s| s.bg(theme::ink()).text_color(theme::cream()))
                    .text_size(px(14.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(if past { icon("check", 14., theme::ink()).into_any_element() } else { (i + 1).to_string().into_any_element() }),
            )
            .when(wide || now, |s| s.child(title(name, 18.)))
    };
    let mut row = div().flex().flex_none().items_center().gap_3();
    for (i, name) in ["The room", "Your voice", "Your sound"].into_iter().enumerate() {
        row = row.when(i > 0, |s| s.child(div().w(px(28.)).h(px(2.)).bg(theme::ink().opacity(0.35)))).child(mark(i, name));
    }
    let row = row
        .child(div().flex_1())
        .when(at < 2, |s| s.child(button("tune-stop", Some("x"), if small { "" } else { "Close, change nothing" }, Look::Ink, cx, step(TuneStep::Close))));
    plate(theme::cream()).map(|s| if small { s.p_4().gap_3() } else { s.px(px(26.)).py(px(18.)).gap_4() }).child(row)
}

/// A low window has no height to spare: every step must fit it whole.
fn brief(window: &Window) -> bool {
    !crate::header::narrow(window) && crate::header::low(window)
}

fn says(head: impl Into<SharedString>, words: impl Into<SharedString>, small: bool, window: &Window) -> Div {
    let [large, points, line] = if small { [26., 15., 20.] } else if brief(window) { [30., 16., 21.] } else { [40., 18., 25.] };
    div().flex_none().child(title(head, large)).child(about(words).text_size(px(points)).line_height(px(line)))
}

/// The plain mic goes to every app while it listens, so whoever is in a call should know.
fn overheard(app: &MicApp, window: &Window, cx: &mut Context<MicApp>) -> Option<Div> {
    let apps = app.hearing();
    let who = match apps.as_slice() {
        [] => return None,
        [one] => format!("{one} hears this too."),
        more => format!("{} hear this too.", more.join(" and ")),
    };
    Some(
        div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap_x(px(20.))
            .gap_y_1()
            .px_4()
            .py_2()
            .rounded_md()
            .bg(theme::well())
            .text_color(theme::amber())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(icon("triangle-alert", 20., theme::amber()))
                    .child(title(who, 19.))
                    // Without the room the button says it, in its tip.
                    .when(!brief(window) || !crate::header::tight(window), |s| s.child(div().text_color(theme::text()).child("Go private, and only this app hears you."))),
            )
            .child(crate::aside_view::keep_out("private-tune", "Go private", Look::Quiet, app, cx)),
    )
}

/// How much it has heard of what it needs.
fn lights(name: &'static str, part: f32, left: String) -> AnyElement {
    let lit = (part.clamp(0.0, 1.0) * LIGHTS as f32).round() as usize;
    div()
        .id("tune-progress")
        .role(Role::ProgressIndicator)
        .aria_label(name)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.))
        .p(px(5.))
        .pr_3()
        .rounded_md()
        .bg(theme::well())
        .text_color(theme::text())
        .children((0..LIGHTS).map(|i| {
            div().flex_1().h(px(12.)).rounded_sm().bg(if i < lit { theme::live() } else { theme::panel() })
        }))
        .child(div().flex_none().w(px(168.)).text_right().child(left))
        .into_any_element()
}

/// What the mic hears, so that a noise that is in the way can be seen.
/// In a `tight` place the level of the room takes the place of the name.
fn levels(app: &MicApp, name: &'static str, room: bool, small: bool, tight: bool) -> Div {
    let past = app.history.clone();
    // A room is far quieter than a voice, so its picture shows lower levels.
    const LOWER: f32 = 24.0;
    let of: fn(&history::Reading) -> [f32; 2] = if room { |r| [r.input + LOWER; 2] } else { |r| [r.input; 2] };
    let view = View { levels: of, colour: theme::live(), on: true };
    let now = app.history.borrow().under(0.5, |r| r.input).filter(|_| room);
    let mut left = level_marks(small);
    if room {
        left = left.into_iter().map(|(at, _)| (at, format!("{:.0}", history::FLOOR * (1.0 - at) - LOWER).into())).collect();
    }
    let plot = div()
        .relative()
        .size_full()
        .child(
            canvas(|_, _, _| (), move |area, (), window, _| history::paint(area, &past.borrow(), &view, window))
                .absolute()
                .inset_0(),
        )
        .into_any_element();
    let key = now.filter(|_| tight).map_or(name.into(), |db| format!("Your room: {db:.0} dB").into());
    Frame {
        keys: vec![(theme::live(), key)],
        corner: now.filter(|_| !tight).map(|db| format!("Your room: {db:.0} dB{}", if db < -55.0 { ", quiet enough" } else { "" }).into()),
        rows: vec![Row { left, plot: Some(plot), ..Row::default() }],
        below: vec![(0.0, "8 seconds ago".into()), (1.0, "Now".into())],
    }
    .build()
    .map(|s| if small { s.flex_none().h(px(150.)) } else { s.flex_1().min_h(px(130.)) })
}

fn done(app: &MicApp, report: &TuneReport, small: bool, wide: bool, window: &gpui::Window, cx: &mut Context<MicApp>) -> Div {
    // In a low window every finding is one line, so that all of them are in sight.
    let low = !wide && !crate::editors::picture_first(window);
    // Cards need the height of a large monitor. Under that the findings are lines beside the picture.
    let lines = wide && !crate::page::tall(window);
    let poor = report.findings.iter().filter(|f| f.grade == Grade::Poor).count();
    let apps = app.hearing();
    // Which one goes out is said by the switch under it, by the steps over it and by the list beside it.
    let on = if app.kept.is_some() { "The old one is on. Try the new one, then keep it." } else { "The new one is on, to try. Keep it, or go back." };
    let (head, words) = match poor {
        0 => ("Your new sound is ready", on.to_owned()),
        _ => ("Set up, with something for you to change", format!("{on} What needs you is marked red.")),
    };
    let across = if small { 1 } else { 2 };
    let next = div()
        .flex()
        .flex_none()
        .flex_wrap()
        .items_center()
        .gap_3()
        .when(low, |s| s.gap_y_2())
        .when(app.before_tune.is_some(), |s| {
            // The one that is lit goes out, so it says to whom.
            s.child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .child(about(match apps.as_slice() {
                        [] => "On now:".to_owned(),
                        [one] => format!("{one} hears:"),
                        more => format!("{} apps hear:", more.len()),
                    }))
                    .child(
                        choices(
                            "tune-compare",
                            [(true, if small { "Old" } else { "Old sound" }.into()), (false, if small { "New" } else { "New sound" }.into())],
                            &app.kept.is_some(),
                            theme::cream(),
                            cx,
                            |app, before, cx| app.hear_before(before, cx),
                        )
                        .id("tune-compare")
                        .tooltip(tip(if app.private() {
                            "Switches between your old sound and the new one, at the new gain. You are private, so only this app gets the one that is lit."
                        } else {
                            "Switches between your old sound and the new one, at the new gain. Whoever hears you gets the one that is lit."
                        })),
                    ),
            )
        })
        .children(keep(app, wide, cx))
        .when(report.can_undo, |s| {
            s.child(
                button("tune-undo", Some("undo-2"), if wide { "Discard the new sound" } else { "Discard" }, Look::Ink, cx, |app, _, cx| {
                    app.hear_before(false, cx);
                    app.send(Request::Tune(TuneStep::Undo));
                })
                .tooltip(tip("Your old sound and gain come back, as if nothing had happened.")),
            )
        });
    // What helps to decide stands apart from the decision.
    let hear = app.state.check.is_none().then(|| {
        button("tune-hear", Some("play"), "Hear yourself", Look::Ink, cx, |app, _, _| app.send(Request::MicCheck(true)))
            .tooltip(tip("Say something, and it plays back to you alone what the lit sound made of it."))
    });
    let other = other_steps(app);
    // What to do next stands above the findings, so that no window cuts it off.
    sheet(2, small, wide, cx)
        .when(!small && !crate::page::tall(window), |s| s.gap_2().py_2())
        .child(div().flex().flex_none().items_center().gap_3().child(says(head, words, small, window).flex_1().min_w_0()).children(hear))
        .child(next)
        .map(|s| {
            let rows = |found: Vec<&Finding>| {
                div()
                    .flex()
                    .flex_col()
                    .flex_grow_1()
                    .flex_shrink_0()
                    .gap_3()
                    .children(found.chunks(across).map(|pair| {
                        div().flex().flex_grow_1().flex_shrink_0().gap_3().children(pair.iter().map(|f| card(app, f)))
                    }))
                    .into_any_element()
            };
            let went = |points: f32| other.clone().map(|words| div().debug_selector(|| "also-off".into()).py(px(2.)).text_size(px(points)).line_height(px(20.)).text_color(theme::glow()).child(words));
            if low {
                let line = |f| line(app, f, small);
                let (tone, rest): (Vec<_>, Vec<_>) = report.findings.iter().partition(|f| f.what == "Tone");
                return s.child(
                    div().flex().flex_col().flex_none().px_4().py_2().rounded_md().bg(theme::well()).text_color(theme::text())
                        // First, as a step that went off is easily missed under the rest.
                        .children(went(14.))
                        .children(rest.into_iter().chain(tone).map(line)),
                );
            }
            if lines {
                let (tone, rest): (Vec<_>, Vec<_>) = report.findings.iter().partition(|f| f.what == "Tone");
                let left = div().flex().flex_col().flex_1().min_w_0().min_h_0().gap_3()
                    .children(tone.into_iter().map(|f| card(app, f).flex_none()))
                    .child(crate::editors::levels_plot(app, crate::sound_view::Step::Out, false, window, cx).flex_1().min_h(px(84.)));
                let right = div().flex().flex_col().justify_between().flex_1().min_w_0().px_4().py_3().rounded_md().bg(theme::well()).text_color(theme::text())
                    .children(rest.into_iter().map(|f| {
                        let (colour, grade) = judged(f, app.kept.is_some());
                        let changes: Vec<String> = steps_of(f).iter().filter_map(|step| became(app, *step)).collect();
                        let story = if changes.is_empty() { f.advice.clone() } else { changes.join(", ") };
                        div()
                            .child(div().flex().items_center().gap_2().child(lamp(true, colour, 12.)).child(title(SharedString::from(f.what.clone()), 19.).flex_1()).child(div().text_size(px(13.5)).text_color(colour).child(grade)))
                            .child(div().text_size(px(15.)).line_height(px(20.)).child(f.heard.clone()))
                            .child(div().text_size(px(14.)).line_height(px(19.)).text_color(theme::dim()).child(story))
                    }))
                    .children(went(15.));
                return s.child(div().flex().flex_1().min_h_0().gap_3().child(left).child(right));
            }
            let s = s.children(other.clone().map(|words| about(words).flex_none().font_weight(gpui::FontWeight::MEDIUM)));
            if !wide {
                return s.child(rows(report.findings.iter().collect()));
            }
            // What was done is seen on the left, the tone and the level, and the rest is read beside it.
            let (tone, rest): (Vec<_>, Vec<_>) = report.findings.iter().partition(|f| f.what == "Tone");
            s.child(
                div()
                    .flex()
                    .flex_grow_1()
                    .flex_shrink_0()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .gap_3()
                            .children(tone.into_iter().map(|f| card(app, f).flex_none()))
                            .child(crate::editors::levels_plot(app, crate::sound_view::Step::Out, false, window, cx).flex_1().min_h(px(200.))),
                    )
                    .child(div().flex().flex_1().min_w_0().flex_col().child(rows(rest))),
            )
        })
}

/// The new sound goes into the one that was in use, or gets a name of its own. A built-in sound cannot be changed.
fn keep(app: &MicApp, wide: bool, cx: &mut Context<MicApp>) -> Vec<gpui::Stateful<Div>> {
    fn close(app: &mut MicApp, cx: &mut Context<MicApp>) {
        app.hear_before(false, cx);
        app.before_tune = None;
        app.send(Request::Tune(TuneStep::Close));
    }
    let own = app.base.clone().filter(|name| app.presets.contains_key(name));
    let look = if own.is_some() { Look::Ink } else { Look::Lit(theme::amber()) };
    let new = button("tune-keep-new", Some("plus"), if wide { "Keep it as a new sound" } else { "Save as new" }, look, cx, |app, window, cx| {
        close(app, cx);
        app.naming = Some(String::new());
        app.type_into(InputField::PresetName, window, cx);
    });
    let into = own.map(|name| {
        button("tune-keep", Some("check"), if wide { format!("Keep it in \"{name}\"") } else { format!("Keep in \"{name}\"") }, Look::Lit(theme::amber()), cx, move |app, _, cx| {
            close(app, cx);
            app.save_sound(name.clone(), cx);
        })
    });
    into.into_iter().chain([new]).collect()
}

/// One finding as a line. What was done about it is said where someone has to do something, and otherwise in its tip.
fn line(app: &MicApp, found: &Finding, small: bool) -> Div {
    let (colour, grade) = judged(found, app.kept.is_some());
    // There is one place at the end of the line, and what was turned says more than that something was.
    let grade: SharedString = match steps_of(found) {
        [step] if !matches!(grade, "Needs you" | "Could be better") => became(app, *step).map_or(grade.into(), Into::into),
        _ => grade.into(),
    };
    // A long one beside the words would press them into a narrow column.
    let under = grade.chars().count() > 28;
    let change = div().text_size(px(13.5)).line_height(px(21.)).text_color(colour).child(grade.clone());
    let edge = px(if small { 85. } else { 97. });
    let (beside, below) = if under { (None, Some(change.pl(edge))) } else { (Some(change.flex_none()), None) };
    let id = format!("found-{}", found.what.to_lowercase().replace(' ', "-"));
    let selector = id.clone();
    div()
        .flex()
        .flex_col()
        .flex_none()
        .child(
            div()
                .id(SharedString::from(id))
                .debug_selector(move || selector)
                .flex()
                .items_start()
                .gap_2()
                .py(px(1.))
                .tooltip(tip(format!("{} {}", found.heard, found.advice)))
                .child(div().flex_none().pt(px(5.)).child(lamp(true, colour, 11.)))
                .child(title(SharedString::from(found.what.clone()), 17.).line_height(px(21.)).flex_none().w(px(if small { 66. } else { 78. })))
                .child(div().flex_1().min_w_0().text_size(px(14.)).line_height(px(21.)).child(found.heard.clone()))
                .children(beside),
        )
        .children(below)
        .when(matches!(grade.as_ref(), "Needs you" | "Could be better"), |s| {
            s.child(div().pl(edge).pb_1().text_size(px(14.)).line_height(px(18.)).text_color(theme::dim()).child(found.advice.clone()))
        })
        .when(found.what == "Tone" && app.in_use().studio.eq.on, |s| s.child(old_and_new(app, 32.)))
}

/// The steps that a finding is about.
fn steps_of(found: &Finding) -> &'static [Step] {
    match found.what.as_str() {
        "Noise" => &[Step::Clean],
        "Tone" => &[Step::Equaliser],
        "S sounds" => &[Step::Deess],
        "Loudness" => &[Step::Compressor, Step::Steady],
        _ => &[],
    }
}

/// What a step was set to and is set to in the new sound, such as "De-noise 50% to 70%".
fn became(app: &MicApp, step: Step) -> Option<String> {
    let (old, new) = (step.set_to(app.before_tune.as_ref()?), step.set_to(&app.in_use()));
    let was = |set: Option<String>| set.map_or("off".into(), |s| s.to_lowercase().replace("db", "dB"));
    (old != new).then(|| format!("{} {} to {}", step.name(), was(old), was(new)))
}

/// What the set-up changed that no finding speaks of. Steps that went off are easily missed.
fn other_steps(app: &MicApp) -> Option<String> {
    const SPOKEN: [Step; 5] = [Step::Clean, Step::Equaliser, Step::Deess, Step::Compressor, Step::Steady];
    let before = app.before_tune.as_ref()?;
    let now = app.in_use();
    let mut off = vec![];
    let mut else_ = vec![];
    for step in Step::ALL[..8].iter().copied().filter(|s| !SPOKEN.contains(s)) {
        match (step.set_to(before), step.set_to(&now)) {
            (Some(_), None) => off.push(step.name()),
            _ => else_.extend(became(app, step)),
        }
    }
    let off = (!off.is_empty()).then(|| format!("Also off in the new sound: {}.", off.join(", ")));
    let parts: Vec<String> = off.into_iter().chain((!else_.is_empty()).then(|| format!("Also: {}.", else_.join(", ")))).collect();
    (!parts.is_empty()).then(|| parts.join(" "))
}

/// `waits`: the old sound is still on, so nothing is fixed yet.
fn judged(found: &Finding, waits: bool) -> (Hsla, &'static str) {
    match found.grade {
        Grade::Good => (theme::live(), "Good"),
        // What the new sound takes care of asks nothing of anyone.
        Grade::Fair if matches!(found.what.as_str(), "Noise" | "Tone" | "S sounds") => {
            if waits { (theme::amber(), "Fixed in the new sound") } else { (theme::live(), "Fixed") }
        },
        // The computer makes up what little is missing, and the lamp beside the gain is green for it too.
        Grade::Fair if found.what == "Level" && found.heard.starts_with("Loud enough") => (theme::live(), "Good"),
        Grade::Fair => (theme::amber(), "Could be better"),
        Grade::Poor => (theme::red(), "Needs you"),
    }
}

/// The tone before and after, drawn over each other.
fn old_and_new(app: &MicApp, high: f32) -> Div {
    let old = app.before_tune.as_ref().map(|w| &w.studio).filter(|s| s.on && s.eq.on);
    div()
        .flex()
        .items_center()
        .gap_3()
        .pt_1()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(crate::studio_view::small_curve(old.map(|s| s.eq.bands), app.in_use().studio.eq.bands).h(px(high)))
                .child(div().flex().justify_between().text_size(px(12.)).line_height(px(14.)).text_color(theme::dim()).children(["Deep", "Middle", "Sharp"])),
        )
        .child(div().flex_none().child(key(theme::text().opacity(0.45), "Old")).child(key(theme::live(), "New sound")))
}

fn card(app: &MicApp, found: &Finding) -> Div {
    let (colour, grade) = judged(found, app.kept.is_some());
    let changes: Vec<String> = steps_of(found).iter().filter_map(|step| became(app, *step)).collect();
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap_1()
        .px_4()
        .py(px(10.))
        .rounded_md()
        .bg(theme::well())
        .text_color(theme::text())
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(lamp(true, colour, 13.))
                .child(title(SharedString::from(found.what.clone()), 21.).flex_1())
                .child(div().text_size(px(13.5)).text_color(colour).child(grade)),
        )
        .child(div().text_size(px(16.)).line_height(px(22.)).child(found.heard.clone()))
        .children(changes.into_iter().map(|words| div().text_size(px(15.)).line_height(px(21.)).font_weight(gpui::FontWeight::MEDIUM).child(words)))
        .child(div().text_size(px(15.)).line_height(px(21.)).text_color(theme::dim()).child(found.advice.clone()))
        // What was done to the tone is easier seen than read.
        .when(found.what == "Tone" && app.in_use().studio.eq.on, |s| s.child(old_and_new(app, 64.)))
}
