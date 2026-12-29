//! The XDM-100 window. `xdm100-gui pads` opens it on the Pads page.
mod app;
mod aside_view;
mod assets;
mod bar;
mod call_check;
mod calls_view;
mod chart;
mod compare_view;
mod controls;
mod copies;
mod dictation_view;
mod editors;
mod effect_view;
mod find_view;
mod firmware_view;
mod followup_view;
mod header;
mod hero;
mod history;
mod lab;
mod lab_view;
mod landscape;
mod light;
mod material;
mod mic_view;
mod mixer_view;
mod other_mic_view;
mod pads_view;
mod page;
mod recordings_view;
mod said_view;
mod sound_view;
mod studio_view;
mod theme;
mod tune_view;
mod transcript_view;
mod voice;
mod when;
mod workers;

use app::{MicApp, Page};
use gpui::{
    App, Bounds, TitlebarOptions, WindowBounds, WindowOptions, prelude::*, px, size,
};

fn main() {
    let asked = std::env::args().nth(1);
    let page = Page::ALL
        .into_iter()
        .find(|page| asked.as_deref() == Some(page.name()))
        .unwrap_or(Page::Mic);
    let application = gpui_platform::application().with_assets(assets::Assets);
    application.run(move |cx: &mut App| {
        if let Err(e) = assets::load_fonts(cx) {
            eprintln!("built-in fonts did not load, using the system's: {e:#}");
        }
        app::bind_keys(cx);
        let bounds = Bounds::centered(None, size(px(1240.), px(900.)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(760.), px(540.))),
            titlebar: Some(TitlebarOptions {
                title: Some("XDM-100".into()),
                ..Default::default()
            }),
            app_id: Some("xdm100".into()),
            ..Default::default()
        };
        let open = move |window: &mut gpui::Window, cx: &mut App| {
            let app = cx.new(|cx| {
                let mut app = MicApp::new(cx);
                app.open_page(page, cx);
                app
            });
            let closing = app.clone();
            window.on_window_should_close(cx, move |_, cx| {
                // Comparing with the plain mic must not outlive the window.
                closing.update(cx, |app, cx| app.hear_plain(false, cx));
                true
            });
            app
        };
        cx.open_window(options, open).detach_and_log_err(cx);
        cx.activate(true);
    });
}

#[cfg(test)]
mod tests;
