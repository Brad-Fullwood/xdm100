//! Speech to text in the service: the model, transcripts of recordings, and dictation. Everything
//! slow runs on threads that report through one [`WordsState`].
mod dictation;
mod download;
mod said;
mod speech;
mod transcribe;

use anyhow::{Context, Result};
use speech::Speech;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{Receiver, Sender, channel},
    },
    thread,
};
use xdm100_core::{
    ipc::{Event, Request, RequestId},
    recording::{RecordingEntry, checked_recording_dir, recordings_dir},
    said::Query,
    transcript::{leave_out, spell},
    words::{Dictation, Model, TextFormat, Transcript, WordsSettings, WordsState},
};

const NO_MODEL: &str = "Download the speech model first, on the Dictation page.";

/// What the threads share.
struct Shared {
    state: Mutex<WordsState>,
    settings: Mutex<WordsSettings>,
    speech: Speech,
    muted: AtomicBool,
    /// The number of the last dictation. An earlier one may still be typing its last words.
    session: AtomicUsize,
    /// Held while a transcript file is read and written.
    files: Mutex<()>,
    /// Held while the folder of the model changes.
    folder: Mutex<()>,
    events: Sender<Event>,
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, WordsState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn settings(&self) -> WordsSettings {
        self.settings.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

/// Work with transcript files, done in the order it was asked for.
enum FileJob {
    Get(PathBuf),
    SetCuts(PathBuf, Vec<[f64; 2]>, Option<RequestId>),
    Save(Option<RequestId>, PathBuf, PathBuf, TextFormat, Option<Vec<[f64; 2]>>),
    Find(Query),
}

pub struct Words {
    shared: Arc<Shared>,
    model: PathBuf,
    events: Receiver<Event>,
    files: Sender<FileJob>,
    /// Tells the transcript thread that the queue has changed.
    queue: Sender<()>,
    stop_download: Arc<AtomicBool>,
    dictation: Option<dictation::Session>,
    finished: Receiver<PathBuf>,
}

impl Words {
    pub fn start(settings: &WordsSettings) -> Result<Self> {
        let recordings = recordings_dir()?;
        let model = recordings.parent().context("no data folder")?.join("models").join(download::NAME);
        Self::start_in(settings, model)
    }

    fn start_in(settings: &WordsSettings, model: PathBuf) -> Result<Self> {
        let (events_tx, events) = channel();
        let shared = Arc::new(Shared {
            state: Mutex::new(WordsState { model: download::found(&model), ..WordsState::default() }),
            settings: Mutex::new(settings.clone()),
            speech: Speech::new(model.clone()),
            muted: AtomicBool::new(false),
            session: AtomicUsize::new(0),
            files: Mutex::default(),
            folder: Mutex::default(),
            events: events_tx,
        });
        let (files, jobs) = channel();
        thread::spawn({
            let shared = shared.clone();
            move || {
                let mut kept = said::Kept::default();
                jobs.into_iter().for_each(|job| file_job(&shared, &mut kept, job));
            }
        });
        let (queue, wake) = channel();
        thread::spawn({
            let shared = shared.clone();
            move || wake.into_iter().for_each(|()| transcribe::work(&shared))
        });
        Ok(Self {
            shared,
            model,
            events,
            files,
            queue,
            stop_download: Arc::default(),
            dictation: None,
            finished: xdm100_audio::recorder::finished_recordings(),
        })
    }

    pub fn state(&self) -> WordsState {
        self.shared.state().clone()
    }

    pub fn event(&self) -> Option<Event> {
        self.events.try_recv().ok()
    }

    pub fn set(&self, settings: &WordsSettings) {
        *self.shared.settings.lock().unwrap_or_else(|e| e.into_inner()) = settings.clone();
    }

    pub fn tick(&mut self, muted: bool) {
        self.shared.muted.store(muted, Ordering::Relaxed);
        self.shared.speech.rest();
        // A short take can start and finish between two service polls.
        while let Ok(dir) = self.finished.try_recv() {
            if self.shared.settings().transcribe_new && self.shared.state().model == Model::Ready {
                self.handle(Request::Transcribe(dir));
            }
        }
    }

    pub fn forget_recording(&mut self, dir: &Path) {
        self.handle(Request::StopTranscript(dir.to_owned()));
        self.shared.state().failed.take_if(|(failed, _)| failed == dir);
    }

    pub fn handle(&mut self, request: Request) {
        match request {
            Request::DownloadModel => self.download(),
            Request::RemoveModel => self.remove(),
            Request::Dictate(on) => self.dictate(on),
            Request::ClearWords => {
                let mut state = self.shared.state();
                state.earlier.clear();
                // Words that are still coming in would bring the old ones back.
                if state.dictation == Dictation::Off {
                    state.last_words.clear();
                }
            }
            Request::SetPassage { at, text } => self.shared.state().set_passage(at, &text),
            Request::Transcribe(dir) => {
                let mut state = self.shared.state();
                if state.model != Model::Ready {
                    state.failed = Some((dir, NO_MODEL.into()));
                    return;
                }
                state.failed.take_if(|(failed, _)| *failed == dir);
                let busy = state.working.as_ref().is_some_and(|(working, _)| *working == dir);
                if !busy && !state.waiting.contains(&dir) {
                    state.waiting.push(dir);
                }
                let _ = self.queue.send(());
            }
            Request::StopTranscript(dir) => {
                let mut state = self.shared.state();
                state.waiting.retain(|waiting| *waiting != dir);
                state.working.take_if(|(working, _)| *working == dir);
            }
            Request::GetTranscript(dir) => self.file(FileJob::Get(dir)),
            Request::SetCuts { dir, cuts, edit } => self.file(FileJob::SetCuts(dir, cuts, edit)),
            Request::SaveTranscript { dir, output, format, cuts } => {
                self.save_copy(None, dir, output, format, cuts);
            }
            Request::FindSaid(query) => self.file(FileJob::Find(query)),
            _ => {}
        }
    }

    pub fn save_copy(&self, id: Option<RequestId>, dir: PathBuf, output: PathBuf, format: TextFormat, cuts: Option<Vec<[f64; 2]>>) {
        self.file(FileJob::Save(id, dir, output, format, cuts));
    }

    fn file(&self, job: FileJob) {
        let _ = self.files.send(job);
    }

    fn download(&mut self) {
        {
            let mut state = self.shared.state();
            if matches!(state.model, Model::Ready | Model::Downloading { .. }) {
                return;
            }
            state.model = Model::Downloading { done: 0, total: download::total() };
        }
        let stop = Arc::new(AtomicBool::new(false));
        self.stop_download = stop.clone();
        let (shared, model) = (self.shared.clone(), self.model.clone());
        thread::spawn(move || {
            let _held = shared.folder.lock();
            let result = download::fetch(&model, &stop, |done| {
                let mut state = shared.state();
                if !stop.load(Ordering::Relaxed) {
                    state.model = Model::Downloading { done, total: download::total() };
                }
            });
            let mut state = shared.state();
            // After a stop the state is that of the next request.
            if !stop.load(Ordering::Relaxed) {
                state.model = match result {
                    Ok(()) => Model::Ready,
                    Err(e) => Model::Failed(format!("{e:#}")),
                };
            }
        });
    }

    /// Stops a download, which can go on from there later. Otherwise deletes the model.
    fn remove(&mut self) {
        let mut state = self.shared.state();
        if let Model::Downloading { .. } = state.model {
            self.stop_download.store(true, Ordering::Relaxed);
            state.model = Model::Failed(download::PAUSED.into());
            return;
        }
        state.model = Model::Missing;
        state.waiting.clear();
        state.working = None;
        drop(state);
        self.dictate(false);
        let (shared, model) = (self.shared.clone(), self.model.clone());
        thread::spawn(move || {
            let _held = shared.folder.lock();
            shared.speech.stop();
            if let Err(e) = fs::remove_dir_all(&model)
                && model.exists()
            {
                shared.state().model = Model::Failed(format!("The model could not be deleted: {e}"));
            }
        });
    }

    fn dictate(&mut self, on: bool) {
        if on {
            if self.shared.state().model != Model::Ready {
                self.shared.state().notice = Some(NO_MODEL.into());
            } else if self.dictation.as_ref().is_none_or(|session| session.ended()) {
                self.dictation = Some(dictation::Session::start(&self.shared));
            }
        } else if let Some(session) = self.dictation.take() {
            session.stop();
        }
    }
}

fn file_job(shared: &Shared, kept: &mut said::Kept, job: FileJob) {
    match job {
        FileJob::Get(dir) => {
            let event = match load(shared, &dir) {
                Ok(transcript) => Event::Transcript { dir, transcript },
                Err(e) => Event::TranscriptError { dir, error: format!("{e:#}") },
            };
            let _ = shared.events.send(event);
        }
        FileJob::SetCuts(dir, cuts, edit) => {
            let _held = shared.files.lock();
            let error = set_cuts(&dir, &cuts).err().map(|e| format!("{e:#}"));
            if let Some(edit) = edit {
                let _ = shared.events.send(Event::CutsSaved { dir, edit, error });
            } else if let Some(error) = error {
                eprintln!("could not save transcript edits: {error}");
            }
        }
        FileJob::Save(id, dir, output, format, cuts) => {
            let result = save_text(shared, &dir, &output, format, cuts.as_deref());
            let (output, error) = match result {
                Ok(()) => (Some(output), None),
                Err(e) => (None, Some(format!("{e:#}"))),
            };
            let _ = shared.events.send(Event::ExportResult { id, output, error });
        }
        FileJob::Find(query) => {
            let found = kept.find(query, &shared.settings().vocabulary, |dir| load(shared, dir));
            let _ = shared.events.send(Event::FoundSaid(found));
        }
    }
}

fn transcript_file(dir: &Path) -> Result<PathBuf> {
    Ok(checked_recording_dir(dir)?.join("transcript.json"))
}

fn read(dir: &Path) -> Result<Option<Transcript>> {
    let path = transcript_file(dir)?;
    match fs::read(&path) {
        Ok(text) => Ok(Some(serde_json::from_slice(&text)?)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

fn write(dir: &Path, transcript: &Transcript) -> Result<()> {
    let path = transcript_file(dir)?;
    let part = path.with_extension("part");
    fs::write(&part, serde_json::to_vec(transcript)?)?;
    Ok(fs::rename(&part, &path)?)
}

/// The file has the words as they were heard, so names added to the vocabulary later count too.
fn load(shared: &Shared, dir: &Path) -> Result<Option<Transcript>> {
    let mut transcript = read(dir)?;
    let vocabulary = shared.settings().vocabulary;
    for said in transcript.iter_mut().flat_map(|t| &mut t.said) {
        said.words = spell(std::mem::take(&mut said.words), &vocabulary);
    }
    Ok(transcript)
}

fn set_cuts(dir: &Path, cuts: &[[f64; 2]]) -> Result<()> {
    let mut transcript = read(dir)?.context("no transcript")?;
    transcript.cuts = leave_out(&[], cuts);
    write(dir, &transcript)
}

fn save_text(shared: &Shared, dir: &Path, output: &Path, format: TextFormat, cuts: Option<&[[f64; 2]]>) -> Result<()> {
    let mut transcript = load(shared, dir)?.context("this recording has no transcript")?;
    // An edit may still be unsaved or another window may have saved different cuts.
    // An explicit empty list means the user has restored all words.
    if let Some(cuts) = cuts {
        transcript.cuts = leave_out(&[], cuts);
    }
    let entry: RecordingEntry =
        serde_json::from_slice(&fs::read(checked_recording_dir(dir)?.join("recording.json"))?)?;
    xdm100_audio::export::export_text(&transcript_file(dir)?, output, &transcript.to_text(&entry.name, format))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};
    use xdm100_audio::recorder::Recorder;

    #[test]
    fn auto_transcribe_a_take_between_two_polls_once() -> Result<()> {
        let root = tempfile::tempdir()?;
        let dir = root.path();
        let mut words = Words::start_in(&WordsSettings { transcribe_new: true, ..Default::default() }, dir.join("absent"))?;
        // Disconnect the speech worker. Inspect the queue without starting a model.
        let (queue, queued) = channel();
        words.queue = queue;
        words.shared.state().model = Model::Ready;
        for (name, original, gap, capture) in [
            ("fresh", 0, 0, true), ("stale", 4800, 0, false),
            ("padding", 4800, 4800, false), ("continued", 4800, 4800, true),
        ] {
            let dir = dir.join(name);
            let mix = dir.join("mix.wav");
            xdm100_audio::export::write_wav_stereo(&mix, &vec![[0.2; 2]; original], 48000, 24)?;
            let meta = serde_json::json!({
                "id": "rec-1", "name": "Synthetic", "dir": dir, "mix_file": mix, "track_files": [],
                "created_unix": 1, "duration_secs": 0.0, "tracks": "stereo", "sample_rate": 48000,
            });
            fs::write(dir.join("recording.json"), meta.to_string())?;
            words.tick(false);
            let mut rec = Recorder::new();
            rec.resume(&dir)?;
            if original > 0 {
                rec.restart_gap(gap)?;
            }
            if gap > 0 {
                rec.push_padding(4800);
            }
            if capture {
                rec.push_mix(&[[0.2; 2]; 4800]);
            }
            let generation = xdm100_audio::recorder::analysis_generation();
            rec.stop(false)?;
            let deadline = Instant::now() + Duration::from_secs(5);
            while generation == xdm100_audio::recorder::analysis_generation() {
                assert!(Instant::now() < deadline);
                thread::sleep(Duration::from_millis(5));
            }
            words.tick(false);
            assert_eq!(words.state().waiting.contains(&dir), capture, "{name}");
            words.forget_recording(&dir);
            words.tick(false);
            assert_eq!(queued.try_iter().count(), usize::from(capture), "{name}");
            assert!(!words.state().waiting.contains(&dir));
        }
        Ok(())
    }
}
