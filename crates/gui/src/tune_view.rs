//! Voice set-up: it listens to the room and to the voice, and says what it heard and changed.
use crate::{
    app::MicApp,
    controls::{Look, button, lamp, panel, title},
    theme,
};
use gpui::{Context, Div, Role, SharedString, div, prelude::*, px};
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

pub fn render(app: &MicApp, tune: &Tune, cx: &mut Context<MicApp>) -> Div {
    match tune {
        Tune::Quiet { left } => listening(
            "Stay quiet for a moment",
            "It listens to your room first: fans, the computer, the street.",
            1.0 - left / 3.0,
            None,
            cx,
        ),
        Tune::Speak { heard } if *heard < 1.0 => listening(
            "Now read this aloud",
            "Sit where you sit on calls, and talk as loudly as you do there.",
            *heard,
            Some(TEXT),
            cx,
        ),
        Tune::Speak { .. } => {
            listening("Working out your sound", "This takes a second.", 1.0, None, cx)
        }
        Tune::Done(report) => done(app, report, cx),
        Tune::Failed(why) => panel()
            .p_6()
            .flex()
            .flex_col()
            .gap_4()
            .child(title("That did not work", 28.))
            .child(div().text_size(px(17.)).child(why.clone()))
            .child(
                div()
                    .flex()
                    .gap_3()
                    .child(button("tune-again", Some("refresh-cw"), "Try again", Look::Lit(theme::amber()), cx, start))
                    .child(button("tune-close", None, "Close", Look::Quiet, cx, step(TuneStep::Close))),
            ),
    }
}

fn step(step: TuneStep) -> impl Fn(&mut MicApp, &mut gpui::Window, &mut Context<MicApp>) + 'static {
    move |app, _, _| app.send(Request::Tune(step))
}

pub fn start(app: &mut MicApp, _: &mut gpui::Window, _: &mut Context<MicApp>) {
    app.send(Request::MicCheck(false));
    app.send(Request::Tune(TuneStep::Start));
}

fn listening(head: &'static str, about: &'static str, part: f32, text: Option<&'static str>, cx: &mut Context<MicApp>) -> Div {
    let lit = (part.clamp(0.0, 1.0) * LIGHTS as f32).round() as usize;
    let light = |i: usize| {
        div().flex_1().h(px(10.)).rounded_full().bg(if i < lit { theme::live() } else { theme::well() })
    };
    panel()
        .p_6()
        .flex()
        .flex_col()
        .gap_4()
        .child(
            div()
                .flex()
                .items_center()
                .gap_4()
                .child(lamp(true, theme::live(), 16.))
                .child(title(head, 32.).flex_1())
                .child(button("tune-stop", Some("x"), "Stop", Look::Quiet, cx, step(TuneStep::Close))),
        )
        .child(div().text_size(px(16.)).text_color(theme::dim()).child(about))
        .child(
            div()
                .id("tune-progress")
                .role(Role::ProgressIndicator)
                .aria_label(head)
                .flex()
                .gap(px(4.))
                .children((0..LIGHTS).map(light)),
        )
        .children(text.map(|text| {
            div()
                .mt_2()
                .p_6()
                .rounded_lg()
                .bg(theme::well())
                .child(div().max_w(px(860.)).text_size(px(26.)).line_height(px(40.)).child(text))
        }))
}

fn done(app: &MicApp, report: &TuneReport, cx: &mut Context<MicApp>) -> Div {
    let poor = report.findings.iter().filter(|f| f.grade == Grade::Poor).count();
    let head = if poor == 0 { "Your mic is set up for your voice" } else { "Set up, with something for you to change" };
    panel()
        .p_6()
        .flex()
        .flex_col()
        .gap_4()
        .child(title(head, 32.))
        .child(
            div()
                .flex()
                .flex_col()
                .children(report.findings.iter().enumerate().map(|(i, f)| row(i, f))),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_3()
                .child(button("tune-keep", Some("check"), "Keep this sound", Look::Lit(theme::live()), cx, step(TuneStep::Close)))
                .when(app.state.check.is_none(), |s| {
                    s.child(button("tune-hear", Some("mic"), "Hear myself", Look::Quiet, cx, |app, _, _| {
                        app.send(Request::MicCheck(true))
                    }))
                })
                .when(report.can_undo, |s| {
                    s.child(button("tune-undo", Some("undo-2"), "Put my old sound back", Look::Quiet, cx, step(TuneStep::Undo)))
                }),
        )
}

fn row(i: usize, found: &Finding) -> Div {
    let (colour, grade) = match found.grade {
        Grade::Good => (theme::live(), "Good"),
        Grade::Fair => (theme::amber(), "Could be better"),
        Grade::Poor => (theme::red(), "Needs you"),
    };
    div()
        .flex()
        .gap_4()
        .py_3()
        .when(i > 0, |s| s.border_t_1().border_color(theme::line()))
        .child(div().pt(px(6.)).child(lamp(true, colour, 14.)))
        .child(
            div()
                .w(px(150.))
                .flex_none()
                .child(title(SharedString::from(found.what.clone()), 21.))
                .child(div().text_size(px(13.5)).text_color(theme::dim()).child(grade)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(px(16.))
                .line_height(px(23.))
                .child(found.heard.clone())
                .child(div().text_color(theme::dim()).child(found.advice.clone())),
        )
}
