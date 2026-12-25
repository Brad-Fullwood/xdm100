//! Fonts and icons built into the program. Licences are in the asset folders.
use gpui::{App, AssetSource, SharedString};
use std::borrow::Cow;

macro_rules! icons {
    ($($name:literal),* $(,)?) => {
        const ICONS: &[(&str, &[u8])] = &[
            $((concat!("icons/", $name, ".svg"), include_bytes!(concat!("../assets/icons/", $name, ".svg")))),*
        ];
    };
}

icons![
    "audio-lines", "check", "circle", "cpu", "download", "flag", "folder-open", "gamepad-2",
    "globe", "headphones", "keyboard-music", "layout-grid", "link", "message-circle", "mic",
    "mic-off", "monitor", "music", "pause", "pencil", "phone", "play", "plus", "power", "radio",
    "refresh-cw", "repeat", "sliders-vertical", "speaker", "square", "trash-2", "triangle-alert", "info",
    "unlink", "upload", "volume-2", "volume-x", "wand", "x", "keyboard", "users", "sparkles", "scissors",
    "search", "copy", "file-text", "clock", "audio-waveform", "undo-2", "redo-2", "captions",
    "chevron-down", "chevron-up", "settings", "lock",
];

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        Ok(ICONS
            .iter()
            .find(|(name, _)| *name == path)
            .map(|(_, bytes)| Cow::Borrowed(*bytes)))
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(ICONS
            .iter()
            .filter(|(name, _)| name.starts_with(path))
            .map(|(name, _)| (*name).into())
            .collect())
    }
}

pub fn load_fonts(cx: &App) -> gpui::Result<()> {
    cx.text_system().add_fonts(vec![
        Cow::Borrowed(include_bytes!("../assets/fonts/Barlow-Regular.ttf")),
        Cow::Borrowed(include_bytes!("../assets/fonts/Barlow-Medium.ttf")),
        Cow::Borrowed(include_bytes!("../assets/fonts/Barlow-SemiBold.ttf")),
        Cow::Borrowed(include_bytes!("../assets/fonts/BarlowCondensed-Medium.ttf")),
        Cow::Borrowed(include_bytes!("../assets/fonts/BarlowCondensed-SemiBold.ttf")),
        Cow::Borrowed(include_bytes!("../assets/fonts/BarlowCondensed-Bold.ttf")),
    ])
}
