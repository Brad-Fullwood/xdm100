//! The transcript of the open recording: read along while it plays, search, and choose words that
//! copies leave out.
pub(crate) mod chapters;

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
    cell::{Cell, OnceCell},
    collections::BTreeMap,
    ops::Range,
    path::PathBuf,
    rc::Rc,
    sync::atomic::{AtomicU32, Ordering},
    time::{Duration, Instant},
};
use xdm100_core::{
    followup::{FollowUp, Sentence, answered},
    ipc::{RequestId, Request},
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
    /// What this short promise answers. It stands in `text` before the words, so that the search finds it too.
    answers: Option<Sentence>,
    /// Built after any answer has been prefixed. Replacing the row discards the index.
    search: OnceCell<(String, Vec<Range<usize>>)>,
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
        let text = said.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ").into();
        Self { words, text, from, answers: None, search: OnceCell::new() }
    }

    fn with_answered(mut self, transcript: &Transcript) -> Self {
        self.answers = answered(transcript, &self.from);
        if let Some(to) = &self.answers {
            let who = if transcript.said[self.from.said].who == Some(Who::You) { "You" } else { "They" };
            let before = format!("{}  {who} said: ", to.kept(transcript));
            for word in &mut self.words {
                *word = word.start + before.len()..word.end + before.len();
            }
            self.text = format!("{before}{}", self.text).into();
        }
        self
    }
}

/// The text in lower case, and for each of its bytes the letter of the text it came from. A few letters change their
/// length in lower case, so a place in the one is not the same place in the other, and a mark that does not begin at
/// a letter makes GPUI panic. `str::to_lowercase` gives no places.
fn lowered(text: &str) -> (String, Vec<Range<usize>>) {
    if text.is_ascii() {
        return (text.to_ascii_lowercase(), vec![]);
    }
    let (mut lower, mut places) = (String::with_capacity(text.len()), Vec::with_capacity(text.len()));
    for (at, letter) in text.char_indices() {
        let before = lower.len();
        lower.extend(letter.to_lowercase());
        places.resize(places.len() + lower.len() - before, at..at + letter.len_utf8());
    }
    (lower, places)
}

struct Pending {
    edit: RequestId,
    cuts: Vec<[f64; 2]>,
    error: Option<String>,
}

/// Keep unconfirmed edits across navigation, refreshes and service reconnects.
pub(crate) struct Edits {
    next: RequestId,
    pending: BTreeMap<PathBuf, Pending>,
}

impl Edits {
    pub(crate) fn new() -> Self {
        static WINDOW: AtomicU32 = AtomicU32::new(0);
        let window = (u64::from(std::process::id()) << 32) | u64::from(WINDOW.fetch_add(1, Ordering::Relaxed));
        Self { next: RequestId { window, revision: 0 }, pending: BTreeMap::new() }
    }

    pub(crate) fn next_id(&mut self) -> RequestId {
        self.next.revision += 1;
        self.next
    }

    fn begin(&mut self, dir: PathBuf, cuts: Vec<[f64; 2]>, error: Option<String>) -> RequestId {
        self.next_id();
        self.pending.insert(dir, Pending { edit: self.next, cuts, error });
        self.next
    }

    pub(crate) fn answer(&mut self, dir: &PathBuf, edit: RequestId, error: Option<String>) {
        let Some(current) = self.pending.get_mut(dir) else { return };
        if current.edit != edit || current.error.is_some() {
            return;
        }
        if error.is_none() {
            self.pending.remove(dir);
        } else {
            current.error = error;
        }
    }

    pub(crate) fn disconnected(&mut self) {
        for pending in self.pending.values_mut() {
            pending.error.get_or_insert_with(|| "The service disconnected before confirming the save.".into());
        }
    }

    pub(crate) fn retain(&mut self, keep: impl Fn(&PathBuf) -> bool) {
        self.pending.retain(|dir, _| keep(dir));
    }
}

pub struct Reading {
    dir: Option<PathBuf>,
    /// Whether the service has said if there is a transcript.
    known: bool,
    load_error: Option<String>,
    pub transcript: Option<Transcript>,
    pub follow_up: FollowUp,
    pub shown: Shown,
    pub(crate) chapters: chapters::Chapters,
    #[cfg(test)]
    pub(crate) library_root: Option<PathBuf>,
    #[cfg(test)]
    pub(crate) mock_frames: Option<usize>,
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
    /// The word under a pressed mouse button, and where that was. The mouse may shake a little in a click.
    pressed: Option<(Place, Point<Pixels>)>,
    /// It moved since then, so words are being chosen.
    dragged: bool,
    /// The end of a crossed-out part that was clicked, to hear what is left out.
    heard_cut: Option<f64>,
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
            load_error: None,
            transcript: None,
            follow_up: FollowUp::default(),
            shown: Shown::Everything,
            chapters: Default::default(),
            #[cfg(test)]
            library_root: None,
            #[cfg(test)]
            mock_frames: None,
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
            dragged: false,
            heard_cut: None,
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
        if matches!(shown, Shown::Promised | Shown::Requested | Shown::Offered) {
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

    /// One word, or a whole crossed-out part of the row, because that comes back as one.
    fn choose_word(&mut self, (row, word): Place) {
        let cuts = self.cuts();
        let Some(words) = self.words_of(row).filter(|words| word < words.len()) else { return };
        let cut = |w: &Word| cut_at(cuts, f64::midpoint(w.start, w.end));
        let own = cut(&words[word]).filter(|_| is_cut(cuts, &words[word]));
        let same = |w: &&Word| own.is_some() && cut(w) == own;
        let first = word - words[..word].iter().rev().take_while(same).count();
        let last = word + words[word + 1..].iter().take_while(same).count();
        self.chosen = Some(((row, first), (row, last)));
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
            let (text, places) = row.search.get_or_init(|| lowered(&row.text));
            self.hits.extend(text.match_indices(&wanted).map(|(at, s)| {
                let end = at + s.len();
                let range = if places.is_empty() { at..end } else { places[at].start..places[end - 1].end };
                (i, range)
            }));
        }
        self.show_hit();
    }

    pub(crate) fn choose_hit(&mut self) {
        if self.shown != Shown::Everything { return; }
        let Some((row, range)) = self.hits.get(self.hit) else { return };
        let words = &self.rows[*row].words;
        let first = words.partition_point(|w| w.end <= range.start);
        let end = words.partition_point(|w| w.start < range.end);
        if first < end {
            self.chosen = Some(((*row, first), (*row, end - 1)));
            self.show_hit();
        }
    }

    /// Original word times, including any overlap between speakers. Subtitle and
    /// edit boundaries extend into pauses and would include unselected sound.
    pub(crate) fn selection(&self) -> Option<[f64; 2]> {
        Self::word_span(self.chosen_words().into_iter().flatten())
    }

    fn word_span<'a>(words: impl Iterator<Item = &'a Word>) -> Option<[f64; 2]> {
        let mut start = f64::INFINITY;
        let mut end = 0_f64;
        for word in words {
            if !word.start.is_finite() || !word.end.is_finite() || word.start < 0. || word.start > word.end {
                return None;
            }
            start = start.min(word.start);
            end = end.max(word.end);
        }
        (end > start).then_some([start, end])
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
        // Allow JSON rounding, but never mistake even neighbouring 48 kHz frames for one another.
        let same = |a: f64, b: f64| (a - b).abs() < 1e-9;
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
            self.reading.known = false;
            self.send(Request::GetTranscript(dir));
        }
    }

    pub(crate) fn transcript_error(&mut self, dir: PathBuf, error: String) {
        if self.reading.dir.as_ref() == Some(&dir) {
            self.reading.load_error = Some(error);
        }
    }

    /// A missing answer is different from a confirmed recording with no edits.
    pub(crate) fn copy_ready(&self) -> bool {
        self.library_supported() && self.recordings_loaded && self.reading.known && self.reading.load_error.is_none()
            && self.reading.dir == self.selected_recording
    }

    pub(crate) fn receive_transcript(&mut self, dir: PathBuf, mut transcript: Option<Transcript>, cx: &mut Context<Self>) {
        let reading = &mut self.reading;
        if reading.dir.as_ref() != Some(&dir) {
            return;
        }
        if let Some(edit) = self.edits.pending.get(&dir) {
            let Some(text) = &mut transcript else {
                reading.load_error = Some("The transcript with your unsaved edits is missing.".into());
                return;
            };
            text.cuts.clone_from(&edit.cuts);
        }
        reading.known = true;
        reading.load_error = None;
        let same = transcript.as_ref().map(|t| &t.said) == reading.transcript.as_ref().map(|t| &t.said);
        reading.transcript = transcript;
        if !same {
            reading.follow_up = reading.transcript.as_ref().map(crate::followup_view::follow_up).unwrap_or_default();
            reading.rows.clear();
            reading.undo.clear();
            reading.show(Shown::Everything);
            // A guess on the high side: a list knows its height after it is drawn.
            reading.height = 24. + reading.rows.iter().map(|r| 12. + 24. * r.text.len().div_ceil(80) as f32).sum::<f32>();
        }
        reading.count_edits();
        reading.show_wanted();
        if !same {
            self.load_chapters(cx);
        }
    }

    fn set_cuts(&mut self, cuts: Vec<[f64; 2]>, cx: &mut Context<Self>) {
        let old = self.reading.cuts().to_vec();
        self.reading.undo.push(old);
        self.apply_cuts(cuts, cx);
    }

    fn apply_cuts(&mut self, cuts: Vec<[f64; 2]>, cx: &mut Context<Self>) {
        if let (Some(dir), Some(transcript)) = (&self.reading.dir, &mut self.reading.transcript) {
            transcript.cuts = cuts.clone();
            let dir = dir.clone();
            self.reading.count_edits();
            let available = self.library_supported();
            let error = (!available).then(|| "Reconnect to the updated service to save your edits.".to_owned());
            let edit = self.edits.begin(dir.clone(), cuts.clone(), error);
            if available {
                self.send(Request::SetCuts { dir, cuts, edit: Some(edit) });
            }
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
            .then(|| (at + when.elapsed().as_secs_f64() * self.play_speed()).min(entry.duration_secs))
    }

    /// Seconds of a recording that are heard in one.
    pub(crate) fn play_speed(&self) -> f64 {
        self.state.recorder.play_speed.max(1.0)
    }

    pub(crate) fn set_play_speed(&mut self, speed: f64, cx: &mut Context<Self>) {
        // From here on the clock of this window runs at the new speed too.
        if let Some(at) = self.play_position() {
            self.reading.at = Some((at, Instant::now()));
        }
        self.state.recorder.play_speed = speed;
        self.send(Request::PlaySpeed(speed));
        cx.notify();
    }

    fn jump(&mut self, seconds: f64) {
        self.reading.at = Some((seconds, Instant::now()));
        self.reading.jumped = Some(Instant::now());
        self.send(Request::SeekRecording(seconds));
    }

    pub(crate) fn play_from(&mut self, seconds: f64) {
        self.reading.heard_cut = None;
        // A recording that is being made would hear it.
        let reopen = self.play_position().is_none() || self.state.recorder.playing_clip;
        if reopen && self.state.recorder.recording {
            return;
        }
        if reopen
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
        // An update from the old clip may arrive while the full recording is opening.
        if !recorder.playing_clip && self.play_position().is_some()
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
            self.leave_land();
            self.reading.ticking = false;
            return false;
        }
        if let Some(at) = self.play_position().filter(|_| self.lab.shows_on_library()) {
            self.follow_land(at);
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
        if self.reading.as_edited && !self.state.recorder.playing_clip
            && let Some([_, end]) = cut_at(self.reading.cuts(), at)
            && self.reading.heard_cut != Some(end)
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
        // Playing starts there too, also in what copies leave out: how else could anyone hear what that was?
        let Some((start, middle)) = self.reading.word(place).map(|w| (w.start, f64::midpoint(w.start, w.end))) else { return };
        self.play_from(start);
        self.reading.heard_cut = cut_at(self.reading.cuts(), middle).map(|[_, end]| end);
        cx.notify();
    }

    /// The mouse button goes up over the text or outside of it.
    fn release_word(&mut self, over: bool, cx: &mut Context<Self>) {
        let Some((place, _)) = self.reading.pressed.take() else { return };
        // After a drag the words under it are chosen, and that is all.
        if over && !self.reading.dragged {
            self.reading.chosen = None;
            self.click_word(place, cx);
        }
        cx.notify();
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
        let Some(dir) = self.reading.dir.clone() else { return };
        self.save_copy(xdm100_core::ipc::CopySource::Text { dir, format }, None, cx);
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
    let section = section.when_some(reading.load_error.as_ref(), |s, error| {
        s.child(div().flex().flex_wrap().items_center().gap_2()
            .child(note(format!("Could not read the transcript. {error}")))
            .child(button("retry-transcript", None, "Try again", Look::Quiet, cx, |app, _, _| app.open_transcript())))
    });
    let edit_error = app.edits.pending.get(&dir).and_then(|pending| pending.error.as_ref());
    let section = section.when_some(edit_error, |s, error| {
        s.child(div().flex().flex_wrap().items_center().gap_2()
            .child(icon("triangle-alert", 18., theme::amber()))
            .child(note(format!("Edits not saved. {error}")))
            .when(app.library_supported() && reading.transcript.is_some(), |s| s.child(
                button("retry-cuts", None, "Try again", Look::Lit(theme::amber()), cx, |app, _, cx| {
                    app.apply_cuts(app.reading.cuts().to_vec(), cx);
                }),
            )))
    });
    match &reading.transcript {
        Some(transcript) if !reading.rows.is_empty() => {
            let shown = pane(app, entry, transcript, window, cx);
            section.map(filled).children(failed).child(filled(shown))
        }
        _ if reading.load_error.is_some() => section,
        _ if !reading.known => section.child(title("What was said", 21.)).child(note("Looking for a transcript")),
        empty => {
            let ready = words.model == Model::Ready;
            let story = if empty.is_some() {
                "No words were found in this recording."
            } else {
                "Get the text of this recording, to read along, search in, and cut words out of \
                 the copies you share. It is made on this computer and nothing is sent anywhere."
            };
            let make = if empty.is_some() { "Try again" } else { "Make a transcript" };
            let section = section.debug_selector(|| "offer-transcript".into()).child(title("What was said", 21.)).child(note(story)).children(failed);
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
            section.child(offer)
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
    let high = text_height(app, window);
    crate::page::grand(window)
        && app.page == Page::Recordings
        && high > 0.
        && high < f32::from(window.viewport_size().height) - if crate::header::huge(window) { 730. } else { 620. }
}

/// The size of the letters, the height of a line and the width of 85 letters: larger on a large monitor.
fn letters(app: &MicApp, window: &Window) -> [f32; 3] {
    if header::huge(window) && app.page == Page::Calls {
        [17., 24., 770.]
    } else if header::huge(window) {
        [20., 30., 770.]
    } else if app.page == Page::Recordings && crate::page::grand(window) {
        [18., 27., 695.]
    } else {
        [16., 24., 620.]
    }
}

fn text_height(app: &MicApp, window: &Window) -> f32 {
    app.reading.height * letters(app, window)[1] / 24.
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
                .child(button("chapters", None, if reading.chapters.open { "Hide chapters" } else { "Chapters" }, Look::Quiet, cx, |app, _, cx| app.toggle_chapters(cx)))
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
                .when(searching && !reading.hits.is_empty() && reading.shown == Shown::Everything, |s| {
                    s.child(button("choose-hit", None, "Select match", Look::Quiet, cx, |app, _, cx| {
                        app.reading.choose_hit();
                        cx.notify();
                    }).tooltip(tip("Enter for next, Shift+Enter for previous, Ctrl+Enter to select the words")))
                })
                .child(copy_button(app, "copy-transcript", "Copy all", Look::Quiet, cx, move |app| {
                    app.reading.transcript.as_ref().map(|t| t.to_text(&name, TextFormat::Plain)).unwrap_or_default()
                }))
                .map(|s| if app.copies.text.get(&entry.dir).is_some_and(|job| job.saving()) {
                    s.child(note("Saving text…"))
                } else {
                    s.child(menu(app, "save-transcript", "Save the text as", formats.map(|f| (f.into(), false)).to_vec(), cx, |app, i, cx| {
                    let format = [TextFormat::Markdown, TextFormat::Srt, TextFormat::Plain][i];
                    app.save_transcript(format, cx);
                    }))
                }),
        );
    let limit = reading.list.max_offset_for_scrollbar().y;
    let scrolls = limit > px(0.);
    let more = limit + reading.list.scroll_px_offset_for_scrollbar().y > px(3.);
    let shade = gpui::linear_gradient(180., gpui::linear_color_stop(theme::well().opacity(0.), 0.), gpui::linear_color_stop(theme::well(), 1.));
    // Room for a short text only. The same for a few sentences of it, or the choices above would move when pressed.
    let small = Width::of(window) == Width::Small;
    let height = text_height(app, window);
    let text = div()
        .debug_selector(|| "transcript".into())
        .map(|s| match small {
            // The rest of the page beside it needs about this much.
            true => s.h(px(height.min(HEIGHT.max(f32::from(window.viewport_size().height) - 640.)))),
            false if fits(app, window) => s.flex_none().h(px((height + 24.).max(240.))),
            false => filled(s).min_h(px(height.min(240.))),
        })
        .on_mouse_up(MouseButton::Left, cx.listener(|app, _, _, cx| app.release_word(true, cx)))
        .on_mouse_up_out(MouseButton::Left, cx.listener(|app, _, _, cx| app.release_word(false, cx)))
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
    tools(app, entry, transcript, length, cx)
        .into_iter()
        .fold(div().flex().flex_col().gap_3().child(top).children(chapters::panel(app, window, cx)).children(followup_view::row(app, window, cx)).child(text), |s, row| s.child(row))
        .children(app.copies.text.get(&entry.dir).and_then(|job| job.result()).map(result_line))
}

// With Chapters open these controls stay at the top, even for a long selection.
fn clip_actions(bar: Div, app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    bar.when_some(app.clip_span(), |s, span| {
        s.when(!app.state.recorder.recording && app.state.library_version >= xdm100_core::ipc::CLIP_VERSION, |s| {
            s.child(button("play-from", Some("play"), "Play original", Look::Quiet, cx, |app, _, _| {
                if app.state.recorder.recording || app.state.library_version < xdm100_core::ipc::CLIP_VERSION { return; }
                let (Some(span), Some(entry)) = (app.clip_span(), app.recording()) else { return };
                let file = entry.mix_file.clone();
                app.reading.start = None;
                app.reading.jumped = None;
                app.send(Request::PlayClip { file, span });
            }).tooltip(tip("Hear just this selection, including crossed-out words")))
        })
        .when(app.copy_ready() && app.clip_names_ready() && app.clip_cuts(span).is_some(), |s| {
            s.child(button("save-clip", Some("upload"), "Save clip", Look::Quiet, cx, |app, _, cx| {
                if let Some(span) = app.clip_span() {
                    app.export_audio(Some(span), cx);
                }
            }).tooltip(tip("Save the selected audio with your edits and current copy settings")))
        })
    })
}

/// What can be done with the chosen words. It stands under the last of them and covers nothing.
fn actions(app: &MicApp, cx: &mut Context<MicApp>) -> Option<Div> {
    let reading = &app.reading;
    let transcript = reading.transcript.as_ref()?;
    let chosen = reading.chosen_words();
    let count = chosen.iter().map(|w| w.len()).sum::<usize>();
    if count == 0 || reading.pressed.is_some() {
        return None;
    }
    let any = |cut: bool| chosen.iter().copied().flatten().any(|w| is_cut(&transcript.cuts, w) == cut);
    let length = app.recording().map(|entry| entry.duration_secs).filter(|_| !transcript.cuts.is_empty());
    let bar = div()
        .debug_selector(|| "chosen-words".into())
        .flex()
        .flex_wrap()
        .items_center()
        .gap_2()
        .mt(px(6.))
        .px_2()
        .py(px(6.))
        .rounded_md()
        .bg(theme::raised())
        .border_1()
        .border_color(theme::amber().opacity(0.6))
        .child(div().px_1().font_weight(FontWeight::SEMIBOLD).child(counted(count, "word", "words")))
        .when(any(false), |s| {
            s.child(button("cut-words", Some("scissors"), "Leave out", Look::Lit(theme::amber()), cx, |app, _, cx| {
                let Some(transcript) = &app.reading.transcript else { return };
                let parts: Vec<_> = app.reading.chosen_words().iter()
                    .filter_map(|w| Some(transcript.part(w.first()?.start, w.last()?.end)))
                    .collect();
                app.leave_out(&parts, cx);
            }))
        })
        .when(any(true), |s| {
            s.child(button("keep-words", Some("undo-2"), "Bring back", Look::Lit(theme::live()), cx, |app, _, cx| {
                let times: Vec<_> = app.reading.chosen_words().concat().iter().map(|w| f64::midpoint(w.start, w.end)).collect();
                app.bring_back(&times, cx);
            }))
        })
        .children(undo(reading, cx))
        .when(!reading.chapters.open, |s| clip_actions(s, app, cx))
        .child(copy_button(app, "copy-words", "Copy", Look::Quiet, cx, |app| {
            app.reading.chosen_words().concat().iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ")
        }))
        .child(button("choose-none", Some("x"), "", Look::Quiet, cx, |app, _, cx| {
            app.reading.chosen = None;
            cx.notify();
        }).tooltip(tip("Choose nothing")))
        .children(length.map(|length| {
            let new = duration(kept(&transcript.cuts, length));
            div().px_1().text_size(px(14.)).text_color(theme::dim()).child(format!("A copy is {new} of {}", duration(length)))
        }));
    Some(bar)
}

/// Takes back the last change to what copies leave out.
fn undo(reading: &Reading, cx: &mut Context<MicApp>) -> Option<gpui::Stateful<Div>> {
    (!reading.undo.is_empty()).then(|| {
        button("undo-cut", Some("undo-2"), "Undo", Look::Quiet, cx, |app, _, cx| {
            if let Some(cuts) = app.reading.undo.pop() {
                app.apply_cuts(cuts, cx);
            }
        })
    })
}

/// The rows of buttons under the text.
fn tools(app: &MicApp, entry: &RecordingEntry, transcript: &Transcript, length: f64, cx: &mut Context<MicApp>) -> Vec<Div> {
    let reading = &app.reading;
    let line = || div().flex().flex_wrap().items_center().gap_2().min_h(px(32.));
    if reading.shown != Shown::Everything {
        return vec![line().children(followup_view::copy_list(app, entry, cx)).child(note("Click a sentence to hear it. To choose words, go back to Everything."))];
    }
    // Keep the words under the pointer while the service acknowledges an edit.
    let saving = app.edits.pending.get(&entry.dir).is_some_and(|job| job.error.is_none());
    let selection = line().child(note(if saving {
        "Saving edits…"
    } else {
        "Click a word to play from there. Drag over words, or double click one, to leave them out of copies."
    }));
    // With words chosen it stands beside them.
    let undo = if reading.chosen.is_none() { undo(reading, cx) } else { None };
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
        .children(undo)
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
            .child(note("The recording keeps everything. Double click crossed-out words to bring them back.")),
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

/// What the other side of a call says stands so far in, in a list that is read at a glance.
const INSET: f32 = 28.;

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
        let from = row.words.first().map_or(0, |w| w.start.saturating_sub("You said: ".len()));
        (from..row.text.len(), HighlightStyle { color: Some(theme::dim()), ..Default::default() })
    });
    let marks: Vec<_> = quiet.into_iter().chain(crossed).chain(chosen).chain(hits).chain(now).collect();
    let text = StyledText::new(row.text.clone()).with_highlights(layered(&marks));
    let layout = text.layout().clone();
    let who = who.map(|who| match who {
        Who::You => ("You", theme::amber(), 0.),
        Who::Them => ("Them", theme::big_bottom(), INSET),
    });
    let side = who.map(|(_, colour, inset)| (colour, inset));
    let at = clock(words.first().map_or(0., |w| w.start));
    let [size, line_height, widest] = letters(app, window);
    let line = div()
        .flex()
        .w_full()
        .pb(px(if header::huge(window) && app.page == Page::Calls { 7. } else { 12. }))
        .gap_3()
        .child(div().flex_none().w(px(58.)).text_size(px(13.)).text_color(theme::dim()).child(at))
        .children(who.map(|(name, colour, _)| {
            div().flex_none().w(px(44.)).font_weight(FontWeight::SEMIBOLD).text_color(colour).child(name)
        }));
    let actions = reading.chosen.filter(|(_, to)| whole && to.0 == index).and_then(|_| actions(app, cx));
    line.child(
        // Clear of the scrollbar, and no longer than an eye follows: 85 letters.
        div()
            .flex_1()
            .min_w_0()
            .mr(px(14.))
            .max_w(px(widest))
            .when_some(side, |s, (colour, inset)| s.ml(px(inset)).pl(px(12.)).border_l_3().border_color(colour.opacity(0.75)))
            .child(
            div()
                .id(("said", index))
                .debug_selector(move || format!("said-{index}"))
                .text_size(px(size))
                .line_height(px(line_height))
                .map(|s| if whole { s.cursor_text() } else { s.cursor_pointer() })
                .on_mouse_down(MouseButton::Left, {
                    let layout = layout.clone();
                    cx.listener(move |app, event: &gpui::MouseDownEvent, _, cx| {
                        let place = (index, app.word_at(index, &layout, event.position));
                        app.reading.dragged = false;
                        app.reading.pressed = (!whole || event.click_count != 2).then_some((place, event.position));
                        if whole && event.click_count == 2 {
                            app.reading.choose_word(place);
                        }
                        cx.notify();
                    })
                })
                .on_mouse_move({
                    let layout = layout.clone();
                    cx.listener(move |app, event: &MouseMoveEvent, _, cx| {
                        if !whole || event.pressed_button != Some(MouseButton::Left) {
                            return;
                        }
                        if let Some((from, at)) = app.reading.pressed {
                            let moved = event.position - at;
                            if !app.reading.dragged && moved.x.abs().max(moved.y.abs()) < px(4.) {
                                return;
                            }
                            app.reading.dragged = true;
                            let place = (index, app.word_at(index, &layout, event.position));
                            app.reading.chosen = Some((from.min(place), from.max(place)));
                            cx.notify();
                        }
                    })
                })
                .child(text),
            )
            .children(actions),
    )
}


impl MicApp {
    fn word_at(&self, row: usize, layout: &TextLayout, position: Point<Pixels>) -> usize {
        let at = layout.index_for_position(position).unwrap_or_else(|nearest| nearest);
        let words = &self.reading.rows[row].words;
        words.partition_point(|w| w.end <= at).min(words.len().saturating_sub(1))
    }
}

#[test]
fn matches_keep_original_bytes_and_times_after_pauses_and_overlapping_speech() {
    use xdm100_core::words::Said;
    let said = |who, start, end, text: &str| Said {
        who: Some(who),
        words: vec![Word { start, end, text: text.into() }],
    };
    let transcript = Transcript {
        said: vec![
            said(Who::You, 0., 0.5, "First"),
            said(Who::Them, 1600., 1601., "Second"),
            said(Who::You, 3599.999, 3599.9999, "Third"),
            said(Who::Them, 3599.9995, 3600., "İzmir"),
        ],
        cuts: vec![[1., 1500.], [1602., 3500.]],
    };
    for _ in 0..2 {
        let mut reading = Reading::new();
        reading.transcript = Some(transcript.clone());
        reading.show(Shown::Everything);
        for (query, bytes) in [("i\u{307}", 0..2), ("zmi", 2..5), ("İZMIR", 0..6)] {
            reading.search = query.into();
            reading.find();
            assert_eq!(reading.hits.last(), Some(&(3, bytes)));
        }
        reading.go_to([3599.9995, 3600.]);
        assert_eq!(reading.chosen, Some(((3, 0), (3, 0))));
        assert_eq!(reading.selection(), Some([3599.9995, 3600.]));
        reading.chosen = Some(((2, 0), (3, 0)));
        assert_eq!(reading.selection(), Some([3599.999, 3600.]));
        reading.transcript.as_mut().unwrap().said[3].words[0].text = "Orchard".into();
        reading.show(Shown::Everything);
        assert!(reading.hits.is_empty(), "the replaced text must drop its index");
    }
}

#[test]
#[ignore = "measure repeated searches in an hour of synthetic speech"]
fn search_an_hour_of_words() {
    use xdm100_core::words::Said;
    let mut reading = Reading::new();
    let said = (0..360).map(|row| {
        let words = (0..30).map(|i| {
            let start = (row * 30 + i) as f64 / 3.;
            let text = ["The", "orchard", "opens", "on", "Tuesday."][i % 5];
            Word { start, end: start + 0.3, text: if i == 0 && row % 4 == 0 { "İzmir".into() } else { text.into() } }
        }).collect();
        Said { who: None, words }
    }).collect();
    reading.transcript = Some(Transcript { said, cuts: vec![] });
    reading.show(Shown::Everything);
    let mut search = |query: &str| {
        reading.search = query.into();
        reading.find();
        reading.hits.len()
    };
    let start = Instant::now();
    assert_eq!(search("orchard"), 2160);
    let cold = start.elapsed();
    let start = Instant::now();
    for _ in 0..25 {
        assert_eq!(search("tue"), 2160);
        assert_eq!(search("TUESDAY"), 2160);
        assert_eq!(search("zmir"), 90);
        assert_eq!(search("pear"), 0);
    }
    println!("10,800 words: first {cold:?}, 100 further searches {:?}", start.elapsed());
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
