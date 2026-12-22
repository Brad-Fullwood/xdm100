//! Colours. The accent is the ring light on the mic: blue when live, red when muted.
use gpui::{Hsla, rgb};

pub fn background() -> Hsla {
    rgb(0x15171a).into()
}
pub fn panel() -> Hsla {
    rgb(0x1d2024).into()
}
pub fn track() -> Hsla {
    rgb(0x31363c).into()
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
