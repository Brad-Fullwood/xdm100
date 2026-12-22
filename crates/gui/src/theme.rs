//! Colours. The primary accent matches the mic ring light: blue when live, red when muted.
use gpui::{Hsla, rgb};

pub fn background() -> Hsla {
    rgb(0x131518).into()
}
pub fn panel() -> Hsla {
    rgb(0x1b1f24).into()
}
pub fn surface() -> Hsla {
    rgb(0x232830).into()
}
pub fn track() -> Hsla {
    rgb(0x31363c).into()
}
pub fn border() -> Hsla {
    rgb(0x2d333b).into()
}
pub fn text() -> Hsla {
    rgb(0xe9e7e2).into()
}
pub fn dim() -> Hsla {
    rgb(0x9aa1a9).into()
}
pub fn live() -> Hsla {
    rgb(0x4a9bff).into()
}
pub fn muted() -> Hsla {
    rgb(0xf2483d).into()
}
pub fn hot() -> Hsla {
    rgb(0xf0a63a).into()
}
pub fn ok() -> Hsla {
    rgb(0x3fb950).into()
}
pub fn teal() -> Hsla {
    rgb(0x2ec4b6).into()
}

/// UNIFY-style channel & SMART pad accent colours.
pub const CHANNEL_COLOURS: [u32; 10] = [
    0x4a9bff, // Blue (XDM-100)
    0x2ec4b6, // Teal (Extra mic)
    0xa371f7, // Purple (Pads)
    0x3fb950, // Green (System)
    0xf0a63a, // Amber (Game)
    0xf778ba, // Pink (Music)
    0x58a6ff, // Sky (Browser)
    0xff7b72, // Coral (Chat)
    0xd29922, // Gold (Virtual 1)
    0x79c0ff, // Ice (Virtual 2)
];

pub fn channel_colour(index: u8) -> Hsla {
    rgb(CHANNEL_COLOURS[index as usize % CHANNEL_COLOURS.len()]).into()
}
