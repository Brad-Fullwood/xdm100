//! Window for the RØDE XDM-100's onboard settings.
mod app;
mod controls;
mod theme;
mod workers;

use gpui::{
    App, Bounds, KeyBinding, TitlebarOptions, WindowBounds, WindowOptions, prelude::*, px, size,
};

fn main() {
    gpui_platform::application().run(|cx: &mut App| {
        cx.bind_keys([
            KeyBinding::new("tab", app::Tab, None),
            KeyBinding::new("shift-tab", app::TabBack, None),
        ]);
        let bounds = Bounds::centered(None, size(px(940.), px(860.)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(440.), px(480.))),
            titlebar: Some(TitlebarOptions {
                title: Some("XDM-100".into()),
                ..Default::default()
            }),
            app_id: Some("xdm100".into()),
            ..Default::default()
        };
        cx.open_window(options, |_, cx| cx.new(app::MicApp::new))
            .detach_and_log_err(cx);
        cx.activate(true);
    });
}
