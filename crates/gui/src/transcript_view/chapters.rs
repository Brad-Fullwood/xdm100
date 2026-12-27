//! Local references into the original words. A link is data for this open transcript,
//! never a path, a command, or a request to start playback.
use super::{InputField, Look, MicApp, Place, Reading, RecordingEntry, Shown, Transcript, button, clock, copy_button, menu, note};
use anyhow::{Result, ensure};
use gpui::{Context, Div, ListOffset, Window, div, prelude::*, px};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, path::Path, rc::Rc, time::Instant};
use xdm100_core::{
    recording::{lock_recording, recordings_dir},
    transcript::{LONG_PAUSE, edited_len, retained_frames},
};

type Selection = (Place, Place);

struct Chapter {
    link: String,
    at: String,
    title: String,
}

#[derive(Default)]
pub(crate) struct Chapters {
    pub(super) open: bool,
    timeline: Vec<Chapter>,
    saved: Option<Bookmarks>,
    pending: Option<Rc<()>>,
    draft: Option<(String, String)>,
    message: Option<String>,
    #[cfg(test)]
    pub root: Option<std::path::PathBuf>,
}

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Bookmarks {
    // The field name also identifies the file format. Never replace an unknown version.
    bookmarks_v1: BTreeMap<String, String>,
}

fn bookmarks(root: &Path, entry: &RecordingEntry, change: Option<(Bookmarks, String, String)>) -> Result<Bookmarks> {
    let dir = &entry.dir;
    ensure!(dir.parent() == Some(root) && fs::symlink_metadata(dir)?.is_dir(), "Choose a Library recording.");
    let _held = lock_recording(dir)?;
    let metadata = dir.join("recording.json");
    ensure!(fs::symlink_metadata(&metadata)?.is_file());
    let current: RecordingEntry = serde_json::from_slice(&fs::read(metadata)?)?;
    ensure!(
        current.dir == *dir && current.id == entry.id && current.sample_rate == entry.sample_rate && current.mix_file == entry.mix_file
    );
    let path = dir.join("bookmarks.json");
    ensure!(path != current.mix_file && !current.track_files.contains(&path) && current.voice_file.as_ref() != Some(&path));
    let existing = fs::symlink_metadata(&path);
    let new = existing.is_err();
    let mut saved: Bookmarks = match existing {
        Ok(meta) => {
            ensure!(meta.is_file());
            serde_json::from_slice(&fs::read(&path)?)?
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Bookmarks::default(),
        Err(e) => return Err(e.into()),
    };
    if let Some((expected, link, label)) = change {
        ensure!(expected == saved, "Bookmarks changed in another window.");
        saved.bookmarks_v1.insert(link, label);
        let tmp = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer(&tmp, &saved)?;
        tmp.as_file().sync_all()?;
        if new {
            tmp.persist_noclobber(path)?;
        } else {
            tmp.persist(path)?;
        }
    }
    Ok(saved)
}

fn frames(entry: &RecordingEntry, span: [f64; 2]) -> Option<[usize; 2]> {
    let [a, b] = span.map(|t| (t * f64::from(entry.sample_rate)) as usize);
    (a < b && b <= u32::MAX as usize).then_some([a, b])
}

fn link(entry: &RecordingEntry, span: [f64; 2], ((r, i), (s, j)): Selection) -> Option<String> {
    let id = &entry.id;
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
        return None;
    }
    let [a, b] = frames(entry, span)?;
    Some(format!("xdm100:{id}:{}:{a}:{b}:{r}:{i}:{s}:{j}", entry.sample_rate))
}

fn resolve(text: &Transcript, entry: &RecordingEntry, raw: &str) -> Option<Selection> {
    let mut fields = raw.rsplit(':');
    let mut index = || fields.next()?.parse::<usize>().ok();
    let (j, s, i, r) = (index()?, index()?, index()?, index()?);
    let places = ((r, i), (s, j));
    let rows = text.said.get(r..=s)?;
    rows.first()?.words.get(i)?;
    rows.last()?.words.get(j)?;
    let words = rows.iter().enumerate().flat_map(|(k, row)| {
        row.words.iter().enumerate().filter_map(move |(w, word)| (places.0 <= (r + k, w) && (r + k, w) <= places.1).then_some(word))
    });
    (link(entry, Reading::word_span(words)?, places)? == raw).then_some(places)
}

/// A second speaker's paragraph can start before the first has finished. Split
/// only when *all* later words start after the pause. Edited pauses still count.
fn timeline(text: &Transcript, entry: &RecordingEntry) -> Vec<Chapter> {
    let words: Vec<_> =
        text.said.iter().enumerate().flat_map(|(r, row)| row.words.iter().enumerate().map(move |(i, word)| ((r, i), word))).collect();
    let mut earliest = f64::INFINITY;
    let mut after = vec![earliest; words.len()];
    for (i, (_, word)) in words.iter().enumerate().rev() {
        after[i] = earliest;
        earliest = earliest.min(word.start);
    }
    let mut chapters = vec![];
    let mut end = 0_f64;
    let mut first = 0;
    for (i, &(last, word)) in words.iter().enumerate() {
        end = end.max(word.end);
        if after[i] - end <= LONG_PAUSE {
            continue;
        }
        let group = &words[first..=i];
        if let Some(span) = Reading::word_span(group.iter().map(|p| p.1))
            && let Some(key) = link(entry, span, (group[0].0, last))
        {
            let title = group.iter().take(5).map(|p| p.1.text.as_str()).collect::<Vec<_>>().join(" ");
            chapters.push(Chapter { link: key, at: clock(span[0]), title });
        }
        first = i + 1;
    }
    chapters
}

impl MicApp {
    fn time_link(&self) -> Option<String> {
        let reading = &self.reading;
        if reading.shown != Shown::Everything {
            return None;
        }
        link(self.recording()?, reading.selection()?, reading.chosen?)
    }

    pub(crate) fn clip_label(&self) -> Option<String> {
        let key = self.time_link()?;
        let state = &self.reading.chapters;
        state
            .saved
            .as_ref()
            .and_then(|s| s.bookmarks_v1.get(&key))
            .cloned()
            .or_else(|| state.timeline.iter().position(|c| c.link == key).map(|i| format!("Chapter {}", i + 1)))
    }

    pub(crate) fn bookmark_text(&self) -> String {
        if let Some((key, label)) = &self.reading.chapters.draft
            && Some(key) == self.time_link().as_ref()
        {
            return label.clone();
        }
        self.time_link().and_then(|key| self.reading.chapters.saved.as_ref()?.bookmarks_v1.get(&key).cloned()).unwrap_or_default()
    }

    pub(crate) fn edit_bookmark(&mut self, value: String) {
        self.reading.chapters.draft = self.time_link().map(|key| (key, value));
    }

    fn follow_link(&mut self, raw: &str) {
        let (Some(text), Some(entry)) = (&self.reading.transcript, self.recording()) else { return };
        let Some((from, to)) = resolve(text, entry, raw) else {
            self.reading.chapters.message = Some("This link does not match the open transcript.".into());
            return;
        };
        let reading = &mut self.reading;
        reading.chapters.message = None;
        if reading.shown != Shown::Everything {
            reading.show(Shown::Everything);
        }
        reading.chosen = Some((from, to));
        reading.scrolled.set(Some(Instant::now()));
        reading.list.scroll_to(ListOffset { item_ix: from.0, offset_in_item: px(0.) });
    }

    pub(crate) fn save_bookmark(&mut self, label: String, cx: &mut Context<Self>) {
        let Some(key) = self.time_link() else { return };
        let Some(saved) = self.reading.chapters.saved.clone() else { return };
        if label.is_empty() || label.len() > 160 || label.chars().any(char::is_control) {
            self.reading.chapters.message = Some("Give the bookmark a short name on one line.".into());
            return;
        }
        self.bookmark_io(Some((saved, key, label)), cx);
    }

    fn bookmark_io(&mut self, change: Option<(Bookmarks, String, String)>, cx: &mut Context<Self>) {
        let Some(entry) = self.recording().cloned() else { return };
        let state = &mut self.reading.chapters;
        if state.pending.is_some() {
            return;
        }
        let token = Rc::new(());
        state.pending = Some(token.clone());
        state.message = None;
        let root = recordings_dir();
        #[cfg(test)]
        let root = state.root.clone().map(Ok).unwrap_or(root);
        let saving = change.is_some();
        let work = cx.background_spawn(async move { bookmarks(&root?, &entry, change) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |app, cx| {
                let state = &mut app.reading.chapters;
                if !state.pending.as_ref().is_some_and(|n| Rc::ptr_eq(n, &token)) {
                    return;
                }
                state.pending = None;
                match result {
                    Ok(saved) => {
                        state.saved = Some(saved);
                        if saving {
                            state.draft = None;
                        }
                    }
                    Err(_) => {
                        state.saved = None;
                        state.message = Some("Could not read or save bookmarks. Reopen Chapters to retry.".into());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn toggle_chapters(&mut self, cx: &mut Context<Self>) {
        self.reading.chapters.open ^= true;
        if self.reading.chapters.open
            && let (Some(text), Some(entry)) = (&self.reading.transcript, self.recording())
        {
            self.reading.chapters.timeline = timeline(text, entry);
            self.bookmark_io(None, cx);
        }
        cx.notify();
    }

    pub(crate) fn clip_preview(&self) -> Option<String> {
        let entry = self.recording()?;
        let span = self.reading.selection()?;
        let [a, b] = frames(entry, span)?;
        let rate = entry.sample_rate;
        let label = self.clip_label().unwrap_or_else(|| entry.name.clone());
        let cuts = self.clip_cuts(span);
        let kept: usize = cuts.as_ref().map_or(0, |cuts| retained_frames(b, rate, cuts).map(|r| r.len()).sum());
        let output = cuts.as_ref().map_or(0, |cuts| edited_len(b, rate, cuts));
        // Intersect with the original selection. The two temporary trims are not user edits.
        let mut removed = self.reading.cuts().iter().filter_map(|cut| {
            let [from, to] = frames(entry, [cut[0].max(span[0]), cut[1].min(span[1])])?;
            Some(format!("{from}..{to}"))
        });
        let mut ranges = removed.by_ref().take(3).collect::<Vec<_>>();
        let more = removed.count();
        if more > 0 {
            ranges.push(format!("+{more} more"));
        }
        let detail = if ranges.is_empty() { String::new() } else { format!(" · Cut {}", ranges.join(", ")) };
        Some(format!(
            "{label} · Original {}–{} · frames {a}..{b} at {rate} Hz{detail} · Edited copy {output} frames ({} cut, {} overlapped)",
            clock(span[0]),
            clock(span[1]),
            b - a - kept,
            kept - output
        ))
    }
}

pub(super) fn panel(app: &MicApp, window: &Window, cx: &mut Context<MicApp>) -> Option<Div> {
    let state = &app.reading.chapters;
    if !state.open {
        return None;
    }
    let selected = app.time_link();
    let named = state.saved.as_ref().map(|s| &s.bookmarks_v1);
    let mut row = div().flex().flex_wrap().gap_2().items_center();
    if !state.timeline.is_empty() {
        let choices = state
            .timeline
            .iter()
            .map(|chapter| {
                let title = named.and_then(|n| n.get(&chapter.link)).unwrap_or(&chapter.title);
                (format!("{}  {title}", chapter.at).into(), Some(&chapter.link) == selected.as_ref())
            })
            .collect();
        row = row.child(menu(app, "chapter-list", format!("Chapters ({})", state.timeline.len()), choices, cx, |app, i, _| {
            if let Some(key) = app.reading.chapters.timeline.get(i).map(|c| c.link.clone()) {
                app.follow_link(&key);
            }
        }));
    }
    if let Some(names) = named.filter(|n| !n.is_empty()) {
        let choices = names.iter().map(|(key, label)| (label.clone().into(), Some(key) == selected.as_ref())).collect();
        row = row.child(menu(app, "bookmarks", "Bookmarks", choices, cx, |app, i, _| {
            if let Some(key) = app.reading.chapters.saved.as_ref().and_then(|s| s.bookmarks_v1.keys().nth(i)).cloned() {
                app.follow_link(&key);
            }
        }));
    }
    row = row.child(button("open-time-link", None, "Paste time link", Look::Quiet, cx, |app, _, cx| {
        app.follow_link(&cx.read_from_clipboard().and_then(|item| item.text()).unwrap_or_default());
        cx.notify();
    }));
    if selected.is_some() {
        row = row.child(copy_button(app, "copy-time-link", "Copy time link", Look::Quiet, cx, |app| app.time_link().unwrap_or_default()));
        if named.is_some() && state.pending.is_none() {
            row = row.child(app.text_field("bookmark-label", InputField::Bookmark, "Bookmark name", px(180.), window, cx)).child(button(
                "save-bookmark",
                None,
                "Save bookmark",
                Look::Quiet,
                cx,
                |app, _, cx| app.accept(InputField::Bookmark, cx),
            ));
        }
    }
    let mut panel = div().flex().flex_col().gap_1().child(super::clip_actions(row, app, cx)).children(state.message.clone().map(note));
    if state.pending.is_some() {
        panel = panel.child(note("Updating bookmarks…"));
    }
    Some(panel.child(note(app.clip_preview().unwrap_or_else(|| "Pick a chapter or select words to preview a clip.".into()))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use xdm100_core::words::{Said, Word};

    fn entry() -> RecordingEntry {
        RecordingEntry {
            id: "rec-42".into(),
            name: "Orchard".into(),
            dir: "/private/take".into(),
            mix_file: "/private/mix.wav".into(),
            track_files: vec![],
            created_unix: 42,
            duration_secs: 3600.,
            tracks: Default::default(),
            sample_rate: 48_000,
            markers: vec![],
            voice_file: None,
            loudness: None,
            levelled_db: None,
            peaks: vec![],
        }
    }

    fn word(start: f64, end: f64) -> Word {
        Word { start, end, text: "Pear".into() }
    }

    #[test]
    fn overlapping_paragraphs_do_not_invent_a_pause_and_a_single_frame_survives() {
        let text = Transcript {
            said: vec![
                Said { who: None, words: vec![word(1., 2.), word(5., 6.)] },
                Said { who: None, words: vec![word(1.9, 5.2)] },
                Said { who: None, words: vec![word(20.000_001, 20.000_023)] },
            ],
            cuts: vec![[2., 4.], [7., 19.]],
        };
        let entry = entry();
        let chapters = timeline(&text, &entry);
        assert_eq!(chapters.len(), 2);
        assert_eq!(chapters[0].link, "xdm100:rec-42:48000:48000:288000:0:0:1:0");
        assert_eq!(chapters[1].link, "xdm100:rec-42:48000:960000:960001:2:0:2:0");
        assert_eq!(resolve(&text, &entry, &chapters[1].link), Some(((2, 0), (2, 0))));
        assert!(frames(&entry, [1., 1.000_001]).is_none());
    }

    #[test]
    fn links_need_the_same_take_rate_word_indexes_and_original_frames() {
        let mut entry = entry();
        let text = Transcript { said: vec![Said { who: None, words: vec![word(1., 2.)] }], cuts: vec![] };
        let key = &timeline(&text, &entry)[0].link;
        for bad in [
            "file:///private/mix.wav".into(),
            key.replace("rec-42", "rec-43"),
            key.replace("48000", "44100"),
            key.replace("96000", "96001"),
            format!("{key}0"),
            format!("{key}:/etc"),
            format!("{key}18446744073709551615"),
        ] {
            assert!(resolve(&text, &entry, &bad).is_none());
        }
        entry.id = "/private/take".into();
        assert!(timeline(&text, &entry).is_empty());
    }

    #[test]
    fn an_hour_of_pause_edits_has_no_drift() {
        let entry = entry();
        let mut text = Transcript { said: vec![], cuts: vec![] };
        for n in 0..360 {
            let at = f64::from(n * 10);
            let words = (0..30)
                .map(|i| {
                    let start = at + f64::from(i) * 0.25 + 0.000_017;
                    word(start, start + 0.125)
                })
                .collect();
            text.said.push(Said { who: None, words });
        }
        text.cuts = text.long_pauses();
        assert_eq!(text.cuts.len(), 359);
        let start = Instant::now();
        let chapters = timeline(&text, &entry);
        let built = start.elapsed();
        assert_eq!(chapters.len(), 360);
        for (i, chapter) in chapters.iter().enumerate() {
            assert_eq!(resolve(&text, &entry, &chapter.link), Some(((i, 0), (i, 29))));
            let a = i * 480_000;
            assert_eq!(chapter.link, format!("xdm100:rec-42:48000:{a}:{}:{i}:0:{i}:29", a + 354_000));
        }
        println!("10,800 words, 359 pauses, 360 chapters: build {built:?}, build + resolve all {:?}", start.elapsed());
        text.cuts.clear();
        for (original, edited) in timeline(&text, &entry).iter().zip(chapters) {
            assert_eq!(original.link, edited.link);
        }
    }
}
