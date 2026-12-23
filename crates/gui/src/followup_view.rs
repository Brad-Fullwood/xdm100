//! The choice above a transcript: everything, or only the sentences to come back to after the call.
use crate::{
    app::MicApp,
    controls::{Look, choices_by_id},
    theme,
    transcript_view::copy_button,
    when,
};
use gpui::{Context, Div, SharedString, div, prelude::*};
use xdm100_core::{
    followup::{FollowUp, Sentence, to_lines},
    recording::RecordingEntry,
};

/// What of the transcript is on screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Shown {
    #[default]
    Everything,
    Promised,
    Asked,
}

impl Shown {
    /// `None` for everything.
    pub fn sentences(self, found: &FollowUp) -> Option<&[Sentence]> {
        match self {
            Self::Everything => None,
            Self::Promised => Some(&found.promised),
            Self::Asked => Some(&found.asked),
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::Everything => "said-all",
            Self::Promised => "said-promised",
            Self::Asked => "said-asked",
        }
    }

    /// Nobody knows who spoke in a recording that is not a call.
    fn label(self, call: bool) -> &'static str {
        match (self, call) {
            (Self::Everything, _) => "Everything",
            (Self::Promised, true) => "You said you would",
            (Self::Promised, false) => "Promises",
            (Self::Asked, true) => "They asked",
            (Self::Asked, false) => "Questions",
        }
    }
}

/// Nothing when the transcript has neither a promise nor a question.
pub fn row(app: &MicApp, entry: &RecordingEntry, cx: &mut Context<MicApp>) -> Option<Div> {
    let reading = &app.reading;
    let found = &reading.follow_up;
    let options: Vec<(String, Shown, SharedString)> = [Shown::Everything, Shown::Promised, Shown::Asked]
        .into_iter()
        .filter_map(|shown| {
            let label = shown.label(found.call);
            let label = match shown.sentences(found) {
                None => label.into(),
                Some([]) => return None,
                Some(some) => format!("{label} ({})", some.len()).into(),
            };
            Some((shown.id().to_owned(), shown, label))
        })
        .collect();
    if options.len() == 1 {
        return None;
    }
    // A name can be anything, and the text is read on another day than today.
    let heading = format!("{}, {}", entry.name, when::date(entry.created_unix));
    let list = |app: &MicApp, heading: &str| {
        let reading = &app.reading;
        to_lines(reading.transcript.as_ref()?, reading.shown.sentences(&reading.follow_up)?, heading)
    };
    // Not when copies leave out every word of the list.
    let copies = list(app, &heading).is_some();
    Some(
        div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(choices_by_id(options, &reading.shown, theme::cream(), cx, |app, shown, cx| {
                app.reading.show(shown);
                cx.notify();
            }))
            .when(copies, |s| {
                s.child(copy_button(app, "said-copy-list", "Copy this list", Look::Quiet, cx, move |app| {
                    list(app, &heading).unwrap_or_default()
                }))
            }),
    )
}
