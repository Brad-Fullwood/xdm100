//! The transcript of the open recording: read along while it plays, search, and choose words that
//! copies leave out.
use crate::{
    app::{InputField, MicApp, Page},
    controls::{
        Look, button, duration, icon, menu, note, on_rack, tip, title, toggle,
    },
    followup_view::{self, Shown},
    header,
    page::{Width, filled},
    theme,
};
use gpui::{
    ClipboardItem, Context, Div, FontWeight, HighlightStyle, Hsla, ListAlignment, ListOffset,
    ListState, MouseButton, MouseMoveEvent, Pixels, Point, ScrollHandle, SharedString, StrikethroughStyle,
    StyledText, TextLayout, Window, div, list, prelude::*, px, relative,
};
use std::{
    cell::Cell,
    ops::Range,
    path::PathBuf,
    rc::Rc,
    time::{Duration, Instant},
};
use xdm100_core::{
    followup::{FollowUp, Sentence, answered, follow_up},
    ipc::Request,
    recording::RecordingEntry,
    transcript::{clock, cut_at, is_cut, kept, leave_out},
    words::{Model, TextFormat, Transcript, Who, Word},
};

/// How often the marked word moves on while it plays.
const TICK: Duration = Duration::from_millis(50);
/// The service may still report the old place this long after a jump.
const JUMP: Duration = Duration::from_millis(600);
/// After the user scrolls, the text stays put for this long.
const HANDS_OFF: Duration = Duration::from_secs(5);
const HEIGHT: f32 = 380.;

/// A row of the text and a word in it.
type Place = (usize, usize);

/// A paragraph, or one sentence of it when only some are shown.
struct Row {
    from: Sentence,
    text: SharedString,
    /// Where each word is in `text`.
    words: Vec<Range<usize>>,
    /// What this short promise answers. It stands in `text` after the words, so that the search finds it too.
    answers: Option<Sentence>,
}

impl Row {
    fn new(transcript: &Transcript, from: Sentence) -> Self {
        let said = from.of(transcript);
        let mut at = 0;
        let words = said.iter().map(|word| {
            let range = at..at + word.text.len();
            at = range.end + 1;
            range
        });
        let words = words.collect();
        Self { words, text: said.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ").into(), from, answers: None }
    }

    fn with_answered(mut self, transcript: &Transcript) -> Self {
        self.answers = answered(transcript, &self.from);
        if let Some(to) = &self.answers {
            self.text = format!("{}  to: {}", self.text, to.kept(transcript)).into();
        }
        self
    }
}

/// The text in lower case, and for each of its bytes the letter of the text it came from. A few letters change their
/// length in lower case, so a place in the one is not the same place in the other, and a mark that does not begin at
/// a letter makes GPUI panic. `str::to_lowercase` gives no places.
fn lowered(text: &str) -> (String, Vec<Range<usize>>) {
    let (mut lower, mut places) = (String::with_capacity(text.len()), Vec::with_capacity(text.len()));
    for (at, letter) in text.char_indices() {
        let before = lower.len();
        lower.extend(letter.to_lowercase());
        places.resize(places.len() + lower.len() - before, at..at + letter.len_utf8());
    }
    (lower, places)
}

pub struct Reading {
    dir: Option<PathBuf>,
    /// Whether the service has said if there is a transcript.
    known: bool,
    pub transcript: Option<Transcript>,
    pub follow_up: FollowUp,
    pub shown: Shown,
    /// Where the lists beside the text are scrolled to.
    pub(crate) back: ScrollHandle,
    /// A named service or custom mix explicitly chosen for this recording, even if it is the default for music.
    pub(crate) export_chosen: bool,
    pub(crate) export_open: bool,
    rows: Vec<Row>,
    /// How high the whole text would be, about.
    height: f32,
    /// Where the whole text was scrolled to, while only some of it is shown.
    place: ListOffset,
    list: ListState,
    scrolled: Rc<Cell<Option<Instant>>>,
    pub search: String,
    hits: Vec<(usize, Range<usize>)>,
    hit: usize,
    pub(crate) chosen: Option<(Place, Place)>,
    /// The word under a pressed mouse button.
    pressed: Option<Place>,
    undo: Vec<Vec<[f64; 2]>>,
    pauses: Vec<[f64; 2]>,
    fillers: Vec<[f64; 2]>,
    pub as_edited: bool,
    /// Where playback was, and when.
    at: Option<(f64, Instant)>,
    jumped: Option<Instant>,
    /// Where to begin once the file plays. Opening a long one takes the service a while, and a jump before that is lost.
    start: Option<f64>,
    ticking: bool,
    row_now: Option<usize>,
    /// The first and the last moment of a sentence to show, once the text is there.
    wanted: Option<[f64; 2]>,
    pub saving: Option<PathBuf>,
    pub saved: Option<Result<PathBuf, String>>,
}

impl Reading {
    /// It is known that this recording has no words to show.
    pub(crate) fn is_bare(&self) -> bool {
        self.known && (self.transcript.is_none() || self.rows.is_empty())
    }

    pub fn new() -> Self {
        let list = ListState::new(0, ListAlignment::Top, px(200.));
        let scrolled = Rc::new(Cell::new(None));
        let seen = scrolled.clone();
        list.set_scroll_handler(move |_, _, _| seen.set(Some(Instant::now())));
        Self {
            dir: None,
            known: false,
            transcript: None,
            follow_up: FollowUp::default(),
            shown: Shown::Everything,
            back: ScrollHandle::new(),
            export_chosen: false,
            export_open: false,
            rows: vec![],
            height: 0.,
            place: ListOffset::default(),
            list,
            scrolled,
            search: String::new(),
            hits: vec![],
            hit: 0,
            chosen: None,
            pressed: None,
            undo: vec![],
            pauses: vec![],
            fillers: vec![],
            as_edited: true,
            at: None,
            jumped: None,
            start: None,
            ticking: false,
            row_now: None,
            wanted: None,
            saving: None,
            saved: None,
        }
    }

    pub fn cuts(&self) -> &[[f64; 2]] {
        self.transcript.as_ref().map_or(&[], |t| &t.cuts)
    }

    fn word(&self, (row, word): Place) -> Option<&Word> {
        self.words_of(row)?.get(word)
    }

    fn words_of(&self, row: usize) -> Option<&[Word]> {
        Some(self.rows.get(row)?.from.of(self.transcript.as_ref()?))
    }

    /// Only what is on screen changes: the transcript, its cuts and the undo stay.
    pub fn show(&mut self, shown: Shown) {
        let Some(transcript) = &self.transcript else { return };
        if self.rows.is_empty() {
            self.place = ListOffset::default();
        } else if self.shown == Shown::Everything {
            self.place = self.list.logical_scroll_top();
        }
        let whole = || transcript.said.iter().enumerate().map(|(said, s)| Sentence { said, words: 0..s.words.len() }).collect();
        let parts = shown.sentences(&self.follow_up).map_or_else(whole, <[_]>::to_vec);
        self.rows = parts.into_iter().map(|from| Row::new(transcript, from)).collect();
        if matches!(shown, Shown::Promised | Shown::Offered) {
            self.rows = std::mem::take(&mut self.rows).into_iter().map(|row| row.with_answered(transcript)).collect();
        }
        self.shown = shown;
        self.list.reset(self.rows.len());
        self.list.scroll_to(if shown == Shown::Everything { self.place } else { ListOffset::default() });
        self.chosen = None;
        self.pressed = None;
        self.row_now = None;
        self.find();
    }

    /// The chosen words, row by row.
    fn chosen_words(&self) -> Vec<&[Word]> {
        let Some((from, to)) = self.chosen else { return vec![] };
        (from.0..=to.0)
            .filter_map(|row| {
                let words = self.words_of(row)?;
                let first = if row == from.0 { from.1 } else { 0 };
                let last = if row == to.0 { to.1 + 1 } else { words.len() };
                words.get(first..last)
            })
            .collect()
    }

    fn count_edits(&mut self) {
        self.pauses = self.transcript.as_ref().map(Transcript::long_pauses).unwrap_or_default();
        self.fillers = self.transcript.as_ref().map(Transcript::fillers).unwrap_or_default();
    }

    pub fn find(&mut self) {
        let wanted = self.search.trim().to_lowercase();
        self.hit = 0;
        self.hits.clear();
        if wanted.is_empty() {
            return;
        }
        for (i, row) in self.rows.iter().enumerate() {
            let (text, places) = lowered(&row.text);
            self.hits.extend(text.match_indices(&wanted).map(|(at, s)| (i, places[at].start..places[at + s.len() - 1].end)));
        }
        self.show_hit();
    }

    fn show_hit(&self) {
        if let Some((row, _)) = self.hits.get(self.hit) {
            self.scrolled.set(Some(Instant::now()));
            self.list.scroll_to(ListOffset { item_ix: row.saturating_sub(1), offset_in_item: px(0.) });
        }
    }

    /// Show the words from one moment to another and choose them, now or when the text is there.
    pub fn go_to(&mut self, part: [f64; 2]) {
        self.wanted = Some(part);
        self.show_wanted();
    }

    fn show_wanted(&mut self) {
        if self.rows.is_empty() {
            return;
        }
        let Some([start, end]) = self.wanted.take() else { return };
        if self.shown != Shown::Everything {
            self.show(Shown::Everything);
        }
        let same = |a: f64, b: f64| (a - b).abs() < 1e-3;
        // Two people can talk at the same time, so the row is the one that has both ends.
        let found = (0..self.rows.len()).find_map(|row| {
            let words = self.words_of(row)?;
            let first = words.iter().position(|w| same(w.start, start))?;
            let last = words.iter().rposition(|w| same(w.end, end))?;
            (first <= last).then_some(((row, first), (row, last)))
        });
        if let Some((from, to)) = found {
            self.chosen = Some((from, to));
            self.scrolled.set(Some(Instant::now()));
            self.list.scroll_to(ListOffset { item_ix: from.0.saturating_sub(1), offset_in_item: px(0.) });
        }
    }

    /// The hit on screen and how many there are.
    pub fn place_in_hits(&self) -> (usize, usize) {
        (self.hit, self.hits.len())
    }

    pub fn next_hit(&mut self, back: bool) {
        let count = self.hits.len();
        if count > 0 {
            self.hit = (self.hit + if back { count - 1 } else { 1 }) % count;
            self.show_hit();
        }
    }
}

impl MicApp {
    /// Ask for the transcript of the open recording.
    pub(crate) fn open_transcript(&mut self) {
        let dir = self.selected_recording.clone();
        if self.reading.dir != dir {
            let as_edited = self.reading.as_edited;
            self.reading = Reading { dir: dir.clone(), as_edited, ticking: self.reading.ticking, ..Reading::new() };
        }
        if let Some(dir) = dir {
            self.send(Request::GetTranscript(dir));
        }
    }

    pub(crate) fn receive_transcript(&mut self, dir: PathBuf, transcript: Option<Transcript>) {
        let reading = &mut self.reading;
        if reading.dir.as_ref() != Some(&dir) {
            return;
        }
        reading.known = true;
        let same = transcript.as_ref().map(|t| &t.said) == reading.transcript.as_ref().map(|t| &t.said);
        reading.transcript = transcript;
        if !same {
            reading.follow_up = reading.transcript.as_ref().map(follow_up).unwrap_or_default();
            reading.rows.clear();
            reading.undo.clear();
            reading.show(Shown::Everything);
            // A guess on the high side: a list knows its height after it is drawn.
            reading.height = 24. + reading.rows.iter().map(|r| 12. + 24. * r.text.len().div_ceil(95) as f32).sum::<f32>();
        }
        reading.count_edits();
        reading.show_wanted();
    }

    fn set_cuts(&mut self, cuts: Vec<[f64; 2]>, cx: &mut Context<Self>) {
        let old = self.reading.cuts().to_vec();
        self.reading.undo.push(old);
        self.apply_cuts(cuts, cx);
    }

    fn apply_cuts(&mut self, cuts: Vec<[f64; 2]>, cx: &mut Context<Self>) {
        if let (Some(dir), Some(transcript)) = (&self.reading.dir, &mut self.reading.transcript) {
            transcript.cuts = cuts.clone();
            let request = Request::SetCuts { dir: dir.clone(), cuts };
            self.reading.count_edits();
            self.send(request);
        }
        cx.notify();
    }

    fn leave_out(&mut self, parts: &[[f64; 2]], cx: &mut Context<Self>) {
        self.set_cuts(leave_out(self.reading.cuts(), parts), cx);
    }

    /// Bring back every cut that touches a moment in one of these parts.
    fn bring_back(&mut self, times: &[f64], cx: &mut Context<Self>) {
        let mut cuts = self.reading.cuts().to_vec();
        cuts.retain(|cut| !times.iter().any(|&t| cut_at(&[*cut], t).is_some()));
        self.set_cuts(cuts, cx);
    }

    /// Where playback of the open recording is now, in seconds.
    fn play_position(&self) -> Option<f64> {
        let playing = self.state.recorder.playing.as_deref()?;
        let entry = self.recording()?;
        let (at, when) = self.reading.at?;
        (entry.mix_file.to_string_lossy() == playing)
            .then(|| (at + when.elapsed().as_secs_f64()).min(entry.duration_secs))
    }

    fn jump(&mut self, seconds: f64) {
        self.reading.at = Some((seconds, Instant::now()));
        self.reading.jumped = Some(Instant::now());
        self.send(Request::SeekRecording(seconds));
    }

    pub(crate) fn play_from(&mut self, seconds: f64) {
        // A recording that is being made would hear it.
        if self.play_position().is_none() && self.state.recorder.recording {
            return;
        }
        if self.play_position().is_none()
            && let Some(entry) = self.recording()
        {
            let file = entry.mix_file.clone();
            self.reading.start = Some(seconds);
            self.send(Request::PlayRecording(Some(file)));
        } else {
            self.jump(seconds);
        }
    }

    /// The service said where playback is.
    pub(crate) fn hear_position(&mut self, cx: &mut Context<Self>) {
        let recorder = &self.state.recorder;
        let playing = recorder.playing.is_some();
        if self.reading.jumped.is_none_or(|t| t.elapsed() > JUMP) {
            self.reading.at = playing.then(|| (recorder.play_position_secs, Instant::now()));
        }
        if self.play_position().is_some()
            && let Some(start) = self.reading.start.take()
        {
            self.jump(start);
        }
        if playing && !self.reading.ticking {
            self.reading.ticking = true;
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(TICK).await;
                    if !this.update(cx, |app, cx| app.follow(cx)).unwrap_or(false) {
                        break;
                    }
                }
            })
            .detach();
        }
    }

    /// Mark the word being heard, and jump over what the edit leaves out. False when nothing plays.
    pub(crate) fn follow(&mut self, cx: &mut Context<Self>) -> bool {
        if self.state.recorder.playing.is_none() {
            self.reading.ticking = false;
            return false;
        }
        let (Some(at), Some(transcript)) = (self.play_position(), &self.reading.transcript) else {
            return true;
        };
        let start = |row: &Row| row.from.of(transcript).first().map_or(0., |w| w.start);
        let row = self.reading.rows.partition_point(|r| start(r) <= at).checked_sub(1);
        if row != self.reading.row_now {
            self.reading.row_now = row;
            if let Some(row) = row
                && self.reading.scrolled.get().is_none_or(|t| t.elapsed() > HANDS_OFF)
            {
                self.reading.list.scroll_to_reveal_item(row);
            }
        }
        if self.reading.as_edited
            && let Some([_, end]) = cut_at(self.reading.cuts(), at)
        {
            if self.recording().is_some_and(|e| end >= e.duration_secs - 0.05) {
                self.send(Request::PlayRecording(None));
            } else {
                self.jump(end);
            }
        }
        cx.notify();
        true
    }

    fn click_word(&mut self, place: Place, cx: &mut Context<Self>) {
        if self.reading.shown != Shown::Everything {
            // From its first word, or from what it answers, so that it can be understood.
            let reading = &self.reading;
            let first = |s: &Sentence| Some(s.of(reading.transcript.as_ref()?).first()?.start);
            let start = reading.rows.get(place.0).and_then(|row| first(row.answers.as_ref().unwrap_or(&row.from)));
            if let Some(start) = start {
                self.play_from(start);
            }
            return;
        }
        let Some(word) = self.reading.word(place).cloned() else { return };
        if is_cut(self.reading.cuts(), &word) {
            self.reading.chosen = None;
            self.bring_back(&[f64::midpoint(word.start, word.end)], cx);
        } else if self.play_position().is_some() {
            self.jump(word.start);
        }
    }

    pub(crate) fn copy(&mut self, id: impl Into<SharedString>, text: String, cx: &mut Context<Self>) {
        let id = id.into();
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.copied = Some(id.clone());
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            let _ = this.update(cx, |app, cx| {
                app.copied.take_if(|c| *c == id);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn save_transcript(&mut self, format: TextFormat, cx: &mut Context<Self>) {
        let extension = match format {
            TextFormat::Markdown => "md",
            TextFormat::Srt => "srt",
            TextFormat::Plain => "txt",
        };
        let Some(dir) = self.reading.dir.clone() else { return };
        self.ask_where(extension, cx, move |app, answer| match answer {
            Ok(output) => {
                app.reading.saving = Some(output.clone());
                app.reading.saved = None;
                app.send(Request::SaveTranscript { dir, output, format });
            }
            Err(why) => app.reading.saved = Some(Err(why)),
        });
    }
}

/// A button that says so when the text is on the clipboard.
pub fn copy_button(
    app: &MicApp,
    id: &'static str,
    label: &'static str,
    look: Look,
    cx: &mut Context<MicApp>,
    text: impl Fn(&MicApp) -> String + 'static,
) -> gpui::Stateful<Div> {
    let done = app.copied.as_deref() == Some(id);
    button(id, Some(if done { "check" } else { "copy" }), if done { "Copied" } else { label }, look, cx, move |app, _, cx| {
        let text = text(app);
        app.copy(id, text, cx);
    })
}

/// How far a job is, from 0 to 1.
pub fn progress_bar(part: f32, colour: Hsla) -> Div {
    div().w_full().h(px(10.)).rounded_full().bg(theme::well()).overflow_hidden().child(
        div().h_full().w(relative(part.clamp(0., 1.))).rounded_full().bg(colour),
    )
}

pub fn result_line(result: &Result<PathBuf, String>) -> Div {
    let (glyph, colour, text) = match result {
        Ok(path) => ("check", theme::live(), format!("Saved {}", path.display())),
        Err(why) => ("triangle-alert", theme::amber(), format!("Not saved: {why}")),
    };
    div().flex().items_center().gap_2().min_w_0().child(icon(glyph, 18., colour)).child(div().min_w_0().child(text))
}

/// Seconds that a copy has without these parts.
pub fn left_over(cuts: &[[f64; 2]], length: f64) -> f64 {
    kept(cuts, length)
}

fn counted(n: usize, one: &str, many: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {many}") }
}

pub fn render(app: &MicApp, entry: &RecordingEntry, window: &Window, cx: &mut Context<MicApp>) -> Div {
    let section = div()
        .flex()
        .flex_col()
        .gap_3()
        .pt_3()
        .border_t_1()
        .border_color(theme::line());
    let words = &app.state.words;
    let dir = entry.dir.clone();
    if let Some((_, part)) = words.working.as_ref().filter(|(working, _)| *working == dir) {
        return section
            .child(title("Writing down what was said", 21.))
            .child(progress_bar(*part, theme::live()))
            .child(
                div().flex().flex_wrap().items_center().gap_3()
                    .child(format!("{:.0}% done", part * 100.))
                    .child(button("stop-transcript", Some("square"), "Stop", Look::Quiet, cx, move |app, _, _| {
                        app.send(Request::StopTranscript(dir.clone()))
                    }))
                    .child(note("You can leave this page. It goes on by itself.")),
            );
    }
    if words.waiting.contains(&dir) {
        return section
            .child(title("What was said", 21.))
            .child(
                div().flex().flex_wrap().items_center().gap_3()
                    .child(icon("clock", 18., theme::amber()))
                    .child("Waiting for another recording to finish.")
                    .child(button("stop-transcript", Some("x"), "Do not wait", Look::Quiet, cx, move |app, _, _| {
                        app.send(Request::StopTranscript(dir.clone()))
                    })),
            );
    }
    let failed = words.failed.as_ref().filter(|(failed, _)| *failed == dir).map(|(_, why)| {
        div().flex().items_center().gap_2()
            .child(icon("triangle-alert", 18., theme::amber()))
            .child(format!("No transcript was made. {why}"))
    });
    let reading = &app.reading;
    match &reading.transcript {
        Some(transcript) if !reading.rows.is_empty() => {
            let shown = pane(app, entry, transcript, window, cx);
            section.map(filled).children(failed).child(filled(shown))
        }
        _ if !reading.known => section.child(title("What was said", 21.)).child(note("Looking for a transcript")),
        empty => {
            let ready = words.model == Model::Ready;
            let story = if empty.is_some() {
                "No words were found in this recording."
            } else {
                "Get the text of this recording, to read along, search in, and cut words out of \
                 the copies you share. It is made on this computer and nothing is sent anywhere."
            };
            let grand = crate::page::grand(window) && app.page == Page::Recordings;
            let make = if empty.is_some() { "Try again" } else { "Make a transcript" };
            // The rest of a large page is this offer, in the place where the text will stand.
            let section = if grand {
                filled(section).child(title("What was said", 21.)).children(failed)
            } else {
                section.child(title("What was said", 21.)).child(note(story)).children(failed)
            };
            let offer = if ready {
                    div().flex().flex_wrap().items_center().gap_4()
                        .child(button("transcribe", Some("captions"), make, Look::Lit(theme::live()), cx, move |app, _, _| {
                            app.send(Request::Transcribe(dir.clone()))
                        }))
                        .child(always(app, "transcribe-new", cx))
                } else {
                    let (label, more) = match words.model {
                        Model::Downloading { .. } => ("See the download", "The speech model is on its way."),
                        _ => ("Get the speech model", "This needs a one-time download."),
                    };
                    div().flex().flex_wrap().items_center().gap_3()
                        .child(button("get-model", Some("download"), label, Look::Lit(theme::live()), cx, |app, _, cx| {
                            app.open_page(Page::Dictation, cx)
                        }))
                        .child(note(more))
                };
            if !grand {
                return section.child(offer);
            }
            section.child(
                filled(div().debug_selector(|| "offer-transcript".into()).flex().flex_col().items_center().justify_center().gap_5().p_6().rounded_md().bg(theme::well()))
                    .child(icon("captions", 56., theme::live()))
                    .child(title(if empty.is_some() { "No words were found" } else { "Read what you said" }, 34.))
                    .child(div().max_w(px(620.)).text_center().text_size(px(17.)).line_height(px(26.)).text_color(theme::dim()).child(story))
                    .child(offer.justify_center()),
            )
        }
    }
}

/// The switch for transcripts of new recordings.
pub fn always(app: &MicApp, id: &'static str, cx: &mut Context<MicApp>) -> gpui::Stateful<Div> {
    toggle(id, "Write a transcript of every new recording", app.state.words_settings.transcribe_new, on_rack(theme::live()), cx, |app, cx| {
        app.edit_words(cx, |s| s.transcribe_new = !s.transcribe_new)
    })
}

/// Whether the whole text has room in the Library of a large monitor, under the wave, and leaves a good part of it. A
/// text that nearly fills it gets a box to the foot of the window.
pub fn fits(app: &MicApp, window: &Window) -> bool {
    crate::page::grand(window)
        && app.page == Page::Recordings
        && app.reading.height > 0.
        && app.reading.height < f32::from(window.viewport_size().height) - if crate::header::huge(window) { 950. } else { 840. }
}

fn pane(
    app: &MicApp,
    entry: &RecordingEntry,
    transcript: &Transcript,
    window: &Window,
    cx: &mut Context<MicApp>,
) -> Div {
    let reading = &app.reading;
    let length = entry.duration_secs;
    let searching = !reading.search.trim().is_empty();
    let found = match reading.place_in_hits() {
        (_, 0) => "Not found".to_owned(),
        (i, n) => format!("{} of {n}", i + 1),
    };
    let formats = ["Document (Markdown)", "Subtitles (SRT)", "Plain text"];
    let name = entry.name.clone();
    let top = div()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_3()
        .child(title("What was said", 21.))
        .child(
            div().flex().flex_wrap().items_center().gap_2()
                .child(icon("search", 18., theme::dim()))
                .child(app.text_field("search-words", InputField::Search, "Find a word", px(200.), window, cx))
                .when(searching, |s| s.child(div().debug_selector(|| "hits".into()).text_color(theme::dim()).child(found)))
                .when(searching && reading.hits.len() > 1, |s| {
                    s.child(button("hit-back", None, "Previous", Look::Quiet, cx, |app, _, cx| {
                        app.reading.next_hit(true);
                        cx.notify();
                    }))
                    .child(button("hit-next", None, "Next", Look::Quiet, cx, |app, _, cx| {
                        app.reading.next_hit(false);
                        cx.notify();
                    }))
                })
                .child(copy_button(app, "copy-transcript", "Copy all", Look::Quiet, cx, move |app| {
                    app.reading.transcript.as_ref().map(|t| t.to_text(&name, TextFormat::Plain)).unwrap_or_default()
                }))
                .child(menu(app, "save-transcript", "Save the text as", formats.map(|f| (f.into(), false)).to_vec(), cx, |app, i, cx| {
                    let format = [TextFormat::Markdown, TextFormat::Srt, TextFormat::Plain][i];
                    app.save_transcript(format, cx);
                })),
        );
    let limit = reading.list.max_offset_for_scrollbar().y;
    let scrolls = limit > px(0.);
    let more = limit + reading.list.scroll_px_offset_for_scrollbar().y > px(3.);
    let shade = gpui::linear_gradient(180., gpui::linear_color_stop(theme::well().opacity(0.), 0.), gpui::linear_color_stop(theme::well(), 1.));
    // Room for a short text only. The same for a few sentences of it, or the choices above would move when pressed.
    let small = Width::of(window) == Width::Small;
    let height = reading.height;
    let text = div()
        .debug_selector(|| "transcript".into())
        .map(|s| match small {
            // The rest of the page beside it needs about this much.
            true => s.h(px(height.min(HEIGHT.max(f32::from(window.viewport_size().height) - 640.)))),
            false if fits(app, window) => s.flex_none().h(px((height + 24.).max(240.))),
            false => filled(s).min_h(px(height.min(240.))),
        })
        // Without this the page scrolls along with the text.
        .when(scrolls, |s| s.occlude())
        .p_3()
        .rounded_md()
        .bg(theme::well())
        .relative()
        .child(div().absolute().inset(px(12.)).right(px(20.)).child(
            list(reading.list.clone(), cx.processor(|app, i, window, cx| row(app, i, window, cx).into_any_element())).size_full(),
        ))
        .when(more, |s| s.child(div().absolute().bottom_0().left_0().right_0().h(px(40.)).bg(shade)))
        .child(crate::bar::of_list("transcript", &reading.list));
    tools(app, transcript, length, cx)
        .into_iter()
        .fold(div().flex().flex_col().gap_3().child(top).children(followup_view::row(app, entry, window, cx)).child(text), |s, row| s.child(row))
        .children(reading.saved.as_ref().map(result_line))
}

/// The rows of buttons under the text.
fn tools(app: &MicApp, transcript: &Transcript, length: f64, cx: &mut Context<MicApp>) -> Vec<Div> {
    let reading = &app.reading;
    let line = || div().flex().flex_wrap().items_center().gap_2().min_h(px(32.));
    if reading.shown != Shown::Everything {
        return vec![line().child(note("Click a sentence to hear it. To choose words, go back to Everything."))];
    }
    let chosen = reading.chosen_words();
    let count = chosen.iter().map(|w| w.len()).sum::<usize>();
    let any = |cut: bool| chosen.iter().copied().flatten().any(|w| is_cut(&transcript.cuts, w) == cut);
    let selection = if count == 0 {
        line().child(note("Click or drag over words to leave them out of copies. While it plays, a click jumps there."))
    } else {
        line()
            .child(div().font_weight(FontWeight::SEMIBOLD).child(counted(count, "word chosen", "words chosen")))
            .when(any(false), |s| {
                s.child(button("cut-words", Some("scissors"), "Leave out", Look::Lit(theme::amber()), cx, |app, _, cx| {
                    let Some(transcript) = &app.reading.transcript else { return };
                    let parts: Vec<_> = app.reading.chosen_words().iter()
                        .filter_map(|w| Some(transcript.part(w.first()?.start, w.last()?.end)))
                        .collect();
                    app.reading.chosen = None;
                    app.leave_out(&parts, cx);
                }))
            })
            .when(any(true), |s| {
                s.child(button("keep-words", Some("undo-2"), "Bring back", Look::Quiet, cx, |app, _, cx| {
                    let times: Vec<_> = app.reading.chosen_words().concat().iter().map(|w| f64::midpoint(w.start, w.end)).collect();
                    app.reading.chosen = None;
                    app.bring_back(&times, cx);
                }))
            })
            .child(button("play-from", Some("play"), "Play from here", Look::Quiet, cx, |app, _, cx| {
                if let Some(at) = app.reading.chosen.and_then(|(from, _)| app.reading.word(from)).map(|w| w.start) {
                    app.play_from(at);
                }
                cx.notify();
            }))
            .child(copy_button(app, "copy-words", "Copy", Look::Quiet, cx, |app| {
                app.reading.chosen_words().concat().iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ")
            }))
            .child(button("choose-none", Some("x"), "", Look::Quiet, cx, |app, _, cx| {
                app.reading.chosen = None;
                cx.notify();
            }).tooltip(tip("Choose nothing")))
    };
    let seconds = |parts: &[[f64; 2]]| parts.iter().map(|[a, b]| b - a).sum::<f64>();
    let edits = line()
        .when(!reading.pauses.is_empty(), |s| {
            let found = counted(reading.pauses.len(), "long pause", "long pauses");
            s.child(button("cut-pauses", Some("scissors"), format!("Remove {found} ({:.0} s)", seconds(&reading.pauses)), Look::Quiet, cx, |app, _, cx| {
                let parts = app.reading.pauses.clone();
                app.leave_out(&parts, cx);
            }).tooltip(tip("Shortens every silence of more than 1.5 seconds.")))
        })
        .when(!reading.fillers.is_empty(), |s| {
            s.child(button("cut-fillers", Some("scissors"), format!("Remove um and uh ({})", reading.fillers.len()), Look::Quiet, cx, |app, _, cx| {
                let parts = app.reading.fillers.clone();
                app.leave_out(&parts, cx);
            }))
        })
        .when(!reading.undo.is_empty(), |s| {
            s.child(button("undo-cut", Some("undo-2"), "Undo", Look::Quiet, cx, |app, _, cx| {
                if let Some(cuts) = app.reading.undo.pop() {
                    app.apply_cuts(cuts, cx);
                }
            }))
        })
        .when(!transcript.cuts.is_empty(), |s| {
            s.child(button("keep-all", None, "Bring everything back", Look::Quiet, cx, |app, _, cx| {
                app.set_cuts(vec![], cx)
            }))
            .child(div().pl_2().child(toggle("as-edited", "Play as edited", reading.as_edited, on_rack(theme::amber()), cx, |app, cx| {
                app.reading.as_edited = !app.reading.as_edited;
                cx.notify();
            })))
        });
    let mut rows = vec![selection];
    if !(reading.pauses.is_empty() && reading.fillers.is_empty() && reading.undo.is_empty() && transcript.cuts.is_empty()) {
        rows.push(edits);
    }
    if !transcript.cuts.is_empty() {
        rows.push(
            line().child(format!(
                "A copy will be {} long instead of {}.",
                duration(kept(&transcript.cuts, length)),
                duration(length),
            ))
            .child(note("The recording keeps everything. Click a crossed-out word to bring it back.")),
        );
    }
    rows
}

/// Marks that may overlap, as the separate ranges GPUI wants. The later mark wins. `gpui::combine_highlights` gives no
/// order: the background of one mark could end up under the text colour of another.
pub(crate) fn layered(marks: &[(Range<usize>, HighlightStyle)]) -> Vec<(Range<usize>, HighlightStyle)> {
    let mut edges: Vec<usize> = marks.iter().flat_map(|(range, _)| [range.start, range.end]).collect();
    edges.sort_unstable();
    edges.dedup();
    let part = |edge: &[usize]| {
        marks
            .iter()
            .filter(|(range, _)| range.start <= edge[0] && edge[1] <= range.end)
            .map(|(_, style)| *style)
            .reduce(HighlightStyle::highlight)
            .map(|style| (edge[0]..edge[1], style))
    };
    edges.windows(2).filter_map(part).collect()
}

/// One paragraph: when, who, and the words.
fn row(app: &MicApp, index: usize, window: &Window, cx: &mut Context<MicApp>) -> Div {
    let reading = &app.reading;
    let (Some(row), Some(words)) = (reading.rows.get(index), reading.words_of(index)) else { return div() };
    let who = reading.transcript.as_ref().and_then(|t| t.said.get(row.from.said)?.who);
    let whole = reading.shown == Shown::Everything;
    let span = |from: usize, to: usize| row.words[from].start..row.words[to].end;
    let mut crossed: Vec<(Range<usize>, HighlightStyle)> = vec![];
    for (i, word) in words.iter().enumerate() {
        if !is_cut(reading.cuts(), word) {
            continue;
        }
        match crossed.last_mut() {
            Some((range, _)) if range.end + 1 == row.words[i].start => range.end = row.words[i].end,
            _ => crossed.push((span(i, i), HighlightStyle {
                color: Some(theme::dim()),
                strikethrough: Some(StrikethroughStyle { thickness: px(1.5), color: Some(theme::red()) }),
                ..Default::default()
            })),
        }
    }
    let marked = |colour: Hsla, text: Option<Hsla>| HighlightStyle {
        background_color: Some(colour),
        color: text,
        ..Default::default()
    };
    // A paragraph without words has nothing to mark.
    let chosen = reading.chosen.filter(|(from, to)| (from.0..=to.0).contains(&index) && !words.is_empty()).map(|(from, to)| {
        let first = if index == from.0 { from.1 } else { 0 };
        let last = if index == to.0 { to.1 } else { words.len() - 1 };
        (span(first, last), marked(theme::mix(theme::well(), theme::amber(), 0.38), None))
    });
    let first = reading.hits.partition_point(|(r, _)| *r < index);
    let hits = reading.hits[first..].iter().take_while(|(r, _)| *r == index).enumerate().map(|(i, (_, range))| {
        let colour = if first + i == reading.hit { theme::amber() } else { theme::cream() };
        (range.clone(), marked(colour, Some(theme::ink())))
    });
    let now = app.play_position().and_then(|at| {
        let i = words.partition_point(|w| w.start <= at).checked_sub(1)?;
        (at < words[i].end + 0.25).then(|| (span(i, i), marked(theme::live(), Some(theme::ink()))))
    });
    let quiet = row.answers.is_some().then(|| {
        let from = row.words.last().map_or(0, |w| w.end);
        (from..row.text.len(), HighlightStyle { color: Some(theme::dim()), ..Default::default() })
    });
    let marks: Vec<_> = quiet.into_iter().chain(crossed).chain(chosen).chain(hits).chain(now).collect();
    let text = StyledText::new(row.text.clone()).with_highlights(layered(&marks));
    let layout = text.layout().clone();
    let yours = who == Some(Who::You);
    let who = who.map(|who| match who {
        Who::You => ("You", theme::amber()),
        Who::Them => ("Them", theme::big_bottom()),
    });
    let at = clock(words.first().map_or(0., |w| w.start));
    // A large monitor is too wide for one column of text, so a call stands there as a chat does: you on the right.
    let huge = header::huge(window);
    let chat = huge && who.is_some();
    // Keep short replies in reading order even when a call spans a whole monitor.
    let mut line = div().flex().w_full().pb(px(if chat { 6. } else { 12. }));
    let mut said = div();
    if let Some((name, colour)) = who.filter(|_| chat) {
        line = line.when(yours, Styled::justify_end);
        said = said.max_w(relative(0.70)).px_3().py_1().rounded_lg().bg(theme::mix(theme::well(), colour, 0.13)).child(
            div()
                .flex()
                .gap_2()
                .text_size(px(14.))
                .child(div().font_weight(FontWeight::SEMIBOLD).text_color(colour).child(name))
                .child(div().text_color(theme::dim()).child(at)),
        );
    } else {
        line = line
            .gap_3()
            .child(div().flex_none().w(px(58.)).text_size(px(13.)).text_color(theme::dim()).child(at))
            .children(who.map(|(name, colour)| {
                div().flex_none().w(px(44.)).font_weight(FontWeight::SEMIBOLD).text_color(colour).child(name)
            }));
        // Clear of the scrollbar.
        said = said.flex_1().min_w_0().mr(px(14.)).max_w(px(if huge { 1200. } else { 860. }));
    }
    // The eye must not cross the whole monitor from one speaker to the other.
    let line = if chat { line.max_w(px(1000.)) } else { line };
    let line = line.child(
            said
                .id(("said", index))
                .debug_selector(move || format!("said-{index}"))
                .text_size(px(if huge { 18. } else { 16. }))
                .line_height(px(if huge { 27. } else { 24. }))
                .map(|s| if whole { s.cursor_text() } else { s.cursor_pointer() })
                .on_mouse_down(MouseButton::Left, {
                    let layout = layout.clone();
                    cx.listener(move |app, event: &gpui::MouseDownEvent, _, cx| {
                        let place = (index, app.word_at(index, &layout, event.position));
                        app.reading.chosen = whole.then_some((place, place));
                        app.reading.pressed = Some(place);
                        cx.notify();
                    })
                })
                .on_mouse_move({
                    let layout = layout.clone();
                    cx.listener(move |app, event: &MouseMoveEvent, _, cx| {
                        if !whole || event.pressed_button != Some(MouseButton::Left) {
                            return;
                        }
                        if let Some(from) = app.reading.pressed {
                            let place = (index, app.word_at(index, &layout, event.position));
                            app.reading.chosen = Some((from.min(place), from.max(place)));
                            cx.notify();
                        }
                    })
                })
                .on_mouse_up(MouseButton::Left, cx.listener(move |app, event: &gpui::MouseUpEvent, _, cx| {
                    let place = (index, app.word_at(index, &layout, event.position));
                    if app.reading.pressed.take() == Some(place) {
                        app.click_word(place, cx);
                        cx.notify();
                    }
                }))
                .child(text),
    );
    if chat { div().flex().w_full().justify_center().child(line) } else { line }
}

impl MicApp {
    fn word_at(&self, row: usize, layout: &TextLayout, position: Point<Pixels>) -> usize {
        let at = layout.index_for_position(position).unwrap_or_else(|nearest| nearest);
        let words = &self.reading.rows[row].words;
        words.partition_point(|w| w.end <= at).min(words.len().saturating_sub(1))
    }
}

#[test]
fn the_later_mark_wins_where_marks_overlap() {
    let mark = |colour| HighlightStyle { background_color: Some(colour), ..Default::default() };
    let struck = HighlightStyle { strikethrough: Some(StrikethroughStyle::default()), ..Default::default() };
    let marks = [(0..9, struck), (2..8, mark(theme::amber())), (4..6, mark(theme::live()))];
    let layers = layered(&marks);
    assert_eq!(layers.iter().map(|(r, _)| r.clone()).collect::<Vec<_>>(), [0..2, 2..4, 4..6, 6..8, 8..9]);
    assert_eq!(layers[2].1, HighlightStyle { background_color: Some(theme::live()), ..struck });
}
