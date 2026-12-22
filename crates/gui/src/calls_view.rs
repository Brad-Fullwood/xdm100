//! The Calls page: who is talking in the call going on now, what the app does when a call starts, and
//! past calls.
use crate::{app::MicApp, controls::title};
use gpui::{Context, Div, prelude::*};

pub fn render(_: &MicApp, _: &mut Context<MicApp>) -> Div {
    gpui::div().child(title("Calls", 26.))
}
