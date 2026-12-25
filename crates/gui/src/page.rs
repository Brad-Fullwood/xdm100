//! How the pages beside Sound use the window: columns that scroll by themselves, or one that scrolls as a whole.
use gpui::{Div, ScrollHandle, Stateful, Window, div, prelude::*, px};
use std::{
    cell::Cell,
    hash::{DefaultHasher, Hash, Hasher},
};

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

/// A window with room for a second row of panels: a large monitor, or half of one.
pub fn tall(window: &Window) -> bool {
    f32::from(window.viewport_size().height) > 1300.0
}

/// Tall, and wide enough for columns under each other as well as beside each other.
pub fn grand(window: &Window) -> bool {
    tall(window) && Width::of(window) == Width::Large
}

/// How much a page was too high for its window the last time it was drawn, so that its faders and pictures give that
/// height up. The words on a page wrap, which only the layout knows: no sum made before it can be right.
#[derive(Default)]
pub struct Fitted {
    pub scroll: ScrollHandle,
    shown: Cell<u64>,
    less: Cell<f32>,
}

impl Fitted {
    /// Where giving up more no longer helps. The page scrolls from there.
    const MOST: f32 = 700.0;

    /// The height to give up. `shown` is everything that changes how high the page is. When it changes, the page is
    /// measured again.
    pub fn less(&self, shown: impl Hash, window: &mut Window) -> f32 {
        let mut hasher = DefaultHasher::new();
        let view = window.viewport_size();
        (shown, f32::from(view.width) as u32, f32::from(view.height) as u32).hash(&mut hasher);
        let shown = hasher.finish();
        let over = f32::from(self.scroll.max_offset().y);
        if self.shown.replace(shown) != shown {
            self.less.set(0.0);
            window.request_animation_frame();
        } else if over > 0.5 && self.less.get() < Self::MOST {
            self.less.set(self.less.get() + over.ceil());
            window.request_animation_frame();
        }
        self.less.get()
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

/// It scrolls once `scrolls` was called on it, after its last child. Without a width it takes the room that is left. What it holds may grow with `filled`.
pub fn column(id: &'static str, width: Option<f32>) -> Stateful<Div> {
    // It reaches into the gap beside it, where its scrollbar stands clear of the cards.
    let gutter = 10.;
    div().id(id).flex().flex_col().gap(px(16.)).h_full().pr(px(gutter)).mr(px(-gutter)).map(|s| match width {
        Some(width) => s.flex_none().w(px(width + gutter)),
        None => s.flex_1().min_w_0(),
    })
}

/// The lower part of a page that is `grand`: what it is about, with a narrow column beside it.
pub fn beside(main: Div, width: f32, side: impl IntoIterator<Item = Div>) -> Div {
    filled(div().flex().gap(px(16.)))
        .child(main.flex_1().min_w_0())
        .child(div().flex().flex_col().flex_none().w(px(width)).gap(px(16.)).children(side))
}

/// As high as the room that is left, and never less than it needs. `flex_1` starts from nothing, which a column that
/// scrolls takes for its height.
pub fn filled(part: Div) -> Div {
    part.flex_none().flex_grow_1()
}
