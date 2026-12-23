//! The band on a call that uses another microphone, and the button that puts it on the XDM-100.
use crate::{
    app::MicApp,
    calls_view::warning,
    controls::{Look, button},
    theme,
};
use gpui::{Context, Div, Global, div, prelude::*, px};
use std::time::{Duration, Instant};
use xdm100_core::{calls::Call, ipc::Request};

/// The service needs about half a second to move a call.
const PATIENCE: Duration = Duration::from_secs(5);

/// The button was pressed in the call that started then.
pub struct Pressed {
    pub call: u64,
    pub at: Instant,
}

impl Global for Pressed {}

/// `None` while the call uses the XDM-100.
pub fn band(call: &Call, cx: &mut Context<MicApp>) -> Option<Div> {
    let Some(mic) = &call.other_mic else {
        // It worked. If the call changes its microphone again, the button starts afresh.
        if cx.has_global::<Pressed>() {
            cx.remove_global::<Pressed>();
        }
        return None;
    };
    let waited = cx.try_global::<Pressed>().filter(|p| p.call == call.started_unix).map(|p| p.at.elapsed());
    let (text, label) = match waited {
        None if mic.is_empty() => ("This call hears another microphone, not the XDM-100.".into(), "Use the XDM-100"),
        None => (format!("This call hears another microphone: {mic}"), "Use the XDM-100"),
        Some(waited) if waited < PATIENCE => ("Putting the call on the XDM-100.".into(), "Use the XDM-100"),
        Some(_) => (format!("That did not work. Choose the XDM-100 as the microphone in the settings of {}.", call.app), "Try again"),
    };
    let (listener, started) = (call.listener, call.started_unix);
    let press = button("call-use-xdm", Some("mic"), label, Look::Lit(theme::amber()), cx, move |app, _, cx| {
        if let Some(id) = listener {
            app.send(Request::RouteListener { id, to: None });
            cx.set_global(Pressed { call: started, at: Instant::now() });
            cx.notify();
        }
    });
    Some(
        div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap_x_4()
            .gap_y_2()
            .px_4()
            .py_3()
            .rounded_md()
            .bg(theme::well())
            .border_2()
            .border_color(theme::amber())
            .text_color(theme::text())
            .child(warning(text).flex_1().min_w(px(240.)))
            .child(press.flex_none()),
    )
}
