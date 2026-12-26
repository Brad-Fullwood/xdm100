//! What the search box of the Library finds in the words of all recordings.
use crate::{
    app::{MicApp, Page},
    controls::note,
    recordings_view::{Kind, of_kind},
    theme,
    transcript_view::layered,
    when,
};
use gpui::{
    AnyElement, Context, Div, FontWeight, HighlightStyle, Role, ScrollAnchor, ScrollHandle, StrikethroughStyle, StyledText,
    Task, Window, div, prelude::*, px,
};
use std::{ops::Range, path::PathBuf, time::Duration};
use xdm100_core::{
    ipc::Request,
    said::{Found, Hit, Query, Sentence},
    transcript::clock,
    words::Who,
};

/// Typing has stopped when no letter came for this long.
pub const PAUSE: Duration = Duration::from_millis(250);
/// Fewer letters than this are in nearly every sentence.
const LETTERS: usize = 3;
/// The found words stand within this many letters of the start of a row, or its two lines could end before them.
const BEFORE: usize = 26;

pub struct Finding {
    asked: Option<Query>,
    /// The last answer. It stays until the next one is there, so that the list does not blink while typing.
    found: Option<Found>,
    pause: Option<Task<()>>,
    /// The sentence that was opened last, by its recording and time.
    opened: Option<(PathBuf, f64)>,
    /// The page in a small window, where the text is far above the list, and the place of the text in it.
    pub page: ScrollHandle,
    /// Return to the opened call even when the history is far below it.
    pub calls: ScrollHandle,
    pub call_history: ScrollHandle,
    pub text: ScrollAnchor,
}

impl Finding {
    pub fn new() -> Self {
        let page = ScrollHandle::new();
        Self { asked: None, found: None, pause: None, opened: None, text: ScrollAnchor::for_handle(page.clone()), page, calls: ScrollHandle::new(), call_history: ScrollHandle::new() }
    }
}

/// Whether these are letters enough to look for.
pub fn enough(typed: &str) -> bool {
    typed.chars().filter(|c| c.is_alphanumeric()).count() >= LETTERS
}

impl MicApp {
    fn looks_for_said(&self) -> bool {
        enough(&self.library_search)
    }

    /// The text in the box has changed.
    pub(crate) fn look_for_said(&mut self, cx: &mut Context<Self>) {
        if !self.looks_for_said() {
            return self.ask_said();
        }
        self.finding.pause = Some(cx.spawn(async |this, cx| {
            cx.background_executor().timer(PAUSE).await;
            let _ = this.update(cx, |app, _| app.ask_said());
        }));
    }

    /// Ask at once, also again: a recording or its text may be new.
    pub(crate) fn ask_said(&mut self) {
        self.finding.pause = None;
        if !self.looks_for_said() {
            (self.finding.asked, self.finding.found) = (None, None);
            return;
        }
        let within = self.recordings.iter().filter(|entry| of_kind(self, entry)).map(|entry| entry.dir.clone()).collect();
        let query = Query { words: self.library_search.trim().to_owned(), within };
        if self.finding.found.as_ref().is_some_and(|found| found.query.within != query.within) {
            self.finding.found = None;
        }
        self.finding.opened.take_if(|(dir, _)| !query.within.contains(dir));
        self.finding.asked = Some(query.clone());
        self.send(Request::FindSaid(query));
    }

    pub(crate) fn receive_said(&mut self, found: Found) {
        if self.finding.asked.as_ref() == Some(&found.query) {
            self.finding.found = Some(found);
        }
    }

    /// A transcript came in. It can be the first of that recording.
    pub(crate) fn text_is_there(&mut self, dir: &PathBuf) {
        if self.finding.found.as_ref().is_some_and(|found| found.no_text.contains(dir)) {
            self.ask_said();
        }
    }

    /// Open the recording at this sentence and play from there.
    pub(crate) fn open_said(&mut self, dir: PathBuf, sentence: &Sentence, window: &mut Window, cx: &mut Context<Self>) {
        self.list_open = false;
        if self.selected_recording.as_ref() != Some(&dir) {
            self.select_recording(Some(dir.clone()), cx);
        }
        if self.lab.live {
            self.go_live(false, cx);
        }
        if self.page != Page::Recordings {
            self.open_page(Page::Recordings, cx);
        }
        self.finding.opened = Some((dir, sentence.start));
        self.reading.go_to([sentence.start, sentence.end]);
        // Playback jumps over what was left out, and a recording that is being made would hear it.
        // In a call the others would hear it through the microphone, and nobody asked for sound.
        if !sentence.left_out() && !self.state.recorder.recording && self.call.is_none() {
            self.play_from(sentence.start);
        }
        if crate::header::narrow(window) {
            self.finding.text.scroll_to(window, cx);
            // That goes to where the text was drawn last. In another recording it moves, so go again once that is drawn.
            let text = self.finding.text.clone();
            window.on_next_frame(move |window, cx| {
                text.scroll_to(window, cx);
                window.on_next_frame(|window, _| window.refresh());
            });
        }
        cx.notify();
    }
}

fn counted(kind: Kind, n: usize) -> String {
    let one = if kind == Kind::Calls { "call" } else { "recording" };
    if n == 1 { format!("1 {one}") } else { format!("{n} {one}s") }
}

/// The list under the names. `None` when only names are looked for.
pub fn render(app: &MicApp, names: bool, cx: &mut Context<MicApp>) -> Option<Div> {
    app.finding.asked.as_ref().or(app.finding.found.as_ref().map(|found| &found.query))?;
    let kind = app.library_kind;
    let list = div().flex().flex_col().flex_none().gap_1().when(names, |s| s.mt_1().pt_3().border_t_1().border_color(theme::line()));
    let Some(found) = &app.finding.found else {
        return Some(list.child(small("Looking in what was said")));
    };
    let count = found.places.len() + found.others;
    let head = match count {
        0 if names => "Nobody said this.".into(),
        0 => format!("No {} has this in its name or its text.", if kind == Kind::Calls { "call" } else { "recording" }),
        n => format!("Said in {}", counted(kind, n)),
    };
    let head = div()
        .debug_selector(|| "said-in".into())
        .px_2()
        .when(count == 0, |s| s.text_color(theme::dim()))
        .when(count > 0, |s| s.font_weight(FontWeight::SEMIBOLD))
        .child(head);
    let mut list = list.child(head);
    let mut row = 0;
    for place in &found.places {
        // It may just have been deleted.
        let Some(entry) = app.recordings.iter().find(|entry| entry.dir == place.dir) else { continue };
        list = list.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .px_2()
                .pt_2()
                .text_size(px(13.))
                .text_color(theme::dim())
                .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).child(entry.name.clone()))
                .child(div().flex_none().child(when::short_date(entry.created_unix))),
        );
        for hit in &place.hits {
            list = list.child(line(app, row, place.dir.clone(), hit, cx));
            row += 1;
        }
        if place.more > 0 {
            list = list.child(small(format!("{} more in this one. Open it to find them all.", place.more)));
        }
    }
    let without = found.no_text.len();
    Some(
        list.when(found.others > 0, |s| {
            s.child(small(format!("The newest {} are shown. Type more words to see fewer.", found.places.len())).pt_2())
        })
        .when(without > 0, |s| {
            let have = if without == 1 { "has" } else { "have" };
            s.child(small(format!("{} {have} no text yet.", counted(kind, without))).debug_selector(|| "no-text".into()).pt_2())
        }),
    )
}

fn small(text: impl Into<gpui::SharedString>) -> Div {
    note(text).text_size(px(13.)).line_height(px(18.)).px_2()
}

/// Who said it, and the words with what was found.
pub fn words(hit: &Hit) -> StyledText {
    let sentence = &hit.sentence;
    let who = sentence.who.map(|who| match who {
        Who::You => ("You ", theme::amber()),
        Who::Them => ("Them ", theme::big_bottom()),
    });
    let (lead, colour) = who.unwrap_or(("", theme::text()));
    let (text, from) = excerpt(&sentence.text, hit.marks.first().map_or(0, |mark| mark.start));
    let before = lead.len() + text.len() - (sentence.text.len() - from);
    let moved = |part: &Range<usize>| (part.end > from).then(|| before + part.start.max(from) - from..before + part.end - from);
    let bold = HighlightStyle { color: Some(colour), font_weight: Some(FontWeight::SEMIBOLD), ..Default::default() };
    let crossed = HighlightStyle {
        color: Some(theme::dim()),
        strikethrough: Some(StrikethroughStyle { thickness: px(1.5), color: Some(theme::red()) }),
        ..Default::default()
    };
    let marked = HighlightStyle { color: Some(theme::amber()), font_weight: Some(FontWeight::SEMIBOLD), ..Default::default() };
    let mut marks = vec![];
    if !lead.is_empty() {
        marks.push((0..lead.len(), bold));
    }
    marks.extend(sentence.cut.iter().filter_map(moved).map(|part| (part, crossed)));
    marks.extend(hit.marks.iter().filter_map(moved).map(|part| (part, marked)));
    StyledText::new(format!("{lead}{text}")).with_highlights(layered(&marks))
}

/// One sentence: when, who, and the words.
fn line(app: &MicApp, index: usize, dir: PathBuf, hit: &Hit, cx: &mut Context<MicApp>) -> AnyElement {
    let sentence = hit.sentence.clone();
    let open = app.finding.opened.as_ref().is_some_and(|(at, start)| *at == dir && *start == sentence.start)
        && app.selected_recording.as_ref() == Some(&dir);
    div()
        .id(("found", index))
        .debug_selector(move || format!("found-{index}"))
        .role(Role::ListItem)
        .tab_index(0)
        .w_full()
        .flex()
        .flex_none()
        .gap_2()
        .px_2()
        .py_1()
        .rounded_md()
        .cursor_pointer()
        .when(open, |s| s.bg(theme::raised()))
        .hover(|s| s.bg(theme::raised()))
        .focus_visible(|s| s.border_2().border_color(theme::text()))
        .text_size(px(14.))
        .line_height(px(19.))
        .child(div().flex_none().min_w(px(32.)).text_size(px(13.)).text_color(theme::dim()).child(clock(sentence.start)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .line_clamp(2)
                .text_ellipsis()
                .child(words(hit)),
        )
        .on_click(cx.listener(move |app, _, window, cx| app.open_said(dir.clone(), &sentence, window, cx)))
        .into_any_element()
}

/// The sentence from a few words before `mark`, and where in it that is.
fn excerpt(text: &str, mark: usize) -> (String, usize) {
    if text[..mark].chars().count() <= BEFORE {
        return (text.to_owned(), 0);
    }
    let near = text[..mark].char_indices().rev().nth(BEFORE - 1).map_or(0, |(at, _)| at);
    let from = text[near..mark].find(' ').map_or(mark, |at| near + at + 1);
    (format!("… {}", &text[from..]), from)
}

#[test]
fn a_long_sentence_starts_near_the_found_word() {
    let text = "Two of them lost the connection near the loading bay, so I have asked for another access point.";
    let mark = text.find("access").unwrap();
    let (short, from) = excerpt(text, mark);
    assert_eq!(short, "… I have asked for another access point.");
    assert!(text[from..].starts_with("I have"));
    assert_eq!(excerpt(text, 4), (text.to_owned(), 0));
    let long = "é".repeat(80) + " word";
    assert_eq!(excerpt(&long, long.len() - 4).0, "… word");
}
