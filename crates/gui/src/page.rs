//! How the pages beside Sound use the window: columns that scroll by themselves, or one that scrolls as a whole.
use gpui::{Div, Stateful, Window, div, prelude::*, px};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Width {
    /// Everything under each other.
    Small,
    /// A list, and what is chosen in it with its settings underneath.
    Middle,
    /// The settings stand beside it.
    Large,
}

impl Width {
    pub fn of(window: &Window) -> Self {
        match f32::from(window.viewport_size().width) {
            _ if crate::header::narrow(window) => Self::Small,
            w if w < 1700.0 => Self::Middle,
            _ => Self::Large,
        }
    }
}

/// The page in a small window.
pub fn stack() -> Div {
    div().flex().flex_col().gap(px(10.))
}

/// The columns of a page that fills the window.
pub fn columns() -> Div {
    div().flex().size_full().min_h_0().gap(px(16.))
}

/// Without a width it takes the room that is left. What it holds may grow with `filled`.
pub fn column(id: &'static str, width: Option<f32>) -> Stateful<Div> {
    div().id(id).flex().flex_col().gap(px(16.)).h_full().overflow_y_scroll().map(|s| match width {
        Some(width) => s.flex_none().w(px(width)),
        None => s.flex_1().min_w_0(),
    })
}

/// As high as the room that is left, and never less than it needs. `flex_1` starts from nothing, which a column that
/// scrolls takes for its height.
pub fn filled(part: Div) -> Div {
    part.flex_none().flex_grow_1()
}
