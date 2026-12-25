//! The sentences to come back to after a call: a choice above the transcript, or a list beside it on a large monitor.
use crate::{
    bar::Scrolls,
    Page, app::MicApp,
    controls::{Look, choices_by_id, panel, title},
    header,
    page::{self, Width},
    theme,
    transcript_view::copy_button,
    when,
};
use gpui::{Context, Div, FontWeight, Role, SharedString, Window, div, linear_color_stop, linear_gradient, prelude::*, px};
use xdm100_core::{
    followup::{FollowUp, Sentence, answered, to_lines},
    recording::RecordingEntry,
    transcript::clock,
};

/// What of the transcript is on screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Shown {
    #[default]
    Everything,
    Promised,
    Asked,
    Offered,
}

impl Shown {
    /// `None` for everything.
    pub fn sentences(self, found: &FollowUp) -> Option<&[Sentence]> {
        match self {
            Self::Everything => None,
            Self::Promised => Some(&found.promised),
            Self::Asked => Some(&found.asked),
            Self::Offered => Some(&found.offered),
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::Everything => "said-all",
            Self::Promised => "said-promised",
            Self::Asked => "said-asked",
            Self::Offered => "said-offered",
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
            (Self::Offered, _) => "They said they would",
        }
    }
}

/// How wide the column with these lists is beside a text. On a large monitor the text needs no more than its own width.
pub fn beside_width(window: &Window) -> f32 {
    if header::huge(window) { 1080. } else { 440. }
}

/// Whether there is room for the lists beside the text. The Library has its own column on the right there, so on a
/// window that is wide but low only Calls has it.
fn room(app: &MicApp, window: &Window) -> bool {
    page::grand(window) || (app.page == Page::Calls && Width::of(window) == Width::Large)
}

/// Both lists at once, beside the whole text. Nothing when the transcript has neither a promise nor a question, or when
/// the window has no room for it. True when it is as high as its sentences and leaves the rest of the column free.
pub fn card(app: &MicApp, entry: &RecordingEntry, window: &Window, cx: &mut Context<MicApp>) -> Option<(Div, bool)> {
    let (reading, large) = (&app.reading, header::huge(window));
    let transcript = reading.transcript.as_ref().filter(|_| room(app, window))?;
    let found = &reading.follow_up;
    let kinds = [
        (Shown::Promised, &found.promised, "back-promised"),
        (Shown::Asked, &found.asked, "back-asked"),
        (Shown::Offered, &found.offered, "back-offered"),
    ];
    // Wide enough for the lists beside each other: what is yours to do on the left, what is theirs on the right.
    let (mut rows, mut other) = (0, 0);
    let mut mine = div().flex().flex_col().gap_1();
    let mut theirs = div().flex().flex_col().gap_1();
    for (kind, sentences, id) in kinds.into_iter().filter(|(_, sentences, _)| !sentences.is_empty()) {
        let colour = match kind {
            Shown::Promised => theme::amber(),
            Shown::Offered => theme::live(),
            _ => theme::big_bottom(),
        };
        let mut lines = vec![];
        for (i, sentence) in sentences.iter().enumerate() {
            let to = answered(transcript, sentence);
            let Some(start) = to.as_ref().unwrap_or(sentence).of(transcript).first().map(|w| w.start) else { continue };
            // A sentence that copies leave out whole is not something to come back to.
            let text = sentence.kept(transcript);
            if text.is_empty() {
                continue;
            }
            let said_at = sentence.of(transcript).first().map_or(start, |w| w.start);
            let part = sentence.of(transcript);
            let part = part.first().zip(part.last()).map(|(first, last)| [first.start, last.end]);
            lines.push(
                div()
                    .id((id, i))
                    .debug_selector(move || format!("{id}-{i}"))
                    .role(Role::Button)
                    .tab_index(0)
                    .flex()
                    .flex_none()
                    .gap_3()
                    .px_2()
                    .py(px(5.))
                    .rounded_md()
                    .cursor_pointer()
                    .hover(|s| s.bg(theme::raised()))
                    .border_1()
                    .border_color(gpui::transparent_black())
                    .focus_visible(|s| s.border_color(theme::text()))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if let Some(part) = part {
                            app.reading.go_to(part);
                        }
                        // From what a short promise answers, so that it can be understood.
                        app.play_from(start);
                        cx.notify();
                    }))
                    .child(div().flex_none().w(px(36.)).text_size(px(13.)).text_color(theme::dim()).child(clock(said_at)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(if large { 17. } else { 15.5 }))
                            .child(text)
                            .children(to.map(|to| {
                                div().text_size(px(13.5)).text_color(theme::dim()).child(format!("to: {}", to.kept(transcript)))
                            })),
                    ),
            );
        }
        if !lines.is_empty() {
            let count = lines.len();
            let head = title(format!("{} ({})", kind.label(found.call), lines.len()), 19.);
            if large && kind != Shown::Promised {
                other += count;
                theirs = theirs.child(head.text_color(colour).pt_2()).children(lines);
            } else {
                rows += count;
                mine = mine.child(head.text_color(colour).pt_2()).children(lines);
            }
        }
    }
    if found.promised.is_empty() && found.asked.is_empty() && found.offered.is_empty() {
        return None;
    }
    let lists = div().flex().gap_5().child(mine.flex_1().min_w_0()).when(large, |s| s.child(theirs.flex_1().min_w_0()));
    let (name, on) = (entry.name.clone(), when::date(entry.created_unix));
    let copy = copy_button(app, "back-copy", "Copy", Look::Quiet, cx, move |app| {
        let reading = &app.reading;
        let Some(transcript) = &reading.transcript else { return String::new() };
        let found = &reading.follow_up;
        [(Shown::Promised, &found.promised), (Shown::Asked, &found.asked), (Shown::Offered, &found.offered)]
            .into_iter()
            .filter_map(|(kind, some)| to_lines(transcript, some, &format!("{}, {name}, {on}", kind.label(found.call))))
            .collect::<Vec<_>>()
            .join("\n")
    });
    let head = div().flex().flex_none().items_center().justify_between().child(title("To come back to", 22.)).child(copy);
    // So many sentences in the longer list stand there without scrolling, with what belongs under them.
    let few = ((f32::from(window.viewport_size().height) - 850.) / 45.).max(0.) as usize;
    if rows.max(other) <= few {
        return Some((panel().flex_none().child(head).child(lists.font_weight(FontWeight::NORMAL)), true));
    }
    // The list scrolls inside the height that the column has left. It fades out where more of it follows.
    let scroll = &reading.back;
    let more = scroll.max_offset().y + scroll.offset().y > px(4.);
    let fade = linear_gradient(180., linear_color_stop(theme::panel().opacity(0.), 0.), linear_color_stop(theme::panel(), 1.));
    let area = page::filled(div().relative())
        .min_h(px(200.))
        .child(
            div()
                .id("back-list")
                .absolute()
                .inset_0()
                .child(lists.font_weight(FontWeight::NORMAL))
                .scrolls_with("back-list", scroll),
        )
        .when(more, |s| s.child(div().absolute().left_0().right_0().bottom_0().h(px(56.)).bg(fade)));
    Some((page::filled(panel().child(head).child(area)), false))
}

/// Nothing when the transcript has neither a promise nor a question, or when `card` shows them.
pub fn row(app: &MicApp, entry: &RecordingEntry, window: &Window, cx: &mut Context<MicApp>) -> Option<Div> {
    let reading = &app.reading;
    if room(app, window) && reading.shown == Shown::Everything {
        return None;
    }
    let found = &reading.follow_up;
    let options: Vec<(String, Shown, SharedString)> = [Shown::Everything, Shown::Promised, Shown::Asked, Shown::Offered]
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
