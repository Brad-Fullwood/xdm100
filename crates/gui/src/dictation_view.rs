//! The Dictation page: speak and have it typed, the words to spell a certain way, and the speech
//! model.
use crate::{app::MicApp, controls::title};
use gpui::{Context, Div, prelude::*};

pub fn render(_: &MicApp, _: &mut Context<MicApp>) -> Div {
    gpui::div().child(title("Dictation", 26.))
}
