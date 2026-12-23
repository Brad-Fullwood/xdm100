//! Voice set-up: it listens to the room and to the voice, and says what it heard and changed.
use crate::{
    app::MicApp,
    chart::{Frame, Row},
    controls::{Look, about, button, icon, lamp, plate, title},
    editors::level_marks,
    history::{self, View},
    theme,
};
use gpui::{AnyElement, Context, Div, FontWeight, Role, SharedString, canvas, div, prelude::*, px};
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

pub fn render(app: &MicApp, tune: &Tune, small: bool, cx: &mut Context<MicApp>) -> Div {
    match tune {
        Tune::Quiet { left } => {
            let part = 1.0 - left / 3.0;
            sheet(0, small, cx)
                .child(says("Stay quiet for a moment", "It hears your room first: fans, the computer, the street.", small))
                .child(lights("Listening to the room", part))
                .child(levels(app, "The room, live", small))
        }
        Tune::Speak { heard } if *heard < 1.0 => sheet(1, small, cx)
            .child(says("Read this aloud", "Sit where you sit on calls, and talk as loudly as you do there.", small))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .rounded_md()
                    .bg(theme::well())
                    .border_2()
                    .border_color(theme::ink())
                    .text_color(theme::text())
                    .map(|s| if small { s.p_3().text_size(px(17.)).line_height(px(25.)) } else { s.px_8().py_6().text_size(px(27.)).line_height(px(41.)) })
                    .child(div().flex_1().min_w_0().max_w(px(1080.)).child(TEXT)),
            )
            .child(lights("How much of your voice it has", *heard))
            .child(levels(app, "Your voice, live", small)),
        Tune::Speak { .. } => sheet(2, small, cx)
            .child(says("Working out your sound", "This takes a second.", small))
            .child(lights("Working out your sound", 1.0))
            .child(levels(app, "Your voice, live", small)),
        Tune::Done(report) => done(app, report, small, cx),
        Tune::Failed(why) => sheet(0, small, cx)
            .child(says("That did not work", why.clone(), small))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .gap_3()
                    .child(button("tune-again", Some("refresh-cw"), "Try again", Look::InkChosen, cx, start)),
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
                            .gap_3()
                            .p_3()
                            .rounded_md()
                            .border_1()
                            .border_color(theme::ink().opacity(0.3))
                            .child(icon(glyph, 24., theme::ink()).flex_none())
                            .child(div().min_w_0().child(title(name, 19.)).child(about(words)))
                    }),
                ),
            )
            .child(levels(app, "What the mic hears now", small)),
    }
}

fn step(step: TuneStep) -> impl Fn(&mut MicApp, &mut gpui::Window, &mut Context<MicApp>) + 'static {
    move |app, _, _| app.send(Request::Tune(step))
}

pub fn start(app: &mut MicApp, _: &mut gpui::Window, _: &mut Context<MicApp>) {
    app.send(Request::MicCheck(false));
    app.send(Request::Tune(TuneStep::Start));
}

/// The plate, with how far along it is and a way out.
fn sheet(at: usize, small: bool, cx: &mut Context<MicApp>) -> Div {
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
            .when(!small || now, |s| s.child(title(name, 18.)))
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

fn says(head: impl Into<SharedString>, words: impl Into<SharedString>, small: bool) -> Div {
    div()
        .flex_none()
        .child(title(head, if small { 26. } else { 40. }))
        .child(about(words).text_size(px(if small { 15. } else { 18. })).line_height(px(if small { 20. } else { 25. })))
}

/// How much it has heard of what it needs.
fn lights(name: &'static str, part: f32) -> AnyElement {
    let lit = (part.clamp(0.0, 1.0) * LIGHTS as f32).round() as usize;
    div()
        .id("tune-progress")
        .role(Role::ProgressIndicator)
        .aria_label(name)
        .flex()
        .flex_none()
        .gap(px(4.))
        .p(px(5.))
        .rounded_md()
        .bg(theme::well())
        .children((0..LIGHTS).map(|i| {
            div().flex_1().h(px(12.)).rounded_sm().bg(if i < lit { theme::live() } else { theme::panel() })
        }))
        .into_any_element()
}

/// What the mic hears, so that a noise that is in the way can be seen.
fn levels(app: &MicApp, name: &'static str, small: bool) -> Div {
    let past = app.history.clone();
    let view = View { levels: |r| [r.input; 2], colour: theme::live(), on: true };
    let plot = div()
        .relative()
        .size_full()
        .child(
            canvas(|_, _, _| (), move |area, (), window, _| history::paint(area, &past.borrow(), &view, window))
                .absolute()
                .inset_0(),
        )
        .into_any_element();
    Frame {
        keys: vec![(theme::live(), name.into())],
        corner: None,
        rows: vec![Row { left: level_marks(small), right: vec![], height: None, plot }],
        below: vec![(0.0, "8 seconds ago".into()), (1.0, "Now".into())],
    }
    .build()
    .map(|s| if small { s.flex_none().h(px(150.)) } else { s.flex_1().min_h(px(130.)) })
}

fn done(app: &MicApp, report: &TuneReport, small: bool, cx: &mut Context<MicApp>) -> Div {
    let poor = report.findings.iter().filter(|f| f.grade == Grade::Poor).count();
    let (head, words) = match poor {
        0 => ("Your mic is set up for your voice", "The new sound is on now, for every app. This is what it heard and what it did."),
        _ => ("Set up, with something for you to change", "The new sound is on now. What needs you is marked red."),
    };
    let row = |pair: &[Finding]| {
        div()
            .flex()
            .flex_grow_1()
            .flex_shrink_0()
            .gap_3()
            .children(pair.iter().map(|f| card(f)))
            .when(pair.len() == 1 && report.findings.len() > 1, |s| s.child(div().flex_1()))
    };
    let across = if small { 1 } else { 2 };
    sheet(2, small, cx)
        .child(says(head, words, small))
        .child(div().flex().flex_col().flex_grow_1().flex_shrink_0().gap_3().children(report.findings.chunks(across).map(row)))
        .child(
            div()
                .flex()
                .flex_none()
                .flex_wrap()
                .items_center()
                .gap_3()
                .child(button("tune-keep", Some("check"), "Keep this sound", Look::InkChosen, cx, step(TuneStep::Close)))
                .when(app.state.check.is_none(), |s| {
                    s.child(button("tune-hear", Some("play"), "Hear yourself back", Look::Ink, cx, |app, _, _| {
                        app.send(Request::MicCheck(true))
                    }))
                })
                .when(report.can_undo, |s| {
                    s.child(button("tune-undo", Some("undo-2"), "Put my old sound back", Look::Ink, cx, step(TuneStep::Undo)))
                }),
        )
}

fn card(found: &Finding) -> Div {
    let (colour, grade) = match found.grade {
        Grade::Good => (theme::live(), "Good"),
        Grade::Fair => (theme::amber(), "Could be better"),
        Grade::Poor => (theme::red(), "Needs you"),
    };
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .justify_center()
        .gap_1()
        .px_4()
        .py_3()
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
        .child(div().text_size(px(15.)).line_height(px(21.)).text_color(theme::dim()).child(found.advice.clone()))
}
