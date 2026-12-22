//! The Firmware page: what the mic runs, and updating it in three steps.
use crate::{
    app::{Confirm, MicApp},
    controls::{Look, blocked, button, icon, lamp, note, panel, plate, title},
    theme,
    workers::{FirmwareRequest, FirmwareTask, Progress},
};
use gpui::{
    Bounds, BoxShadow, Context, Corners, Div, FontWeight, canvas, div, fill, linear_color_stop,
    linear_gradient, point, prelude::*, px, quad, size,
};
use xdm100_core::protocol::Firmware;

pub fn render(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    let check = app.firmware_check.as_ref().and_then(|c| c.as_ref().ok());
    let update_mode = check.is_some_and(|c| c.update_mode);
    let current = app
        .firmware()
        .map(|f| f.to_string())
        .or_else(|| check.and_then(|c| c.connected.clone()));
    let latest = check
        .map(|c| c.latest.clone())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| Firmware::CURRENT.to_string());
    let up_to_date = !update_mode && app.firmware().is_some_and(|f| f >= Firmware::CURRENT);
    let page = div()
        .flex()
        .flex_col()
        .gap_5()
        .child(summary(current, &latest, up_to_date, update_mode));
    match &app.firmware_check {
        Some(Err(why)) => page.child(
            panel()
                .child(title("The update tool did not answer", 22.))
                .child(note(why.clone()))
                .child(again(cx)),
        ),
        None => page.child(note("Checking the mic")),
        Some(Ok(_)) => page.child(steps(app, &latest, up_to_date, cx)),
    }
}

fn again(cx: &mut Context<MicApp>) -> Div {
    div().flex().child(button("check-again", Some("refresh-cw"), "Check again", Look::Quiet, cx, |app, _, cx| {
        app.firmware_check = None;
        let _ = app.workers.firmware.send(FirmwareRequest::Check);
        cx.notify();
    }))
}

fn summary(current: Option<String>, latest: &str, up_to_date: bool, update_mode: bool) -> Div {
    let (heading, story) = if update_mode {
        (
            "The mic is waiting to finish an update".to_owned(),
            "An update stopped part way. The mic is not broken: press Install below and it carries \
             on.",
        )
    } else if up_to_date {
        (
            "Your mic is up to date".to_owned(),
            "It runs the newest software RØDE has made for it. You can still download it to keep, \
             or test the update tool.",
        )
    } else if current.is_some() {
        (
            format!("Version {latest} is ready for your mic"),
            "It lets the noise gate dials reach every app, and lets you hear yourself in \
             headphones plugged into the mic. The mic works fine without it.",
        )
    } else {
        (
            "No mic connected".to_owned(),
            "Plug in the XDM-100 to see its version. You can download the update without it.",
        )
    };
    let version = |label: &'static str, number: String| {
        div()
            .child(div().text_size(px(14.)).child(label))
            .child(title(number, 54.))
    };
    plate(if up_to_date { theme::gate() } else { theme::compressor() })
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap_6()
        .px(px(30.))
        .py(px(24.))
        .child(microphone())
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w(px(320.))
                .gap_3()
                .child(title(heading, 30.))
                .child(div().max_w(px(560.)).line_height(px(21.)).child(story))
                .child(
                    div()
                        .flex()
                        .items_end()
                        .gap_6()
                        .child(version("On the mic", current.unwrap_or_else(|| "none".into())))
                        .when(!up_to_date, |s| {
                            s.child(div().pb_2().child(icon("play", 24., theme::ink())))
                                .child(version("New", latest.to_owned()))
                        }),
                ),
        )
}

/// A drawing of the XDM-100: a barrel mic on its stand.
fn microphone() -> impl IntoElement {
    canvas(|_, _, _| (), |area, (), window, _| {
        let at = |x: f32, y: f32, w: f32, h: f32| {
            Bounds::new(point(area.left() + px(x), area.top() + px(y)), size(px(w), px(h)))
        };
        let metal = linear_gradient(
            90.,
            linear_color_stop(gpui::rgb(0x0f0d0c), 0.),
            linear_color_stop(gpui::rgb(0x4a4541), 0.5),
        );
        window.paint_drop_shadows(
            at(10., 158., 110., 14.),
            Corners::all(px(7.)),
            &[BoxShadow::new(px(0.), px(4.), gpui::black().opacity(0.4)).blur_radius(px(8.))],
        );
        window.paint_quad(fill(at(10., 158., 110., 14.), theme::knob()).corner_radii(px(7.)));
        window.paint_quad(fill(at(60., 118., 10., 44.), theme::knob()));
        let part = |bounds, radius: f32| {
            quad(bounds, px(radius), metal, px(0.), gpui::transparent_black(), gpui::BorderStyle::Solid)
        };
        window.paint_quad(part(at(33., 0., 64., 126.), 26.));
        for row in 0..7 {
            let y = 14. + row as f32 * 7.;
            window.paint_quad(fill(at(41., y, 48., 3.), theme::text().opacity(0.24)).corner_radii(px(1.5)));
        }
        window.paint_quad(fill(at(33., 68., 64., 4.), gpui::rgb(0xd9a441)));
        window.paint_quad(fill(at(51., 84., 28., 28.), theme::ink()).corner_radii(px(14.)));
        window.paint_quad(fill(at(55., 88., 20., 20.), gpui::rgb(0x6b645d)).corner_radii(px(10.)));
        window.paint_quad(fill(at(64., 89., 2.5, 8.), theme::text()));
    })
    .flex_none()
    .w(px(130.))
    .h(px(176.))
}

#[derive(Clone, Copy, PartialEq)]
enum Step {
    Done,
    Now,
    Later,
}

fn step(number: u8, name: &'static str, state: Step, story: String, action: Div) -> Div {
    let colour = match state {
        Step::Done => theme::live(),
        Step::Now => theme::amber(),
        Step::Later => theme::raised(),
    };
    let ink = if state == Step::Later { theme::dim() } else { theme::ink() };
    div()
        .flex()
        .items_start()
        .gap_4()
        .child(
            div()
                .flex_none()
                .size(px(44.))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(colour)
                .text_color(ink)
                .child(if state == Step::Done {
                    icon("check", 24., ink).into_any_element()
                } else {
                    title(number.to_string(), 24.).into_any_element()
                }),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap_2()
                .child(title(name, 23.))
                .child(note(story))
                .child(action),
        )
}

fn bar(progress: &Progress) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .max_w(px(620.))
        .child(
            div()
                .flex()
                .justify_between()
                .child(progress.message.clone())
                .child(div().font_weight(FontWeight::SEMIBOLD).child(format!("{:.0}%", progress.percent))),
        )
        .child(
            div().h(px(16.)).p(px(3.)).rounded_md().bg(theme::well()).child(
                div()
                    .h_full()
                    .rounded_sm()
                    .w(gpui::relative((progress.percent / 100.0).clamp(0.01, 1.0)))
                    .bg(theme::amber()),
            ),
        )
}

/// What a step shows under its words: its progress, how it ended, or its button.
fn action(app: &MicApp, task: FirmwareTask, idle: Div) -> Div {
    match &app.firmware_task {
        Some((running, progress)) if *running == task => {
            if !progress.done {
                bar(progress)
            } else if let Some(error) = &progress.error {
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .gap_2()
                            .max_w(px(620.))
                            .child(icon("triangle-alert", 20., theme::amber()))
                            .child(div().flex_1().min_w_0().child(error.clone())),
                    )
                    .child(idle)
            } else {
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .when(!progress.message.is_empty(), |s| s.child(progress.message.clone()))
                    .child(idle)
            }
        }
        _ => idle,
    }
}

fn steps(app: &MicApp, latest: &str, up_to_date: bool, cx: &mut Context<MicApp>) -> Div {
    let Some(Ok(check)) = &app.firmware_check else {
        return div();
    };
    let busy = app.firmware_busy();
    let row = || div().flex().flex_wrap().items_center().gap_3();
    let run = |id: &'static str, glyph, label: &'static str, main: bool, task, cx: &mut Context<MicApp>| {
        if busy {
            return blocked(id, label, "Another step is running");
        }
        let look = if main { Look::Lit(theme::amber()) } else { Look::Quiet };
        button(id, Some(glyph), label, look, cx, move |app, _, cx| app.run_firmware(task, cx))
    };

    let fetch = row().child(run(
        "fw-download",
        "download",
        if check.cached { "Download again" } else { "Download" },
        !check.cached,
        FirmwareTask::Fetch,
        cx,
    ));
    let rehearse = if check.cached {
        row().child(run(
            "fw-rehearse",
            "play",
            if app.rehearsed { "Test again" } else { "Run the test" },
            !app.rehearsed,
            FirmwareTask::Rehearse,
            cx,
        ))
    } else {
        row().child(blocked("fw-rehearse", "Run the test", "Download the update first"))
    };

    let failing: Vec<_> = check.checks.iter().filter(|c| !c.ok).collect();
    let access = failing.iter().any(|c| c.name.to_lowercase().contains("access"));
    let sure = app.confirm == Some(Confirm::Install);
    let mut checks = div().flex().flex_col().gap_1();
    for item in &check.checks {
        checks = checks.child(
            div()
                .flex()
                .items_start()
                .gap_2()
                .max_w(px(680.))
                .child(div().pt(px(4.)).child(lamp(true, if item.ok { theme::live() } else { theme::red() }, 11.)))
                .child(div().flex_1().min_w_0().child(item.detail.clone())),
        );
    }
    let install = if up_to_date {
        row().child(blocked("fw-install", "Install", "Your mic already has this version"))
    } else if sure {
        div()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .rounded_lg()
            .bg(theme::raised())
            .child(title("Install it on your mic now?", 21.))
            .child(note(
                "Leave the mic plugged in and the laptop on until it finishes, about a minute. The \
                 mic is silent meanwhile. RØDE gives no way back to the old version.",
            ).text_color(theme::text()))
            .child(
                row()
                    .child(button("fw-install-yes", Some("check"), "Yes, install it", Look::Lit(theme::amber()), cx, |app, _, cx| {
                        app.run_firmware(FirmwareTask::Install, cx)
                    }))
                    .child(button("fw-install-no", None, "Not now", Look::Quiet, cx, |app, _, cx| {
                        app.confirm = None;
                        cx.notify();
                    })),
            )
    } else if !check.cached {
        row().child(blocked("fw-install", "Install", "Download the update first"))
    } else if !failing.is_empty() {
        row()
            .child(blocked("fw-install", "Install", "Fix the red items first"))
            .when(access, |s| {
                s.child(run("fw-allow", "check", "Allow access", true, FirmwareTask::AllowAccess, cx))
            })
    } else if busy {
        row().child(blocked("fw-install", "Install", "Another step is running"))
    } else {
        row().child(button("fw-install", Some("cpu"), "Install", Look::Lit(theme::amber()), cx, |app, _, cx| {
            app.confirm = Some(Confirm::Install);
            cx.notify();
        }))
    };
    let install = match &app.firmware_task {
        Some((FirmwareTask::AllowAccess, _)) => action(app, FirmwareTask::AllowAccess, install),
        _ => action(app, FirmwareTask::Install, install),
    };

    let after = |done: bool| if done { Step::Now } else { Step::Later };
    panel()
        .gap_6()
        .p_6()
        .child(step(
            1,
            "Download",
            if check.cached { Step::Done } else { Step::Now },
            if check.cached {
                format!("Version {latest} is on this computer, checked against RØDE's original.")
            } else {
                format!("Gets version {latest} from RØDE's website (59 MB) and checks that it is genuine.")
            },
            action(app, FirmwareTask::Fetch, fetch),
        ))
        .child(step(
            2,
            "Test run",
            if app.rehearsed { Step::Done } else { after(check.cached) },
            "Does the whole update on a pretend mic inside this computer. Your mic is not touched. \
             You can skip it."
                .into(),
            action(app, FirmwareTask::Rehearse, rehearse),
        ))
        .child(step(
            3,
            "Install",
            if up_to_date { Step::Done } else { after(check.cached) },
            "Writes the new version to the mic, then checks that the mic reports it. If the cable \
             comes out half way, plug it back in and press Install again."
                .into(),
            div()
                .flex()
                .flex_col()
                .gap_3()
                .when(!up_to_date && !check.checks.is_empty(), |s| s.child(checks))
                .child(install),
        ))
        .child(again(cx))
}
