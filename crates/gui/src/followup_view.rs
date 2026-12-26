//! The sentences to come back to after a call: a choice above the transcript, or a list beside it on a large monitor.
use crate::{
    bar::Scrolls,
    Page, app::MicApp,
    controls::{self, Look, choices_by_id, panel, title},
    header,
    page::{self, Width},
    theme,
    transcript_view::copy_button,
    when,
};
use gpui::{Context, Div, FontWeight, Hsla, Role, SharedString, Window, div, linear_color_stop, linear_gradient, prelude::*, px};
use xdm100_core::{
    calls::PastCall,
    followup::{FollowUp, Sentence, answered, to_lines},
    recording::RecordingEntry,
    transcript::clock,
    words::Transcript,
};

/// What of the transcript is on screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Shown {
    #[default]
    Everything,
    Promised,
    Requested,
    Asked,
    Offered,
}

impl Shown {
    /// `None` for everything.
    pub fn sentences(self, found: &FollowUp) -> Option<&[Sentence]> {
        match self {
            Self::Everything => None,
            Self::Promised => Some(&found.promised),
            Self::Requested => Some(&found.requested),
            Self::Asked => Some(&found.asked),
            Self::Offered => Some(&found.offered),
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::Everything => "said-all",
            Self::Promised => "said-promised",
            Self::Requested => "said-requested",
            Self::Asked => "said-asked",
            Self::Offered => "said-offered",
        }
    }

    /// Nobody knows who spoke in a recording that is not a call.
    fn label(self, call: bool) -> &'static str {
        match (self, call) {
            (Self::Everything, _) => "Everything",
            (Self::Promised, true) => "You promised",
            (Self::Promised, false) => "Promises",
            (Self::Requested, true) => "Asked of you",
            (Self::Requested, false) => "Requests",
            (Self::Asked, _) => "Questions",
            (Self::Offered, _) => "They promised",
        }
    }

    fn colour(self) -> Hsla {
        match self {
            Self::Promised => theme::amber(),
            Self::Requested => theme::steady(),
            Self::Offered => theme::live(),
            _ => theme::big_bottom(),
        }
    }
}

const ORDER: [Shown; 4] = [Shown::Promised, Shown::Requested, Shown::Offered, Shown::Asked];

/// Keep the reply as the jump target. The core recogniser returns both sentences, even for a single task.
pub fn follow_up(transcript: &Transcript) -> FollowUp {
    let mut found = xdm100_core::followup::follow_up(transcript);
    let mut accepted = vec![];
    found.promised.retain(|promise| {
        let Some(request) = answered(transcript, promise) else { return true };
        if found.asked.contains(&request) && !promise.kept(transcript).is_empty() {
            found.asked.retain(|s| *s != request);
            found.requested.push(promise.clone());
            accepted.push(request);
            return false;
        }
        if let Some(slot) = found.requested.iter_mut().find(|s| **s == request) {
            if !promise.kept(transcript).is_empty() {
                *slot = promise.clone();
                accepted.push(request);
            }
            return false;
        }
        !accepted.contains(&request)
    });
    found.requested.sort_by_key(|s| (s.said, s.words.start));
    found
}

/// Something to do after a call, kept for the list of all recent calls.
#[derive(Clone, Debug, PartialEq)]
pub struct Open {
    pub kind: Shown,
    pub text: String,
    /// What you said to their request. The text is then theirs and not yours.
    pub answer: Option<String>,
    /// The first and the last moment of the sentence.
    pub part: [f64; 2],
}

/// What is to be done after this call. Questions are left out: most are answered in the call.
pub fn open_ones(transcript: &Transcript) -> Vec<Open> {
    let found = follow_up(transcript);
    if !found.call {
        return vec![];
    }
    let one = |kind: Shown, sentence: &Sentence| {
        let words = sentence.of(transcript);
        let to = answered(transcript, sentence);
        let text = to.as_ref().unwrap_or(sentence).kept(transcript);
        let answer = to.map(|_| sentence.kept(transcript));
        (!sentence.kept(transcript).is_empty() && !text.is_empty())
            .then_some(Open { kind, text, answer, part: [words.first()?.start, words.last()?.end] })
    };
    ORDER.into_iter().take(3)
        .flat_map(|kind| kind.sentences(&found).unwrap_or_default().iter().filter_map(move |s| one(kind, s)))
        .collect()
}

/// Calls, and lines of each, in the list of recent ones.
const CALLS: usize = 4;
const LINES: usize = 5;
/// All lines together, where a few calls leave room for more of each.
const ALL_LINES: usize = 10;

/// Past calls that left something to do, the newest first.
fn left_open(app: &MicApp) -> Vec<(&PastCall, &Vec<Open>)> {
    let open = |call: &PastCall| app.to_do.get(call.recording.as_ref()?).filter(|open| !open.is_empty());
    app.past_calls.iter().filter_map(|call| Some((call, open(call)?))).take(CALLS).collect()
}

/// Whether the list of `recent` takes one row at most, so that something else fits under it.
pub fn short(app: &MicApp, wide: bool) -> bool {
    app.back_hidden || left_open(app).len() <= if wide { 2 } else { 1 }
}

/// What recent calls left to do, for the time between and during calls. `None` when there is nothing.
pub fn recent(app: &MicApp, cx: &mut Context<MicApp>) -> Option<Div> {
    let calls = left_open(app);
    if calls.is_empty() {
        return None;
    }
    if app.back_hidden {
        return Some(div().flex().flex_none().child(
            controls::button("recent-show", Some("chevron-down"), "Show what to come back to", Look::Quiet, cx, |app, _, cx| {
                app.back_hidden = false;
                cx.notify();
            }),
        ));
    }
    let mut n = 0usize;
    let most = (ALL_LINES / calls.len()).max(LINES);
    let cards: Vec<Div> = calls.into_iter().map(|(call, open)| {
        let id = call.started_unix;
        let name = crate::calls_view::name_of(app, call).to_owned();
        let mut line = |open: &Open| {
            let (part, i) = (open.part, n);
            n += 1;
            let label = open.kind.label(true);
            div().id(("recent", i)).debug_selector(move || format!("recent-{i}"))
                .role(Role::Button).tab_index(0).flex().flex_none().gap_3().px_2().py(px(5.)).rounded_md().cursor_pointer()
                .hover(|s| s.bg(theme::raised())).border_1().border_color(gpui::transparent_black())
                .focus_visible(|s| s.border_color(theme::text()))
                // It opens the place in the text and plays nothing: a call may be going on.
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.choose_call(Some(id), cx);
                    app.reading.go_to(part);
                    cx.notify();
                }))
                .child(div().flex_none().w(px(100.)).text_size(px(13.5)).line_height(px(22.)).text_color(open.kind.colour()).child(label))
                .child(div().flex_1().min_w_0().text_size(px(16.)).line_height(px(22.)).child(open.text.clone())
                    .children(open.answer.as_ref().map(|said| div().text_size(px(13.5)).line_height(px(17.)).text_color(theme::dim()).child(format!("{}: {said}", if open.kind == Shown::Offered { "They said" } else { "You said" })))))
        };
        let (theirs, mine): (Vec<_>, Vec<_>) = open.iter().take(most).partition(|open| open.kind == Shown::Offered);
        let split = mine.len() > 1 && theirs.len() == 1;
        let sides = [mine, theirs].into_iter().filter(|side| !side.is_empty())
            .map(|side| {
                let narrow = split && side.len() == 1;
                div().flex().flex_col().flex_1().when(narrow, |s| s.max_w(px(360.)))
                    .min_w(px(300.)).gap_1().children(side.into_iter().map(&mut line))
            }).collect::<Vec<_>>();
        let more = open.len().saturating_sub(most);
        div().flex().flex_col().flex_1().min_w(px(520.)).gap_1()
            .child(div().flex().items_baseline().gap_2().px_2()
                .child(title(name, 19.).min_w_0().truncate())
                .child(div().flex_none().text_size(px(13.5)).text_color(theme::dim()).child(when::date(id))))
            // What is yours to do on the left, and what you wait for on the right.
            .child(div().flex().flex_wrap().items_start().gap_x_6().children(sides))
            .when(more > 0, |s| s.child(div().px_2().text_size(px(13.5)).text_color(theme::dim()).child(format!("{more} more in the call"))))
    }).collect();
    Some(panel().debug_selector(|| "recent-calls".into())
        .child(div().flex().flex_none().items_center().justify_between()
            .child(title("To come back to", 22.))
            .child(controls::button("recent-hide", Some("x"), "Hide", Look::Quiet, cx, |app, _, cx| {
                app.back_hidden = true;
                cx.notify();
            })))
        .child(div().flex().flex_wrap().gap_x_6().gap_y_4().children(cards)))
}

/// How wide the column with these lists is beside a text. On a large monitor the text needs no more than its own width.
pub fn beside_width(window: &Window) -> f32 {
    if header::huge(window) { 1560. } else { 440. }
}

/// Whether there is room for the lists beside the text.
fn room(app: &MicApp, window: &Window) -> bool {
    page::grand(window) || (matches!(app.page, Page::Calls | Page::Recordings) && Width::of(window) == Width::Large)
}

/// Whether the open text has something to come back to.
pub fn any(app: &MicApp) -> bool {
    let found = &app.reading.follow_up;
    app.reading.transcript.is_some() && [&found.promised, &found.requested, &found.asked, &found.offered].iter().any(|some| !some.is_empty())
}

/// Both lists at once, beside the whole text. Nothing when the transcript has neither a promise nor a question, or when
/// the window has no room for it. True when it is as high as its sentences and leaves the rest of the column free.
pub fn card(app: &MicApp, entry: &RecordingEntry, window: &Window, cx: &mut Context<MicApp>) -> Option<(Div, bool)> {
    let (reading, large) = (&app.reading, header::huge(window));
    let transcript = reading.transcript.as_ref().filter(|_| room(app, window))?;
    let found = &reading.follow_up;
    let kinds = ORDER.into_iter().zip(["back-promised", "back-requested", "back-offered", "back-asked"]);
    // Wide enough for the lists beside each other: what is yours to do on the left, what is theirs on the right.
    let (mut rows, mut other) = (0, 0);
    let mut mine = div().flex().flex_col().gap_1();
    let mut theirs = div().flex().flex_col().gap_1();
    for (kind, id) in kinds {
        let sentences = kind.sentences(found).unwrap_or_default();
        let colour = kind.colour();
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
                            // What is to be done comes before "Will do".
                            .map(|s| match &to {
                                None => s.child(text),
                                Some(to) => s.child(to.kept(transcript)).child(
                                    div().text_size(px(13.5)).text_color(theme::dim()).child(format!("{}: {text}", if kind == Shown::Offered { "They said" } else { "You said" })),
                                ),
                            }),
                    ),
            );
        }
        if !lines.is_empty() {
            let count = lines.len();
            let head = title(format!("{} ({})", kind.label(found.call), lines.len()), 19.);
            if large && !matches!(kind, Shown::Promised | Shown::Requested) {
                other += count;
                theirs = theirs.child(head.text_color(colour).pt_2()).children(lines);
            } else {
                rows += count;
                mine = mine.child(head.text_color(colour).pt_2()).children(lines);
            }
        }
    }
    if found.promised.is_empty() && found.requested.is_empty() && found.asked.is_empty() && found.offered.is_empty() {
        return None;
    }
    let lists = div().flex().gap_5().when(rows > 0, |s| s.child(mine.flex_1().min_w_0()))
        .when(other > 0, |s| s.child(theirs.flex_1().min_w_0().when(other == 1 && rows > 1, |s| s.max_w(px(420.)))));
    let (name, on) = (entry.name.clone(), when::date(entry.created_unix));
    let copy = copy_button(app, "back-copy", "Copy", Look::Quiet, cx, move |app| {
        let reading = &app.reading;
        let Some(transcript) = &reading.transcript else { return String::new() };
        let found = &reading.follow_up;
        ORDER.into_iter()
            .filter_map(|kind| to_lines(transcript, kind.sentences(found)?, &format!("{}, {name}, {on}", kind.label(found.call))))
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
pub fn row(app: &MicApp, window: &Window, cx: &mut Context<MicApp>) -> Option<Div> {
    let reading = &app.reading;
    if room(app, window) && reading.shown == Shown::Everything {
        return None;
    }
    let found = &reading.follow_up;
    let options: Vec<(String, Shown, SharedString)> = std::iter::once(Shown::Everything).chain(ORDER)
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
            })),
    )
}

/// Copies the list that is shown. It stands under the text, so that nothing moves when a list is chosen. `None` when
/// copies leave out every word of it.
pub fn copy_list(app: &MicApp, entry: &RecordingEntry, cx: &mut Context<MicApp>) -> Option<gpui::Stateful<Div>> {
    // A name can be anything, and the text is read on another day than today.
    let heading = format!("{}, {}", entry.name, when::date(entry.created_unix));
    let list = |app: &MicApp, heading: &str| {
        let reading = &app.reading;
        to_lines(reading.transcript.as_ref()?, reading.shown.sentences(&reading.follow_up)?, heading)
    };
    list(app, &heading)?;
    Some(copy_button(app, "said-copy-list", "Copy this list", Look::Quiet, cx, move |app| list(app, &heading).unwrap_or_default()))
}
