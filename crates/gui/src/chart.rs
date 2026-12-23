//! The frame round every picture with a scale: what the colours mean over it, numbers beside it, and never on it.
use crate::theme;
use gpui::{AnyElement, Div, Hsla, SharedString, div, prelude::*, px, relative};
use xdm100_core::studio::EQ_FREQ;

/// Numbers along an edge, each at a part of its length from the left or the bottom.
pub type Marks = Vec<(f32, SharedString)>;

/// One picture of the frame. Those over each other share the scale below.
#[derive(Default)]
pub struct Row {
    pub left: Marks,
    pub right: Marks,
    /// The colours of the two scales, where each belongs to a line of its own.
    pub tints: [Option<Hsla>; 2],
    /// `None` takes the room that is left.
    pub height: Option<f32>,
    pub plot: Option<AnyElement>,
}

pub struct Frame {
    /// Colours and what they stand for. None in a small window.
    pub keys: Vec<(Hsla, SharedString)>,
    /// Said over the right corner.
    pub corner: Option<SharedString>,
    pub rows: Vec<Row>,
    pub below: Marks,
}

const LEFT: f32 = 46.0;

fn words(text: SharedString, colour: Hsla) -> Div {
    div().text_size(px(12.)).line_height(px(14.)).whitespace_nowrap().text_color(colour).child(text)
}

pub fn key(colour: Hsla, text: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .child(div().w(px(14.)).h(px(7.)).rounded_sm().bg(colour))
        .child(words(text.into(), theme::text()).text_size(px(13.)))
}

/// A pitch, written the same way everywhere.
pub fn pitch(freq: f64) -> SharedString {
    if freq < 1000. { format!("{freq:.0} Hz") } else { format!("{:.0} kHz", freq / 1000.) }.into()
}

pub const PITCHES: [f64; 8] = [50., 100., 200., 500., 1000., 2000., 5000., 10_000.];

pub fn pitches() -> Marks {
    PITCHES.map(|freq| (EQ_FREQ.position(freq) as f32, pitch(freq))).into()
}

impl Frame {
    pub fn build(self) -> Div {
        let right = if self.rows.iter().any(|r| !r.right.is_empty()) { LEFT } else { 16.0 };
        let head = !self.keys.is_empty() || self.corner.is_some();
        let gutter = |marks: Marks, tint: Option<Hsla>, wide: f32, at_left: bool| {
            div().relative().flex_none().w(px(wide)).children(marks.into_iter().map(|(up, text)| {
                words(text, tint.unwrap_or(theme::dim()))
                    .absolute()
                    .top(relative(1.0 - up))
                    .mt(px(-7.))
                    .map(|s| if at_left { s.right(px(7.)) } else { s.left(px(7.)) })
            }))
        };
        div()
            .flex()
            .flex_col()
            .rounded_md()
            .bg(theme::well())
            .border_2()
            .border_color(theme::ink())
            .map(|s| {
                if head {
                    s.child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap_3()
                            .h(px(30.))
                            .pl(px(LEFT))
                            .pr(px(16.))
                            .children(self.keys.into_iter().map(|(colour, text)| key(colour, text)))
                            .child(div().flex_1())
                            .children(self.corner.map(|text| words(text, theme::dim()).text_size(px(13.)))),
                    )
                } else {
                    s.pt(px(10.))
                }
            })
            .children(self.rows.into_iter().enumerate().map(|(i, row)| {
                div()
                    .flex()
                    .when(i > 0, |s| s.mt(px(10.)))
                    .map(|s| match row.height {
                        Some(height) => s.flex_none().h(px(height)),
                        None => s.flex_1().min_h_0(),
                    })
                    .child(gutter(row.left, row.tints[0], LEFT, true))
                    .child(div().relative().flex_1().min_w_0().h_full().children(row.plot))
                    .child(gutter(row.right, row.tints[1], right, false))
            }))
            .child(
                div().relative().flex_none().h(px(24.)).ml(px(LEFT)).mr(px(right)).children(self.below.into_iter().map(|(at, text)| {
                    let mark = words(text, theme::dim()).absolute().top(px(5.));
                    // The outermost stay inside the frame.
                    if at < 0.01 {
                        mark.left_0()
                    } else if at > 0.99 {
                        mark.right_0()
                    } else {
                        mark.left(relative(at)).ml(px(-30.)).w(px(60.)).text_center()
                    }
                })),
            )
    }
}
