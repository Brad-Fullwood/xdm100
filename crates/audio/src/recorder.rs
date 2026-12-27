//! Non-blocking stereo and multitrack WAV recorder + built-in audition player.
#[cfg(test)]
mod lab;

use crate::{
    dsp::SAMPLE_RATE,
    export::{Limiter, Loudness, gain_towards},
    stretch::Stretch,
    wav::WavFrames,
};
use anyhow::{Context, Result};
use hound::{SampleFormat, WavSpec, WavWriter};
use std::{
    collections::BTreeMap,
    fs::File,
    io::BufWriter,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, mpsc::{Receiver, Sender, SyncSender, TryRecvError, channel, sync_channel}},
    thread::{self, JoinHandle},
    time::{SystemTime, UNIX_EPOCH},
};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use xdm100_core::{
    mixer::{Source, Tracks},
    recording::{
        Marker, PEAKS, RecorderState, RecordingEntry, delete_recording, lock_recording, recordings_dir, save_recording_meta,
    },
};

/// Not the key of any channel.
const VOICE: &str = "/voice";

/// The recording in this folder.
pub fn load(dir: &Path) -> Result<RecordingEntry> {
    let saved = std::fs::read_to_string(dir.join("recording.json")).context("This recording is gone")?;
    Ok(serde_json::from_str(&saved)?)
}

enum RecMsg {
    Mix(Vec<[f32; 2]>),
    Track(String, Vec<[f32; 2]>),
    Padding(usize),
    Gap(usize, Sender<hound::Result<()>>),
    Stop,
}

struct ActiveSession {
    entry: RecordingEntry,
    /// Both normal recordings and call notes own their directory until finalisation.
    _directory: Arc<File>,
    tx: SyncSender<RecMsg>,
    /// Ends with the first thing that could not be written, such as a full disk.
    worker: JoinHandle<Option<String>>,
    frames_written: u64,
    /// Only mix frames accepted from this capture can start a new transcription.
    captured: bool,
    /// Position of the first queue overrun, in mix frames.
    dropped_at: Option<u64>,
    /// How many frames fit in the fullest of its files.
    room: u64,
}

type Wav = WavWriter<BufWriter<File>>;

/// Hound appends at the declared data end, even if a crash left more PCM or a short file.
/// Check both lengths without opening a writer, whose destructor would update the header.
fn resume_frames(path: &Path) -> Result<u32> {
    use std::{io::Seek, os::unix::fs::MetadataExt};

    let meta = path.symlink_metadata()?;
    anyhow::ensure!(meta.is_file() && meta.nlink() == 1, "Cannot resume a linked recording");
    let mut file = File::open(path)?;
    let riff = hound::read_wave_header(&mut file)?;
    file.rewind()?;
    let wav = hound::WavReader::new(file)?;
    let spec = wav.spec();
    anyhow::ensure!(
        spec.sample_rate == SAMPLE_RATE as u32 && spec.sample_format == SampleFormat::Int
            && matches!(spec.channels, 1 | 2) && matches!(spec.bits_per_sample, 16 | 24),
        "Unsupported recording format"
    );
    let frames = wav.duration();
    let bytes = u64::from(wav.len()) * u64::from(spec.bits_per_sample / 8);
    let start = wav.into_inner().stream_position()?;
    anyhow::ensure!(riff == meta.len() && start + bytes == meta.len(), "The WAV length disagrees with its header");
    Ok(frames)
}

impl ActiveSession {
    fn new(entry: RecordingEntry, directory: File, mut mix: Wav, mut tracks: BTreeMap<String, Wav>, most: u64) -> Self {
        let frames_written = u64::from(mix.duration());
        let frame = |w: &Wav| u64::from(w.spec().channels) * u64::from(w.spec().bits_per_sample / 8);
        let room = most / tracks.values().chain([&mix]).map(frame).max().unwrap_or(1);
        let (tx, rx) = sync_channel::<RecMsg>(256);
        // Dropping the recorder disconnects the queue. The writer may still be draining it.
        let directory = Arc::new(directory);
        let writing = directory.clone();
        let worker = thread::spawn(move || {
            let _directory = writing;
            let mut failed: Option<String> = None;
            let mut note = |done: hound::Result<()>| {
                if let Err(e) = done {
                    failed.get_or_insert_with(|| e.to_string());
                }
            };
            let write_frames = |w: &mut Wav, frames: &[[f32; 2]]| {
                let spec = w.spec();
                let full = ((1i64 << (spec.bits_per_sample - 1)) - 1) as f32;
                for frame in frames {
                    for s in &frame[..usize::from(spec.channels)] {
                        w.write_sample((s.clamp(-1.0, 1.0) * full) as i32)?;
                    }
                }
                Ok(())
            };
            let mut unsaved = 0;
            while let Ok(msg) = rx.recv() {
                match msg {
                    RecMsg::Mix(frames) => {
                        note(write_frames(&mut mix, &frames));
                        unsaved += frames.len();
                    }
                    RecMsg::Track(key, frames) => {
                        if let Some(w) = tracks.get_mut(&key) {
                            note(write_frames(w, &frames));
                        }
                    }
                    RecMsg::Padding(count) => {
                        let silence = vec![[0.0; 2]; count];
                        for w in tracks.values_mut().chain([&mut mix]) {
                            note(write_frames(w, &silence));
                        }
                        unsaved += count;
                    }
                    RecMsg::Gap(mut left, done) => {
                        // One command keeps all files in step. Sending every slot separately
                        // can overflow the live audio queue during a long restart.
                        let silence = vec![[0.0; 2]; SAMPLE_RATE as usize];
                        while left > 0 {
                            let frames = &silence[..left.min(silence.len())];
                            for w in tracks.values_mut().chain([&mut mix]) {
                                if let Err(e) = write_frames(w, frames).and_then(|_| w.flush()) {
                                    let why = e.to_string();
                                    let _ = done.send(Err(e));
                                    return Some(why);
                                }
                            }
                            left -= frames.len();
                        }
                        unsaved = 0;
                        let _ = done.send(Ok(()));
                    }
                    RecMsg::Stop => break,
                }
                // A crash loses no more than the last second.
                if unsaved >= SAMPLE_RATE as usize {
                    unsaved = 0;
                    note(mix.flush());
                    tracks.values_mut().for_each(|w| note(w.flush()));
                }
            }
            note(mix.finalize());
            for (_, w) in tracks {
                note(w.finalize());
            }
            failed
        });
        Self { entry, _directory: directory, tx, worker, frames_written, captured: false, dropped_at: None, room }
    }

    fn enqueue(&mut self, msg: RecMsg) -> bool {
        if self.tx.try_send(msg).is_err() {
            self.dropped_at.get_or_insert(self.frames_written);
            return false;
        }
        true
    }

    /// Finalises the files. See [`Recorder::stop`].
    fn finish(mut self, auto_level: bool) -> Result<Option<RecordingEntry>> {
        let _ = self.tx.send(RecMsg::Stop);
        let failed = self.worker.join().unwrap_or_else(|_| Some("The recording writer stopped unexpectedly".into()));
        // Deleted while it was made: saving the entry would put an empty folder back.
        if !self.entry.dir.join("recording.json").exists() {
            return Ok(None);
        }
        keep_name(&mut self.entry);
        // With sound missing the length is not what was counted: left at 0, it is taken from the file when that is
        // looked at.
        let counted = self.frames_written as f64 / SAMPLE_RATE as f64;
        self.entry.duration_secs = if failed.is_some() { 0.0 } else { counted };
        if let Some(at) = self.dropped_at {
            self.entry.markers.push(Marker {
                time_secs: at as f64 / SAMPLE_RATE as f64,
                label: "Audio missing · the recording writer could not keep up".into(),
            });
        }
        let saved = save_recording_meta(&self.entry);
        // On a full disk this fails too, and the reason below says more.
        if failed.is_none() {
            saved?;
        }
        let entry = self.entry.clone();
        let complete = failed.is_none() && self.dropped_at.is_none() && self.captured;
        thread::spawn(move || {
            let dir = self.entry.dir.clone();
            if analyse_recording(self.entry, auto_level && complete).is_ok() {
                if complete && let Some(tx) = FINISHED.lock().unwrap().as_ref() {
                    let _ = tx.send(dir);
                }
                recordings_changed();
            }
        });
        if let Some(why) = failed {
            anyhow::bail!("Not all of this recording could be saved: {why}. Is the disk full? What was saved is in the Library.");
        }
        anyhow::ensure!(
            self.dropped_at.is_none(),
            "Audio was dropped because the recording writer could not keep up. What was saved is in the Library."
        );
        Ok(Some(entry))
    }
}

/// "Stock count" goes on in "Stock count, part 2", and that in "Stock count, part 3".
fn next_part(name: &str) -> String {
    let numbered = name.rsplit_once(", part ").and_then(|(name, part)| Some((name, part.parse::<u32>().ok()?)));
    let (name, part) = numbered.unwrap_or((name, 1));
    format!("{name}, part {}", part.saturating_add(1))
}

/// It may have been renamed since it started.
fn keep_name(entry: &mut RecordingEntry) {
    if let Ok(saved) = load(&entry.dir) {
        entry.name = saved.name;
    }
}

struct Opening {
    request: Arc<PathBuf>,
    /// A take may start and finish before the disk replies.
    allow_clip: bool,
}

pub struct Recorder {
    active: Option<ActiveSession>,
    /// Everything recorded is a voice: one channel, and tracks of 16 bits.
    pub voices: bool,
    pub audition: Option<AuditionPlayer>,
    /// Identity of the latest background open, including when the same file is requested twice.
    opening: Option<Opening>,
    /// How fast recordings play: 1 as they were spoken.
    speed: f64,
    /// The bytes of sound one file may hold.
    most: u64,
}

/// A WAV file counts its bytes in 32 bits, which is a little over four hours of stereo. The rest is for the header and
/// for what is written before somebody looks.
const MOST: u64 = u32::MAX as u64 - 4_000_000;

impl Default for Recorder {
    fn default() -> Self {
        Self::new()
    }
}

impl Recorder {
    pub fn new() -> Self {
        Self {
            active: None,
            voices: false,
            audition: None,
            opening: None,
            speed: 1.0,
            most: MOST,
        }
    }

    pub fn is_recording(&self) -> bool {
        self.active.is_some()
    }

    pub fn is_auditioning(&self) -> bool {
        self.audition.is_some()
    }

    pub fn start(
        &mut self,
        tracks: Tracks,
        name: Option<String>,
        channel_keys: &[String],
    ) -> Result<()> {
        self.start_in(&recordings_dir()?, tracks, name, channel_keys)
    }

    fn start_in(&mut self, parent: &Path, tracks: Tracks, name: Option<String>, channel_keys: &[String]) -> Result<()> {
        if self.active.is_some() {
            return Ok(());
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let display_name = name
            .map(|n| n.trim().to_owned())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| default_recording_name(now));
        std::fs::create_dir_all(parent)?;
        // Two recordings can start in the same second.
        let id = (0..)
            .map(|n| if n == 0 { format!("rec-{now}") } else { format!("rec-{now}-{n}") })
            .find(|id| !parent.join(id).exists())
            .context("name the recording")?;
        let dir = parent.join(&id);
        std::fs::create_dir(&dir)?;
        let directory = lock_recording(&dir)?;

        let mix_file = dir.join("mix.wav");
        let spec = |channels, bits_per_sample| WavSpec {
            channels,
            sample_rate: SAMPLE_RATE as u32,
            bits_per_sample,
            sample_format: SampleFormat::Int,
        };
        let mix_writer = WavWriter::create(&mix_file, spec(if self.voices { 1 } else { 2 }, 24))?;
        let mut track_writers = BTreeMap::new();
        let mut track_files = vec![];
        // Calls run for hours and are for reading, so they keep no second copy of the voice.
        let voice_file = (!self.voices && channel_keys.contains(&Source::Xdm100.key())).then(|| dir.join("voice.wav"));
        if let Some(path) = &voice_file {
            track_writers.insert(VOICE.into(), WavWriter::create(path, spec(1, 24))?);
        }
        if tracks == Tracks::Multi {
            let spec = if self.voices { spec(1, 16) } else { spec(2, 24) };
            for key in channel_keys {
                let path = dir.join(format!("{key}.wav"));
                track_writers.insert(key.clone(), WavWriter::create(&path, spec)?);
                track_files.push(path);
            }
        }

        let entry = RecordingEntry {
            id,
            name: display_name,
            dir,
            mix_file,
            track_files,
            created_unix: now,
            duration_secs: 0.0,
            tracks,
            sample_rate: SAMPLE_RATE as u32,
            markers: vec![],
            voice_file,
            loudness: None,
            levelled_db: None,
            peaks: vec![],
        };
        save_recording_meta(&entry)?;
        self.begin(ActiveSession::new(entry, directory, mix_writer, track_writers, self.most));
        Ok(())
    }

    /// Only a successful start or resume cancels previews. Full recordings can still play.
    fn begin(&mut self, session: ActiveSession) {
        self.audition.take_if(|player| player.clip.is_some());
        if let Some(opening) = &mut self.opening {
            opening.allow_clip = false;
        }
        self.active = Some(session);
    }

    /// No more fits in its files.
    pub fn is_full(&self) -> bool {
        self.active.as_ref().is_some_and(|s| s.frames_written >= s.room)
    }

    /// Finish the recording and go on in a new one, with no sound lost between them. To `wait` until the old one is
    /// finished can take as long as a slow disk does.
    pub fn next_part(&mut self, auto_level: bool, wait: bool) -> Result<()> {
        let Some(session) = self.active.take() else { return Ok(()) };
        let mut entry = session.entry.clone();
        keep_name(&mut entry);
        let mut keys: Vec<String> = entry.track_files.iter().filter_map(|p| Some(p.file_stem()?.to_str()?.to_owned())).collect();
        if entry.voice_file.is_some() && !keys.contains(&Source::Xdm100.key()) {
            keys.push(Source::Xdm100.key());
        }
        let finish = move || {
            if let Err(e) = session.finish(auto_level) {
                eprintln!("finish a full recording: {e:#}");
            }
        };
        if wait {
            finish();
        } else {
            thread::spawn(finish);
        }
        self.start_in(entry.dir.parent().context("the folder of the recordings")?, entry.tracks, Some(next_part(&entry.name)), &keys)
    }

    /// Go on with a recording that was cut off, for example by a restart.
    pub fn resume(&mut self, dir: &Path) -> Result<()> {
        self.resume_with_duration(dir, |_| {})
    }

    /// Report the original duration once the entire take is validated, even if it cannot be opened for writing.
    pub fn resume_with_duration(&mut self, dir: &Path, validated: impl FnOnce(f64)) -> Result<()> {
        let directory = lock_recording(dir)?;
        let entry = load(dir)?;
        // As in library(), a copied entry cannot speak for the original.
        // Check every target before opening even the first WAV for writing.
        anyhow::ensure!(
            entry.dir == dir && entry.mix_file == dir.join("mix.wav")
                && entry.track_files.iter().all(|path| path.parent() == Some(dir))
                && entry.voice_file.as_ref().is_none_or(|path| *path == dir.join("voice.wav")),
            "The recording metadata points to another folder. Its audio was left untouched."
        );
        let length = resume_frames(&entry.mix_file)?;
        let mut keys = BTreeMap::new();
        for path in entry.track_files.iter().chain(&entry.voice_file) {
            let key = if Some(path) == entry.voice_file.as_ref() {
                VOICE.into()
            } else {
                path.file_stem().context("name of a track")?.to_string_lossy().into_owned()
            };
            anyhow::ensure!(path != &entry.mix_file && keys.insert(key, path).is_none(), "Repeated recording track");
            anyhow::ensure!(resume_frames(path)? == length, "Recording tracks have different lengths");
        }
        validated(f64::from(length) / SAMPLE_RATE as f64);
        // Hound rewrites the header on drop. Check write access to every file before opening the first writer.
        for path in std::iter::once(&entry.mix_file).chain(keys.values().copied()) {
            File::options().read(true).write(true).open(path)?;
        }
        let mix_writer = WavWriter::append(&entry.mix_file)?;
        let mut track_writers = BTreeMap::new();
        for (key, path) in keys {
            track_writers.insert(key, WavWriter::append(path)?);
        }
        self.begin(ActiveSession::new(entry, directory, mix_writer, track_writers, self.most));
        Ok(())
    }

    /// The last call checkpoint can be older than the WAV. Only the length of the
    /// placeholder is known. Save the warning before allowing any more writes.
    pub fn restart_gap(&mut self, frames: usize) -> Result<()> {
        let session = self.active.as_mut().context("Nothing is being recorded")?;
        let time_secs = session.frames_written as f64 / SAMPLE_RATE as f64;
        let marker = session.entry.markers.len();
        session.entry.markers.push(Marker { time_secs, label: "Recording interrupted · gap unknown".into() });
        save_recording_meta(&session.entry).context("Could not mark the interruption")?;
        if frames > 0 {
            anyhow::ensure!(frames as u64 <= session.room.saturating_sub(session.frames_written), "No room for the restart gap");
            // Only the restart thread waits. A second interruption leaves the warning above intact.
            let (done, written) = channel();
            session.tx.send(RecMsg::Gap(frames, done)).context("The recorder stopped")?;
            written.recv().context("The recorder stopped")?.context("Could not fill the restart gap")?;
            session.frames_written += frames as u64;
            let seconds = frames as f64 / SAMPLE_RATE as f64;
            session.entry.markers[marker].label = format!("Audio missing at restart · {seconds} s of placeholder silence");
            save_recording_meta(&session.entry).context("Could not confirm the restart gap")?;
        }
        Ok(())
    }

    /// Stop and delete what was recorded.
    pub fn discard(&mut self) -> Result<()> {
        let Some(session) = self.active.take() else { return Ok(()) };
        let _ = session.tx.send(RecMsg::Stop);
        let _ = session.worker.join();
        delete_recording(&session.entry.dir)
    }

    /// The folder of the recording being made.
    pub fn dir(&self) -> Option<&Path> {
        self.active.as_ref().map(|s| s.entry.dir.as_path())
    }

    pub fn add_marker(&mut self, label: String) {
        if let Some(session) = &mut self.active {
            let time_secs = session.frames_written as f64 / SAMPLE_RATE as f64;
            let label = if label.trim().is_empty() {
                format!("Marker {}", session.entry.markers.len() + 1)
            } else {
                label.trim().to_owned()
            };
            session.entry.markers.push(Marker { time_secs, label });
            // At once, so that a service that stops in the middle keeps it.
            keep_name(&mut session.entry);
            if let Err(e) = save_recording_meta(&session.entry) {
                eprintln!("save a marker: {e:#}");
            }
        }
    }

    /// Mark this moment without a name, and save it at once: the rest of the entry is only written
    /// when the recording stops. Writes to the disk, so not for the audio thread.
    pub fn mark(&mut self) -> Result<()> {
        let session = self.active.as_mut().context("Nothing is being recorded")?;
        let time_secs = session.frames_written as f64 / SAMPLE_RATE as f64;
        session.entry.markers.push(Marker { time_secs, label: String::new() });
        keep_name(&mut session.entry);
        save_recording_meta(&session.entry).context("The mark is not saved yet")
    }

    /// How many moments are marked, and when the last one was.
    pub fn marks(&self) -> (usize, Option<u64>) {
        let Some(ActiveSession { entry, .. }) = &self.active else { return (0, None) };
        (entry.markers.len(), entry.markers.last().map(|m| entry.created_unix + m.time_secs as u64))
    }

    /// When this recording began, and the seconds in it that are marked.
    pub fn marked(&self) -> Option<(u64, Vec<f64>)> {
        let entry = &self.active.as_ref()?.entry;
        Some((entry.created_unix, entry.markers.iter().map(|m| m.time_secs).collect()))
    }

    /// Non-blocking push from the audio processing cycle.
    pub fn push_mix(&mut self, frames: &[[f32; 2]]) {
        if let Some(session) = &mut self.active
            && !frames.is_empty() && session.enqueue(RecMsg::Mix(frames.to_vec()))
        {
            session.frames_written += frames.len() as u64;
            session.captured = true;
        }
    }

    /// Keep the tracks in step while waiting for call audio. No new sound was captured.
    pub fn push_padding(&mut self, frames: usize) {
        if let Some(session) = &mut self.active && session.enqueue(RecMsg::Padding(frames)) {
            session.frames_written += frames as u64;
        }
    }

    pub fn push_track(&mut self, key: &str, frames: &[[f32; 2]]) {
        if let Some(session) = &mut self.active
            && session.entry.tracks == Tracks::Multi
        {
            session.enqueue(RecMsg::Track(key.to_owned(), frames.to_vec()));
        }
    }

    /// The voice before any studio sound or pedal.
    pub fn push_voice(&mut self, sound: &[f32]) {
        if let Some(session) = &mut self.active
            && session.entry.voice_file.is_some()
        {
            session.enqueue(RecMsg::Track(VOICE.into(), sound.iter().map(|s| [*s; 2]).collect()));
        }
    }

    /// Finalises the WAV files, then levels and analyses the mix on a background thread.
    /// The entry returned here has no loudness or peaks yet. [`analysis_generation`] changes
    /// once they are saved.
    pub fn stop(&mut self, auto_level: bool) -> Result<Option<RecordingEntry>> {
        self.active.take().map_or(Ok(None), |session| session.finish(auto_level))
    }

    pub fn mix_audition(&mut self, out: &mut [[f32; 2]]) {
        if self.audition.as_mut().is_some_and(|player| !player.mix(out)) {
            self.audition = None;
        }
    }

    /// Plays this one, or nothing.
    pub fn play(&mut self, player: Option<AuditionPlayer>) {
        self.opening = None;
        if self.is_recording() && player.as_ref().is_some_and(|p| p.clip.is_some()) {
            return;
        }
        self.audition = player;
        if self.speed != 1.0 {
            self.play_at(self.speed);
        }
    }

    pub(crate) fn opening(&mut self, request: Arc<PathBuf>) {
        self.opening = Some(Opening { request, allow_clip: !self.is_recording() });
    }

    pub(crate) fn opened(&mut self, request: &Arc<PathBuf>, result: Result<AuditionPlayer, String>) -> Option<String> {
        let opening = self.opening.take_if(|latest| Arc::ptr_eq(&latest.request, request))?;
        match result {
            Ok(player) if player.clip.is_some() && !opening.allow_clip => {
                self.is_recording().then(|| "Finish recording before playing a clip.".into())
            }
            Ok(player) => {
                self.play(Some(player));
                None
            }
            Err(error) => Some(error),
        }
    }

    /// The move may have taken seconds. Check both the current file and any pending
    /// open here on the playback thread. The directory no longer exists on disk.
    pub(crate) fn stop_playback_in(&mut self, dir: &Path) {
        if !dir.as_os_str().is_empty() {
            self.opening.take_if(|opening| opening.request.starts_with(dir));
            self.audition.take_if(|player| player.path.starts_with(dir));
        }
    }

    /// Plays this and later recordings so many times as fast, at their own pitch.
    pub fn play_at(&mut self, speed: f64) {
        self.speed = if speed.is_finite() { speed.clamp(1.0, 2.0) } else { 1.0 };
        if let Some(player) = &mut self.audition {
            player.go_on_at(player.pos, self.speed);
        }
    }

    /// Moves the audition position to `seconds`, kept within the file.
    pub fn seek(&mut self, seconds: f64) {
        if let Some(player) = &mut self.audition {
            player.seek(seconds);
        }
    }

    pub fn state(&self) -> RecorderState {
        let mut st = match &self.active {
            Some(s) => RecorderState {
                recording: true,
                tracks: s.entry.tracks,
                name: s.entry.name.clone(),
                elapsed_secs: s.frames_written as f64 / SAMPLE_RATE as f64,
                markers: s.entry.markers.clone(),
                dir: Some(s.entry.dir.clone()),
                ..RecorderState::default()
            },
            None => RecorderState::default(),
        };
        st.play_speed = self.speed;
        if let Some(p) = &self.audition {
            st.playing = Some(p.path.display().to_string());
            st.playing_clip = p.clip.is_some();
            st.play_position_secs = p.pos as f64 / p.sample_rate.max(1) as f64;
            st.play_duration_secs = p.len as f64 / p.sample_rate.max(1) as f64;
        }
        st
    }
}

/// Plays a file that a thread of its own reads a second ahead, because the audio thread must not
/// wait for the disk.
pub struct AuditionPlayer {
    path: PathBuf,
    sample_rate: u32,
    len: usize,
    clip: Option<std::ops::Range<usize>>,
    /// The frame of the file that is heard next.
    pos: usize,
    speed: f64,
    seeks: Sender<(usize, f64)>,
    pieces: Receiver<Piece>,
    piece: Piece,
    /// How much of the piece was heard.
    heard: usize,
    /// Seeks so far. A piece read before the last one is out of date.
    seek: usize,
}

#[derive(Default)]
struct Piece {
    seek: usize,
    /// The part of the file it is made from.
    start: usize,
    end: usize,
    frames: Vec<[f32; 2]>,
}

/// A fifth of a second.
const PIECE: usize = SAMPLE_RATE as usize / 5;

impl AuditionPlayer {
    pub fn open(path: &Path) -> Result<Self> {
        Self::reader(WavFrames::open(path)?, path, None)
    }

    pub fn clip(path: &Path, [start, end]: [f64; 2]) -> Result<Self> {
        let mut wav = WavFrames::open(path)?;
        // Use the exporter's half-open frame boundaries, without its fades or silence padding.
        let at = |seconds: f64| ((seconds * f64::from(wav.spec().sample_rate)) as usize).min(wav.len());
        let range = at(start)..at(end);
        anyhow::ensure!(start >= 0. && end.is_finite() && !range.is_empty(), "No sound in this selection.");
        wav.seek(range.start)?;
        Self::reader(wav, path, Some(range))
    }

    fn reader(mut wav: WavFrames, path: &Path, clip: Option<std::ops::Range<usize>>) -> Result<Self> {
        let sample_rate = wav.spec().sample_rate;
        let first = clip.as_ref().map_or(0, |r| r.start);
        let len = clip.as_ref().map_or(wav.len(), |r| r.end);
        let total = wav.len();
        let (seeks, wanted) = channel();
        let (tx, pieces) = sync_channel(5);
        // Ends when the player goes away, or at a part of the file that cannot be read.
        thread::spawn(move || {
            let (mut seek, mut start, mut speed, mut stretch) = (0, first, 1.0, Stretch::from(first));
            let mut left = len - first;
            loop {
                // At the end there is only something to do after a seek.
                let next = if start < len { wanted.try_recv().ok() } else { wanted.recv().ok() };
                if let Some((to, at)) = next {
                    (seek, start, speed, stretch) = (seek + 1, to, at, Stretch::from(to));
                    left = len - to;
                    if wav.seek(to).is_err() {
                        return;
                    }
                    continue;
                }
                // Stretch reads ahead. Limit its input too, so nothing past the end can enter a blend.
                let mut read = |count: usize| -> Result<_> {
                    let frames = wav.read(count.min(left))?;
                    left -= frames.len();
                    Ok(frames)
                };
                let frames = if speed == 1.0 { read(PIECE) } else { stretch.read(PIECE, speed, read) };
                let Ok(frames) = frames else { return };
                // At another speed the last piece is a little shorter or longer than its part of the file.
                let end = match frames.len() {
                    read if speed == 1.0 => start + read,
                    read if read < PIECE => len,
                    read => (start + (read as f64 * speed) as usize).min(len),
                };
                if frames.is_empty() || tx.send(Piece { seek, start, end, frames }).is_err() {
                    return;
                }
                start = end;
            }
        });
        Ok(Self { path: path.to_owned(), sample_rate, len: total, clip, pos: first, speed: 1.0, seeks, pieces, piece: Piece::default(), heard: 0, seek: 0 })
    }

    fn seek(&mut self, seconds: f64) {
        let frame = (seconds.max(0.0) * f64::from(self.sample_rate)) as usize;
        let frame = self.clip.as_ref().map_or(frame.min(self.len), |r| frame.clamp(r.start, r.end));
        self.go_on_at(frame, self.speed);
    }

    fn go_on_at(&mut self, frame: usize, speed: f64) {
        (self.pos, self.speed) = (frame, speed);
        self.seek += 1;
        let _ = self.seeks.send((frame, speed));
    }

    /// Adds the next sound to `out`. False at the end. Silent while the disk is behind.
    fn mix(&mut self, out: &mut [[f32; 2]]) -> bool {
        let end = self.clip.as_ref().map_or(self.len, |r| r.end);
        for frame in out {
            if self.pos >= end {
                return false;
            }
            while self.piece.seek != self.seek || self.heard >= self.piece.frames.len() {
                match self.pieces.try_recv() {
                    Ok(piece) => (self.piece, self.heard) = (piece, 0),
                    Err(TryRecvError::Empty) => return true,
                    Err(TryRecvError::Disconnected) => return false,
                }
            }
            let [l, r] = self.piece.frames[self.heard];
            frame[0] += l;
            frame[1] += r;
            self.heard += 1;
            let Piece { start, end, frames, .. } = &self.piece;
            self.pos = start + (end - start) * self.heard / frames.len();
        }
        true
    }
}

/// Bumped each time a recording's loudness and peaks are saved. The service compares it to
/// decide when to send the recordings list again.
static ANALYSIS_GENERATION: AtomicU64 = AtomicU64::new(0);
static BACKFILL_RUNNING: AtomicBool = AtomicBool::new(false);

/// The service has one transcription queue. Only finalising a new recording
/// reports its path here, never a Library scan or analysis of an older file.
static FINISHED: Mutex<Option<Sender<PathBuf>>> = Mutex::new(None);

pub fn finished_recordings() -> Receiver<PathBuf> {
    let (tx, rx) = channel();
    *FINISHED.lock().unwrap() = Some(tx);
    rx
}

pub fn analysis_generation() -> u64 {
    ANALYSIS_GENERATION.load(Ordering::SeqCst)
}

/// The list is out of date.
pub fn recordings_changed() {
    ANALYSIS_GENERATION.fetch_add(1, Ordering::SeqCst);
}

/// Names a new recording by its local start time, such as "22 Dec 19:05". Uses `date` because
/// no date crate is a dependency. Falls back to the unix time when `date` fails.
pub fn default_recording_name(unix_secs: u64) -> String {
    std::process::Command::new("date")
        .args(["-d", &format!("@{unix_secs}"), "+%-d %b %H:%M"])
        .output()
        .ok()
        .filter(|out| out.status.success())
        .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| format!("Recording {unix_secs}"))
}

/// Loudness and peaks of a mix, plus the gain applied when it was levelled.
struct Analysis {
    secs: f64,
    levelled_db: Option<f64>,
    loudness: f64,
    peaks: Vec<f32>,
}

/// Hands on a file in pieces, with the first frame of each.
fn each_piece(wav: &mut WavFrames, mut work: impl FnMut(usize, &mut [[f32; 2]]) -> Result<()>) -> Result<()> {
    let mut start = 0;
    loop {
        let mut frames = wav.read(PIECE)?;
        if frames.is_empty() {
            return Ok(());
        }
        work(start, &mut frames)?;
        start += frames.len();
    }
}

/// Measures a mix. When `auto_level` is on and it is above -55 LUFS, so that an empty room stays
/// quiet, it is levelled to -16 LUFS under a -1 dBFS ceiling with -12 to +30 dB. The levelled file
/// takes the place of the old one by a rename, so readers see one complete file.
fn analyse_mix(mix: &Path, auto_level: bool) -> Result<Analysis> {
    let mut wav = WavFrames::open(mix)?;
    let (spec, len) = (wav.spec(), wav.len());
    let secs = len as f64 / f64::from(spec.sample_rate.max(1));
    let (mut loudness, mut peaks) = (Loudness::new(spec.sample_rate), Peaks::new(len));
    each_piece(&mut wav, |start, frames| {
        loudness.add(frames);
        peaks.add(start, frames);
        Ok(())
    })?;
    let measured = loudness.lufs();
    if !auto_level || measured <= -55.0 {
        return Ok(Analysis { secs, levelled_db: None, loudness: measured, peaks: peaks.0 });
    }

    let gain_db = gain_towards(measured, -16.0, (-12.0, 30.0));
    let mut limiter = Limiter::new(spec.sample_rate, gain_db, -1.0);
    (loudness, peaks) = (Loudness::new(spec.sample_rate), Peaks::new(len));
    let levelled = mix.with_file_name("mix.levelling.wav");
    let channels = usize::from(spec.channels);
    let mut out = WavWriter::create(&levelled, WavSpec { bits_per_sample: 24, sample_format: SampleFormat::Int, ..spec })?;
    wav.seek(0)?;
    each_piece(&mut wav, |start, frames| {
        limiter.process(frames);
        loudness.add(frames);
        peaks.add(start, frames);
        for s in frames.iter().flat_map(|f| &f[..channels]) {
            out.write_sample((s * 8_388_607.0) as i32)?;
        }
        Ok(())
    })?;
    out.finalize()?;
    std::fs::rename(&levelled, mix)?;
    Ok(Analysis { secs, levelled_db: Some(gain_db), loudness: loudness.lufs(), peaks: peaks.0 })
}

/// Up to [`PEAKS`] maxima of |sample| over evenly sized spans of a file of `.1` frames.
struct Peaks(Vec<f32>, usize);

impl Peaks {
    fn new(len: usize) -> Self {
        Self(vec![0.0; PEAKS.min(len)], len)
    }

    fn add(&mut self, start: usize, frames: &[[f32; 2]]) {
        let spans = self.0.len();
        for (n, [l, r]) in (start..self.1).zip(frames) {
            // The span whose start `i * len / spans` is the last one at or before `n`.
            let peak = &mut self.0[((n + 1) * spans - 1) / self.1];
            *peak = peak.max(l.abs()).max(r.abs());
        }
    }
}

/// Levels the mix of `entry` when asked, then saves loudness and peaks with it.
fn analyse_recording(mut entry: RecordingEntry, auto_level: bool) -> Result<()> {
    let analysis = analyse_mix(&entry.mix_file, auto_level)?;
    // The recording may have been renamed or deleted while this ran.
    let saved = std::fs::read_to_string(entry.dir.join("recording.json"))
        .context("the recording was deleted")?;
    entry = serde_json::from_str(&saved)?;
    // The length is only written when a recording stops. One that a dying service cut off has its sound, so it
    // gets the length of that.
    if entry.duration_secs <= 0.0 {
        entry.duration_secs = analysis.secs;
    }
    entry.levelled_db = analysis.levelled_db;
    entry.loudness = Some(analysis.loudness);
    entry.peaks = analysis.peaks;
    save_recording_meta(&entry)
}

/// Computes loudness and peaks for listed recordings that lack them, without changing audio.
/// Runs on one background thread at a time. Recordings that fail are skipped, and the
/// generation only moves when something was saved, so a broken file cannot cause a loop.
pub fn backfill_analysis(entries: &[RecordingEntry], recording: bool) {
    let missing: Vec<RecordingEntry> = entries
        .iter()
        // Only while something records can a file be one that is still written. After a restart, which takes two
        // seconds, the one that was cut off must not be passed over: nothing lists the recordings again.
        .filter(|e| e.loudness.is_none() && e.mix_file.exists() && !(recording && being_written(&e.mix_file)))
        .cloned()
        .collect();
    if missing.is_empty() || BACKFILL_RUNNING.swap(true, Ordering::SeqCst) {
        return;
    }
    thread::spawn(move || {
        for entry in missing {
            if analyse_recording(entry, false).is_ok() {
                recordings_changed();
            }
        }
        BACKFILL_RUNNING.store(false, Ordering::SeqCst);
    });
}

/// Missing, or written to in the last few seconds: a recording that is being made saves its sound every second.
fn being_written(file: &Path) -> bool {
    let changed = std::fs::metadata(file).and_then(|m| m.modified());
    changed.map_or(true, |at| at.elapsed().is_ok_and(|ago| ago < std::time::Duration::from_secs(5)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export::{read_wav_stereo, write_wav_stereo};
    use std::time::Duration;

    #[test]
    fn stop_playback_in_matches_the_current_and_pending_file_independently() {
        // No files or workers are needed: these are completions delivered to the playback loop.
        let player = |path: &Path| AuditionPlayer {
            path: path.to_owned(),
            sample_rate: 48_000,
            len: 1024,
            clip: None,
            pos: 0,
            speed: 1.0,
            seeks: channel().0,
            pieces: channel().1,
            piece: Piece::default(),
            heard: 0,
            seek: 0,
        };
        let trash = Path::new("recordings/rec-1");
        let old = Arc::new(trash.join("you.wav"));
        let new = Arc::new(PathBuf::from("recordings/rec-11/mix.wav"));
        let mut recorder = Recorder::new();
        recorder.play(Some(player(&old)));
        recorder.opening(new.clone());
        recorder.stop_playback_in(trash);
        assert!(!recorder.is_auditioning());
        assert_eq!(recorder.opened(&new, Ok(player(&new))), None);
        assert!(recorder.is_auditioning());
        recorder.opening(old.clone());
        recorder.stop_playback_in(trash);
        assert_eq!(recorder.opened(&old, Ok(player(&old))), None);
        assert_eq!(recorder.audition.as_ref().unwrap().path, *new);
        // A late error or success for a cancelled request must not override a later
        // request, even when a restored recording has exactly the same filename.
        let restored = Arc::new((*old).clone());
        recorder.opening(restored.clone());
        assert_eq!(recorder.opened(&old, Err("old read failed".into())), None);
        assert_eq!(recorder.opened(&restored, Ok(player(&restored))), None);
        assert_eq!(recorder.audition.as_ref().unwrap().path, *old);
        recorder.opening(new.clone());
        recorder.play(None);
        assert_eq!(recorder.opened(&new, Ok(player(&new))), None);
        assert!(!recorder.is_auditioning());
    }

    /// A WAV file that goes away with the test.
    struct Temp(PathBuf);

    impl Temp {
        fn new(name: &str, frames: &[[f32; 2]]) -> Self {
            let dir = std::env::temp_dir().join(format!("xdm100-recorder-{name}-{}", std::process::id()));
            let wav = Self(dir.join("mix.wav"));
            write_wav_stereo(&wav.0, frames, 48_000, 24).unwrap();
            wav
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(self.0.parent().unwrap());
        }
    }

    fn tone(amplitude: f32, seconds: usize) -> Vec<[f32; 2]> {
        let step = std::f32::consts::TAU / 48.0;
        (0..seconds * 48_000).map(|n| [amplitude * ((n % 48) as f32 * step).sin(); 2]).collect()
    }

    #[test]
    fn a_minus_45_lufs_tone_levels_to_minus_16_under_the_ceiling() {
        // A 1 kHz sine of amplitude A on both channels measures -0.691 + 20 log10(A) LUFS.
        let wav = Temp::new("quiet", &tone(0.0061, 4));
        let before = analyse_mix(&wav.0, false).unwrap();
        assert!(before.levelled_db.is_none());
        assert!((before.loudness + 45.0).abs() < 1.0, "before: {}", before.loudness);
        let after = analyse_mix(&wav.0, true).unwrap();
        assert!((after.loudness + 16.0).abs() <= 1.0, "after: {}", after.loudness);
        assert!((after.levelled_db.unwrap() - 29.0).abs() < 1.0);
        let peak_db = 20.0 * after.peaks.iter().fold(0.0f32, |m, &p| m.max(p)).log10();
        assert!(peak_db <= -0.9, "peak: {peak_db}");
        // What it says is what is in the file.
        let again = analyse_mix(&wav.0, false).unwrap();
        assert!((again.loudness - after.loudness).abs() < 0.01);
        assert_eq!(read_wav_stereo(&wav.0).unwrap().0.len(), 4 * 48_000);
    }

    #[test]
    fn near_silence_is_not_levelled() {
        let wav = Temp::new("silent", &tone(0.0, 1));
        let analysis = analyse_mix(&wav.0, true).unwrap();
        assert!(analysis.levelled_db.is_none());
        assert!(analysis.peaks.iter().all(|&p| p == 0.0));
    }

    #[test]
    fn peaks_take_the_max_of_each_span_whatever_the_pieces() {
        let mut few = Peaks::new(4);
        few.add(0, &[[0.1, -0.4], [0.2, 0.0], [-0.9, 0.3]]);
        few.add(3, &[[0.0, 0.0]]);
        assert_eq!(few.0, [0.4, 0.2, 0.9, 0.0]);
        // Uneven spans: every frame is a new maximum, so each span ends with its last frame.
        let len = PEAKS * 2 + 7;
        let frames: Vec<[f32; 2]> = (0..len).map(|n| [n as f32; 2]).collect();
        let mut many = Peaks::new(len);
        frames.chunks(100).enumerate().for_each(|(i, piece)| many.add(i * 100, piece));
        let ends: Vec<f32> = (1..=PEAKS).map(|i| (i * len / PEAKS - 1) as f32).collect();
        assert_eq!(many.0, ends);
        assert!(Peaks::new(0).0.is_empty());
    }

    /// The next `count` frames, however long the reading takes. Shorter at the end.
    pub(super) fn play(rec: &mut Recorder, count: usize) -> Vec<f32> {
        let mut heard = vec![];
        while heard.len() < count {
            let Some(before) = rec.audition.as_ref().map(|p| p.pos) else { break };
            let mut out = vec![[0.0; 2]; 256.min(count - heard.len())];
            rec.mix_audition(&mut out);
            let played = rec.audition.as_ref().map_or(out.len(), |p| p.pos - before);
            heard.extend(out[..played].iter().map(|f| f[0]));
            if played == 0 {
                thread::sleep(Duration::from_millis(1));
            }
        }
        heard
    }

    #[test]
    fn a_recording_plays_and_seeks_from_the_disk() {
        // The level says where in the file a frame is.
        let len = 5 * 48_000;
        let frames: Vec<[f32; 2]> = (0..len).map(|n| [n as f32 / len as f32; 2]).collect();
        let wav = Temp::new("play", &frames);
        let mut rec = Recorder::new();
        rec.audition = Some(AuditionPlayer::open(&wav.0).unwrap());
        let at = |heard: &[f32]| heard.iter().map(|s| (s * len as f32).round() as usize).collect::<Vec<_>>();
        assert_eq!(at(&play(&mut rec, 60_000)), (0..60_000).collect::<Vec<_>>());
        for secs in [3.0, 0.5, 4.9] {
            rec.seek(secs);
        }
        let from = 235_200;
        let rest = at(&play(&mut rec, len));
        assert_eq!(rest[..len - from], (from..len).collect::<Vec<_>>());
        assert!(rec.audition.is_none(), "it ends");
    }

    #[test]
    fn clip_reads_only_selected_frames_even_after_a_seek_or_speed_change() {
        let mut frames = vec![[-0.75; 2]; 48_000];
        frames[12_000..36_000].fill([0.25; 2]);
        let wav = Temp::new("clip", &frames);
        let mut rec = Recorder::new();
        rec.play(Some(AuditionPlayer::clip(&wav.0, [0.25, 0.75]).unwrap()));
        assert!(rec.state().playing_clip);
        assert_eq!(rec.state().play_duration_secs, 1.);
        assert_eq!(rec.state().play_position_secs, 0.25);
        rec.seek(0.);
        let heard = play(&mut rec, 24_001);
        assert_eq!(heard.len(), 24_001);
        let decoded = WavFrames::open(&wav.0).unwrap().read(48_000).unwrap();
        assert!(heard[..24_000].iter().copied().eq(decoded[12_000..36_000].iter().map(|f| f[0])));
        assert_eq!(heard[24_000], 0.);
        assert!(rec.audition.is_none());

        rec.play_at(1.5);
        rec.play(Some(AuditionPlayer::clip(&wav.0, [0.25, 0.75]).unwrap()));
        let mut heard = 0;
        for _ in 0..2000 {
            let mut out = [[0.; 2]; 256];
            rec.mix_audition(&mut out);
            assert!(out.iter().all(|f| f[0] >= 0.), "read ahead past the chosen words");
            heard += out.iter().filter(|f| f[0] > 0.).count();
            if rec.audition.is_none() { break; }
            if out[0][0] == 0. { thread::sleep(Duration::from_millis(1)); }
        }
        assert!(rec.audition.is_none() && heard > 0 && heard < 24_000);
        for span in [[-1., 0.2], [1., 2.], [0.5, 0.5], [0., f64::INFINITY], [f64::NAN, 0.5]] {
            assert!(AuditionPlayer::clip(&wav.0, span).is_err());
        }
    }

    #[test]
    fn a_faster_recording_tells_its_place_in_the_file_and_ends() {
        let wav = Temp::new("faster", &tone(0.5, 4));
        let mut rec = Recorder::new();
        rec.play_at(2.0);
        rec.play(Some(AuditionPlayer::open(&wav.0).unwrap()));
        assert_eq!(rec.state().play_speed, 2.0, "it stays for the next recording");
        // Frames that are heard until the end, which may be waited for.
        let hear = |rec: &mut Recorder, most: usize| {
            let mut count = 0;
            while count < most && rec.audition.is_some() {
                let mut out = vec![[0.0; 2]; 240];
                rec.mix_audition(&mut out);
                let some = out.iter().filter(|f| f[0] != 0.0).count();
                count += some;
                if some == 0 {
                    thread::sleep(Duration::from_millis(1));
                }
            }
            count
        };
        hear(&mut rec, 40_000);
        let at = rec.state().play_position_secs;
        assert!((at - 1.7).abs() < 0.1, "{at}");
        rec.play_at(1.0);
        assert!((rec.state().play_position_secs - at).abs() < 1e-3, "it goes on from there");
        rec.seek(2.0);
        rec.play_at(1.5);
        let rest = hear(&mut rec, usize::MAX) as f64 / 48_000.0;
        assert!(rec.audition.is_none() && (rest - 2.0 / 1.5).abs() < 0.1, "{rest}");
    }

    #[test]
    fn seek_clamps_to_the_file_and_works_from_its_end() {
        let wav = Temp::new("seek", &tone(0.5, 1));
        let mut rec = Recorder::new();
        rec.audition = Some(AuditionPlayer::open(&wav.0).unwrap());
        rec.seek(-1.0);
        assert_eq!(rec.state().play_position_secs, 0.0);
        play(&mut rec, 47_000);
        rec.seek(1000.0);
        assert_eq!(rec.state().play_position_secs, 1.0);
        rec.seek(0.25);
        assert_eq!(play(&mut rec, 1_000).len(), 1_000);
        assert_eq!(rec.state().play_duration_secs, 1.0);
    }

    #[test]
    fn marks_outlive_a_service_that_stops_in_the_middle() {
        let wav = Temp::new("marks", &tone(0.1, 2));
        let dir = wav.0.parent().unwrap();
        // As written before calls had marks: without the field.
        let old = serde_json::json!({
            "id": "rec-1", "name": "Teams call", "dir": dir, "mix_file": wav.0, "track_files": [],
            "created_unix": 1000, "duration_secs": 0.0, "tracks": "stereo", "sample_rate": 48000,
        });
        std::fs::write(dir.join("recording.json"), old.to_string()).unwrap();
        let mut rec = Recorder::new();
        assert!(rec.mark().is_err(), "nothing is recorded yet");
        rec.resume(dir).unwrap();
        assert_eq!(rec.marks(), (0, None));
        rec.push_mix(&tone(0.1, 1));
        rec.mark().unwrap();
        assert_eq!(rec.marks(), (1, Some(1003)));
        // Renamed in the window while it goes on.
        let mut saved = load(dir).unwrap();
        saved.name = "Warehouse".into();
        save_recording_meta(&saved).unwrap();
        rec.push_mix(&tone(0.1, 1));
        rec.mark().unwrap();
        // Disconnect without stop. Do not reopen a take until its last writer has exited.
        let session = rec.active.take().unwrap();
        drop(session._directory);
        assert!(lock_recording(dir).is_err());
        drop(session.tx);
        assert_eq!(session.worker.join().unwrap(), None);
        let saved = load(dir).unwrap();
        assert_eq!(saved.name, "Warehouse");
        let marks: Vec<_> = saved.markers.iter().map(|m| (m.time_secs, m.label.as_str())).collect();
        assert_eq!(marks, [(3.0, ""), (4.0, "")]);
        let mut again = Recorder::new();
        again.resume(dir).unwrap();
        assert_eq!(again.marks().0, 2);
    }

    /// A recording that is being made in `dir`, whose sound file is there already.
    fn proof_entry(wav: &Temp, name: &str) -> RecordingEntry {
        let dir = wav.0.parent().unwrap().to_owned();
        let entry = RecordingEntry {
            id: "rec-1".into(), name: name.into(), dir, mix_file: wav.0.clone(), track_files: vec![], created_unix: 1,
            duration_secs: 0.0, tracks: Tracks::Stereo, sample_rate: 48_000, markers: vec![], voice_file: None,
            loudness: None, levelled_db: None, peaks: vec![],
        };
        save_recording_meta(&entry).unwrap();
        entry
    }

    #[test]
    fn an_unknown_restart_gap_does_not_invent_a_duration() {
        let wav = Temp::new("unknown-gap", &tone(0.1, 1));
        let entry = proof_entry(&wav, "Interrupted");
        let mut rec = Recorder::new();
        rec.resume(&entry.dir).unwrap();
        rec.restart_gap(0).unwrap();
        let saved = load(&entry.dir).unwrap();
        assert_eq!(saved.markers[0].time_secs, 1.0);
        assert!(saved.markers[0].label.contains("unknown"));
        assert_eq!(rec.state().elapsed_secs, 1.0);
    }

    #[test]
    fn a_copied_entry_cannot_resume_over_the_original() {
        let wav = Temp::new("original", &tone(0.1, 1));
        let entry = proof_entry(&wav, "Original");
        let copy = tempfile::tempdir().unwrap();
        let meta = copy.path().join("recording.json");
        std::fs::copy(entry.dir.join("recording.json"), &meta).unwrap();
        let mut rec = Recorder::new();
        assert!(rec.resume(copy.path()).is_err());
        // Correcting only the directory would still append to the other take.
        let copy_entry = RecordingEntry { dir: copy.path().into(), ..entry };
        save_recording_meta(&copy_entry).unwrap();
        assert!(rec.resume(copy.path()).is_err());
        let mix_file = copy.path().join("mix.wav");
        std::fs::hard_link(&copy_entry.mix_file, &mix_file).unwrap();
        save_recording_meta(&RecordingEntry { mix_file, ..copy_entry }).unwrap();
        assert!(rec.resume(copy.path()).is_err());
        assert!(!rec.is_recording());
    }

    #[test]
    fn a_recording_that_was_cut_off_gets_its_length_back() {
        let wav = Temp::new("proof-cut", &tone(0.1, 3));
        let entry = proof_entry(&wav, "Cut off");
        // What the service does with it when it lists the recordings after a restart.
        analyse_recording(entry.clone(), false).unwrap();
        let saved = load(&entry.dir).unwrap();
        assert!(saved.loudness.is_some(), "it was looked at");
        assert!((saved.duration_secs - 3.0).abs() < 0.01, "3 s of sound are listed as {} s", saved.duration_secs);
    }

    #[test]
    fn a_name_given_while_it_records_stays() {
        let wav = Temp::new("proof-name", &tone(0.1, 1));
        let entry = proof_entry(&wav, "First name");
        let mut rec = Recorder::new();
        rec.resume(&entry.dir).unwrap();
        save_recording_meta(&RecordingEntry { name: "Stock count".into(), ..entry.clone() }).unwrap();
        rec.stop(false).unwrap();
        assert_eq!(load(&entry.dir).unwrap().name, "Stock count");
    }

    #[test]
    fn a_named_mark_outlives_a_service_that_stops() {
        let wav = Temp::new("proof-mark", &tone(0.1, 1));
        let entry = proof_entry(&wav, "Cut off");
        let mut rec = Recorder::new();
        rec.resume(&entry.dir).unwrap();
        rec.add_marker("Important".into());
        drop(rec);
        assert_eq!(load(&entry.dir).unwrap().markers.len(), 1, "the mark is only in memory until the recording stops");
    }

    #[test]
    fn a_recording_deleted_while_it_is_made_does_not_come_back() {
        let wav = Temp::new("proof-deleted", &tone(0.1, 1));
        let entry = proof_entry(&wav, "Gone");
        let mut rec = Recorder::new();
        rec.resume(&entry.dir).unwrap();
        std::fs::remove_dir_all(&entry.dir).unwrap();
        assert!(rec.stop(false).unwrap().is_none());
        assert!(!entry.dir.exists(), "an empty folder with a recording.json was put back");
    }

    #[test]
    fn a_full_recording_goes_on_in_a_second_one() {
        assert_eq!(next_part("Stock count"), "Stock count, part 2");
        assert_eq!(next_part("Stock count, part 2"), "Stock count, part 3");
        assert_eq!(next_part("Ways to part, part"), "Ways to part, part, part 2");
        // Four hours and eight minutes of the mix is what the header can count.
        assert_eq!(MOST / 6 / 48_000 / 60, 248);

        let wav = Temp::new("proof-full", &tone(0.1, 1));
        let entry = proof_entry(&wav, "Four hours");
        // Room for three seconds, of which one is there.
        let mut rec = Recorder { most: 3 * 48_000 * 6, ..Recorder::new() };
        rec.resume(&entry.dir).unwrap();
        let mut second = None;
        for _ in 0..4 {
            rec.push_mix(&tone(0.1, 1));
            if rec.is_full() {
                rec.next_part(false, true).unwrap();
                second = rec.dir().map(Path::to_path_buf);
            }
        }
        let second = Temp(second.expect("it went on").join("mix.wav"));
        let last = rec.stop(false).unwrap().unwrap();
        assert_eq!((load(&entry.dir).unwrap().duration_secs, last.duration_secs), (3.0, 2.0));
        assert_eq!((last.name.as_str(), &last.mix_file), ("Four hours, part 2", &second.0));
        let secs = |path| WavFrames::open(path).unwrap().len() as f64 / 48_000.0;
        assert_eq!((secs(&entry.mix_file), secs(&second.0)), (3.0, 2.0));
    }

    // tests/recordings.sh supplies a private 2 MiB filesystem.
    #[test]
    #[ignore = "needs a small disk"]
    fn a_full_disk_is_told() {
        let root = tempfile::tempdir_in(std::env::var_os("XDM_SMALL_DISK").unwrap()).unwrap();
        let wav = Temp(root.path().join("rec-1/mix.wav"));
        write_wav_stereo(&wav.0, &tone(0.1, 1), 48_000, 24).unwrap();
        let entry = proof_entry(&wav, "Full");
        let mut rec = Recorder::new();
        rec.resume(&entry.dir).unwrap();
        for _ in 0..20 {
            rec.push_mix(&tone(0.1, 1));
            thread::sleep(Duration::from_millis(50));
        }
        let elapsed = rec.state().elapsed_secs;
        let stopped = rec.stop(false).map(|e| e.map(|e| e.duration_secs)).map_err(|e| format!("{e:#}"));
        let there = WavFrames::open(&wav.0).map(|w| w.len() as f64 / 48_000.0).map_err(|e| format!("{e:#}"));
        println!("it says {elapsed} s, stop says {stopped:?}, in the file {there:?}, json {:?}", load(&entry.dir).map(|e| e.duration_secs).map_err(|e| e.to_string()));
        assert!(stopped.as_ref().is_err_and(|why| why.contains("disk")), "sound is missing and nothing says so: {stopped:?}");
        assert!(there.is_ok_and(|there| there >= 1.0), "what was saved before the disk was full can be opened");
    }

    #[test]
    #[ignore = "writes an hour of audio, set TMPDIR to a disk with 2 GiB free"]
    fn an_hour_long_call_needs_little_memory() {
        let dir = tempfile::tempdir().unwrap();
        let mix = dir.path().join("mix.wav");
        let spec = WavSpec { channels: 1, sample_rate: 48_000, bits_per_sample: 24, sample_format: SampleFormat::Int };
        let mut out = WavWriter::create(&mix, spec).unwrap();
        for [s, _] in std::iter::repeat_n(tone(0.01, 1), 3600).flatten() {
            out.write_sample((s * 8_388_607.0) as i32).unwrap();
        }
        out.finalize().unwrap();
        let memory = || {
            let status = std::fs::read_to_string("/proc/self/status").unwrap();
            status.lines().find(|l| l.starts_with("VmHWM")).unwrap().to_owned()
        };
        println!("before {}", memory());
        let started = std::time::Instant::now();
        analyse_mix(&mix, true).unwrap();
        println!("levelled in {:?}, {}", started.elapsed(), memory());
        let mut rec = Recorder::new();
        let started = std::time::Instant::now();
        rec.audition = Some(AuditionPlayer::open(&mix).unwrap());
        rec.seek(3000.0);
        play(&mut rec, 48_000);
        println!("50 minutes in and a second played after {:?}, {}", started.elapsed(), memory());
    }

    #[test]
    fn default_name_is_a_local_day_and_time() {
        let name = default_recording_name(1_766_430_300);
        let parts: Vec<&str> = name.split(' ').collect();
        assert_eq!(parts.len(), 3, "{name}");
        assert!(parts[2].contains(':'), "{name}");
    }
}
