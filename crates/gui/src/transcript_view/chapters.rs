//! Local references into the original words. A link is data for this open transcript,
//! never a path, a command, or a request to start playback.
use super::{InputField, Look, MicApp, Place, Reading, RecordingEntry, Shown, Transcript, button, clock, copy_button, menu, note};
use anyhow::{Result, ensure};
use gpui::{Context, Div, ListOffset, Window, div, prelude::*, px};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    io::Seek,
    path::{Path, PathBuf},
    rc::Rc,
    time::Instant,
};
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
    refresh_requested: bool,
    draft: Option<(String, String)>,
    message: Option<String>,
    audio: Option<Audio>,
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

/// A transcript can extend beyond the last sample. Use the same header and
/// frame rounding as WavFrames and the streaming exporter, not recording.json.
struct Audio {
    id: String,
    mix_file: PathBuf,
    sample_rate: u32,
    len: usize,
}

impl Audio {
    fn read(root: &Path, entry: &RecordingEntry) -> Result<Self> {
        let path = &entry.mix_file;
        ensure!(entry.dir.parent() == Some(root) && fs::symlink_metadata(&entry.dir)?.is_dir());
        ensure!(path.parent() == Some(&entry.dir) && fs::symlink_metadata(path)?.is_file());
        let wav = hound::WavReader::open(path)?;
        let spec = wav.spec();
        ensure!((1..=768_000).contains(&spec.sample_rate) && matches!(spec.channels, 1 | 2));
        ensure!(matches!(
            (spec.sample_format, spec.bits_per_sample),
            (hound::SampleFormat::Float, 32) | (hound::SampleFormat::Int, 16 | 24 | 32)
        ));
        let len = wav.duration() as usize;
        let bytes = u64::from(wav.len()) * u64::from(spec.bits_per_sample / 8);
        let mut file = wav.into_inner();
        ensure!(file.stream_position()? + bytes <= file.get_ref().metadata()?.len());
        Ok(Self { id: entry.id.clone(), mix_file: path.clone(), sample_rate: spec.sample_rate, len })
    }

    fn bound(&self, [start, end]: [f64; 2]) -> Option<[f64; 2]> {
        frames(self, [start, end])?;
        let rate = f64::from(self.sample_rate);
        let mut eof = self.len as f64 / rate;
        // The IPC takes seconds. Dividing and flooring again must not lose the last frame.
        if (eof * rate) < self.len as f64 {
            eof = eof.next_up();
        }
        Some([start, end.min(eof)])
    }
}

fn frames(entry: &Audio, span: [f64; 2]) -> Option<[usize; 2]> {
    let [a, b] = span.map(|t| ((t * f64::from(entry.sample_rate)) as usize).min(entry.len));
    (a < b).then_some([a, b])
}

fn link(entry: &Audio, span: [f64; 2], ((r, i), (s, j)): Selection) -> Option<String> {
    let id = &entry.id;
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
        return None;
    }
    let [a, b] = frames(entry, span)?;
    Some(format!("xdm100:{id}:{}:{a}:{b}:{r}:{i}:{s}:{j}", entry.sample_rate))
}

fn resolve(text: &Transcript, entry: &Audio, raw: &str) -> Option<Selection> {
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
fn timeline(text: &Transcript, entry: &Audio) -> Vec<Chapter> {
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
    fn clip_audio(&self) -> Option<&Audio> {
        let audio = self.reading.chapters.audio.as_ref()?;
        let entry = self.recording()?;
        (entry.id == audio.id && entry.mix_file == audio.mix_file).then_some(audio)
    }

    pub(crate) fn clip_span(&self) -> Option<[f64; 2]> {
        self.clip_audio()?.bound(self.reading.selection()?)
    }

    pub(crate) fn clip_names_ready(&self) -> bool {
        self.reading.chapters.pending.is_none()
    }

    pub(crate) fn clip_bounds(&self) -> Option<(usize, u32)> {
        let audio = self.clip_audio()?;
        Some((audio.len, audio.sample_rate))
    }

    fn time_link(&self) -> Option<String> {
        let reading = &self.reading;
        if reading.shown != Shown::Everything {
            return None;
        }
        link(self.clip_audio()?, reading.selection()?, reading.chosen?)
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
        let (Some(text), Some(entry)) = (&self.reading.transcript, self.clip_audio()) else { return };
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

    pub(super) fn load_chapters(&mut self, cx: &mut Context<Self>) {
        self.reading.chapters = Chapters::default();
        if self.reading.transcript.is_some() {
            self.bookmark_io(None, cx);
        }
    }

    fn bookmark_io(&mut self, change: Option<(Bookmarks, String, String)>, cx: &mut Context<Self>) {
        let Some(entry) = self.recording().cloned() else { return };
        let saving = change.is_some();
        let load_audio = !saving && self.clip_audio().is_none();
        let state = &mut self.reading.chapters;
        if !saving {
            // Another window may have renamed a bookmark. Keep any local draft.
            state.saved = None;
        }
        if state.pending.is_some() {
            // A read already in flight may predate this opening. Serialize it with saves.
            state.refresh_requested |= !saving;
            return;
        }
        let token = Rc::new(());
        state.pending = Some(token.clone());
        state.message = None;
        let root = recordings_dir();
        #[cfg(test)]
        let root = self.reading.library_root.clone().map(Ok).unwrap_or(root);
        #[cfg(test)]
        let mock = self.reading.mock_frames;
        let work = cx.background_spawn(async move {
            let audio = if !load_audio {
                None
            } else {
                let read = || Audio::read(root.as_ref().ok()?, &entry).ok();
                #[cfg(test)]
                let read = || {
                    mock.map(|len| Audio { id: entry.id.clone(), mix_file: entry.mix_file.clone(), sample_rate: entry.sample_rate, len })
                        .or_else(read)
                };
                read()
            };
            let saved = root.and_then(|root| bookmarks(&root, &entry, change));
            (audio, saved, entry)
        });
        cx.spawn(async move |this, cx| {
            let (audio, result, entry) = work.await;
            let _ = this.update(cx, |app, cx| {
                let same = app.recording().is_some_and(|e| e.dir == entry.dir && e.id == entry.id && e.mix_file == entry.mix_file);
                let state = &mut app.reading.chapters;
                if !state.pending.as_ref().is_some_and(|n| Rc::ptr_eq(n, &token)) {
                    return;
                }
                if !same {
                    *state = Chapters::default();
                    cx.notify();
                    return;
                }
                state.pending = None;
                if load_audio {
                    state.audio = audio;
                    if state.open {
                        state.timeline = app
                            .reading
                            .transcript
                            .as_ref()
                            .zip(state.audio.as_ref())
                            .map(|(text, audio)| timeline(text, audio))
                            .unwrap_or_default();
                    }
                }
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
                if std::mem::take(&mut state.refresh_requested) {
                    app.bookmark_io(None, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn toggle_chapters(&mut self, cx: &mut Context<Self>) {
        self.reading.chapters.open ^= true;
        if self.reading.chapters.open {
            if let (Some(text), Some(audio)) = (&self.reading.transcript, self.clip_audio()) {
                self.reading.chapters.timeline = timeline(text, audio);
            }
            self.bookmark_io(None, cx);
        }
        cx.notify();
    }

    pub(crate) fn clip_preview(&self) -> Option<String> {
        let entry = self.recording()?;
        let audio = self.clip_audio()?;
        let span = self.clip_span()?;
        let [a, b] = frames(audio, span)?;
        let rate = audio.sample_rate;
        let label = self.clip_label().unwrap_or_else(|| entry.name.clone());
        let cuts = self.clip_cuts(span);
        let kept: usize = cuts.as_ref().map_or(0, |cuts| retained_frames(b, rate, cuts).map(|r| r.len()).sum());
        let output = cuts.as_ref().map_or(0, |cuts| edited_len(b, rate, cuts));
        // Intersect with the original selection. The two temporary trims are not user edits.
        let mut removed = self.reading.cuts().iter().filter_map(|cut| {
            let [from, to] = frames(audio, [cut[0].max(span[0]), cut[1].min(span[1])])?;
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
    if state.pending.is_none() && app.clip_audio().is_none() {
        return Some(panel.child(note("Could not read the recording’s WAV header. Reopen Chapters to retry.")));
    }
    Some(panel.child(note(app.clip_preview().unwrap_or_else(|| "Pick a chapter or select words to preview a clip.".into()))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use xdm100_core::words::{Said, Word};

    fn entry() -> Audio {
        Audio { id: "rec-42".into(), mix_file: "/private/mix.wav".into(), sample_rate: 48_000, len: 3600 * 48_000 }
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
    fn wav_bounds_preserve_the_last_frame_when_seconds_round_down() {
        let mut audio = entry();
        audio.len = 27;
        let span = audio.bound([26.5 / 48_000., 0.1]).unwrap();
        assert_eq!(frames(&audio, span), Some([26, 27]));
        assert_eq!(edited_len(audio.len, audio.sample_rate, &[[0., span[0]], [span[1], 1.]]), 1);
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
