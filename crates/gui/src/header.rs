//! The strip along the top of every page: is the mic live, is it hearing you, mute, record, pages.
use crate::{
    app::{MicApp, Page},
    controls::{Look, button, duration, icon, lamp, tip, title},
    light::{self, Way},
    theme,
    voice::Pedal,
};
use gpui::{
    Context, Div, FontWeight, Hsla, Role, SharedString, Toggled, canvas, div, prelude::*, px,
};
use xdm100_core::ipc::Request;

struct Status {
    lamp: Hsla,
    lit: bool,
    title: &'static str,
    detail: SharedString,
}

fn status(app: &MicApp) -> Status {
    match &app.state.mic {
        _ if !app.connected => Status {
            lamp: theme::amber(),
            lit: false,
            title: "Starting",
            detail: "Waiting for the XDM-100 background service".into(),
        },
        None => Status {
            lamp: theme::amber(),
            lit: false,
            title: "No mic",
            detail: "Plug the XDM-100 into a USB port".into(),
        },
        Some(mic) if mic.muted => Status {
            lamp: theme::red(),
            lit: true,
            title: "Muted",
            detail: "Nobody can hear you".into(),
        },
        Some(_) => Status {
            lamp: theme::live(),
            lit: true,
            title: "Live",
            detail: "Every app that uses the mic hears you".into(),
        },
    }
}

/// The last few seconds of the mic as light, newest on the left.
fn scope(app: &MicApp, colour: Hsla) -> impl IntoElement {
    let (trail, screen, clock) = (app.output_trail.clone(), app.ribbon.clone(), app.clock());
    let live = app.state.mic.as_ref().is_some_and(|m| !m.muted);
    let way = Way {
        start: 0.0,
        gates: [2.0; 3],
        colours: [Some(light::rgb(colour)); 4],
        effects: false,
        apps: 1,
        live,
        swing: 0.45,
        ground: light::rgb(theme::well()),
    };
    div()
        .id("scope")
        .flex_1()
        .min_w(px(120.))
        .h(px(56.))
        .tooltip(tip("What the mic hears now. Speak normally: the light should swing widely."))
        .child(
            canvas(|_, _, _| (), move |area, (), window, _| {
                light::paint_way(area, 0.5, &way, &trail.borrow(), clock, &screen, window);
            })
            .size_full(),
        )
}

fn page_colour(page: Page) -> Hsla {
    match page {
        Page::Mic => theme::cream(),
        Page::Voice => theme::paint(7),
        Page::Calls => theme::live(),
        Page::Dictation => theme::phones(),
        Page::Mixer => theme::big_bottom(),
        Page::Pads => theme::exciter(),
        Page::Recordings => theme::compressor(),
        Page::Firmware => theme::gate(),
    }
}

fn tab(app: &MicApp, page: Page, cx: &mut Context<MicApp>) -> impl IntoElement {
    let (glyph, label) = match page {
        Page::Mic => ("mic", "Mic"),
        Page::Voice => ("audio-waveform", "Voice"),
        Page::Calls => ("phone", "Calls"),
        Page::Dictation => ("keyboard", "Dictation"),
        Page::Mixer => ("sliders-vertical", "Mixer"),
        Page::Pads => ("layout-grid", "Pads"),
        Page::Recordings => ("audio-lines", "Recordings"),
        Page::Firmware => ("cpu", "Firmware"),
    };
    let on = app.page == page;
    let ink = if on { theme::ink() } else { theme::text() };
    let id = format!("tab-{}", page.name());
    div()
        .id(SharedString::from(id.clone()))
        .debug_selector(move || id)
        .role(Role::Tab)
        .aria_label(label)
        .aria_toggled(if on { Toggled::True } else { Toggled::False })
        .tab_index(0)
        .flex()
        .items_center()
        .gap_2()
        .px_4()
        .h(px(38.))
        .rounded_t_md()
        .cursor_pointer()
        .font_family(theme::LABEL)
        .font_weight(FontWeight::SEMIBOLD)
        .text_size(px(18.))
        .text_color(ink)
        .bg(if on { page_colour(page) } else { gpui::transparent_black() })
        .when(!on, |s| s.hover(|s| s.bg(theme::raised())))
        .focus_visible(|s| s.border_2().border_color(theme::text()))
        .on_click(cx.listener(move |app, _, _, cx| app.open_page(page, cx)))
        .child(icon(glyph, 18., ink))
        .child(label)
}

pub fn render(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    let status = status(app);
    let recorder = &app.state.recorder;
    let record = if recorder.recording {
        button(
            "record",
            Some("square"),
            format!("Stop {}", duration(recorder.elapsed_secs)),
            Look::Lit(theme::red()),
            cx,
            |app, _, _| app.send(Request::RecordStop),
        )
        .tooltip(tip("Stops and saves the recording."))
    } else {
        button("record", Some("circle"), "Record", Look::Quiet, cx, |app, _, _| {
            app.send(Request::RecordStart {
                tracks: app.tracks,
                name: None,
            })
        })
        .tooltip(tip("Records you and anything else in the Recording mix. Find it on the Recordings page."))
    };
    let mute = app.state.mic.as_ref().map(|mic| {
        let muted = mic.muted;
        let (glyph, label, look) = if muted {
            ("mic-off", "Unmute", Look::Lit(theme::red()))
        } else {
            ("mic", "Mute", Look::Quiet)
        };
        button("mute", Some(glyph), label, look, cx, move |app, _, _| {
            app.send(Request::Mute(!muted))
        })
        .tooltip(tip("Mutes the mic itself, so every app goes silent."))
    });
    let mut tabs = div().flex().flex_wrap().gap_1().px_4();
    for page in Page::ALL {
        tabs = tabs.child(tab(app, page, cx));
    }
    div()
        .flex_none()
        .bg(theme::rail())
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_4()
                .px_5()
                .py_3()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .w(px(290.))
                        .child(lamp(status.lit, status.lamp, 20.))
                        .child(
                            div()
                                .child(title(status.title, 30.))
                                .child(div().text_size(px(13.5)).text_color(theme::dim()).child(status.detail)),
                        ),
                )
                // The Mic page shows the same as light.
                .child(if app.page == Page::Mic {
                    div().flex_1().into_any_element()
                } else {
                    scope(app, status.lamp).into_any_element()
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .children(mute)
                        .child(record),
                ),
        )
        .child(tabs)
        .child(div().h(px(4.)).w_full().bg(page_colour(app.page)))
}

/// Anything that went wrong or is easy to forget.
pub fn notices(app: &MicApp, cx: &mut Context<MicApp>) -> Vec<Div> {
    let mut shown = Vec::new();
    let bar = |text: String| {
        div()
            .flex()
            .items_center()
            .gap_3()
            .px_4()
            .py_3()
            .rounded_md()
            .bg(theme::amber())
            .text_color(theme::ink())
            .child(icon("triangle-alert", 20., theme::ink()))
            .child(div().flex_1().min_w_0().child(text))
    };
    if let Some(error) = &app.state.error {
        shown.push(bar(error.clone()));
    }
    let pedals: Vec<_> = Pedal::ALL
        .into_iter()
        .filter(|p| p.is_on(&app.mixer.voice))
        .map(Pedal::label)
        .collect();
    if !pedals.is_empty() {
        let text = format!("Everyone hears you with: {}", pedals.join(", "));
        shown.push(bar(text).child(button(
            "effects-off",
            Some("x"),
            "Turn off voice effects",
            Look::Ink,
            cx,
            |app, _, cx| {
                app.edit_voice(false, cx, |voice| {
                    for pedal in Pedal::ALL {
                        pedal.set_on(voice, false);
                    }
                })
            },
        )));
    }
    if let Some(problem) = &app.problem {
        shown.push(bar(problem.clone()).child(button(
            "dismiss",
            Some("x"),
            "Dismiss",
            Look::Ink,
            cx,
            |app, _, cx| {
                app.problem = None;
                cx.notify();
            },
        )));
    }
    shown
}
