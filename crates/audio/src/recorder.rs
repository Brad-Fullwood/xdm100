//! Non-blocking stereo and multitrack WAV recorder + built-in audition player.
use crate::{
    dsp::SAMPLE_RATE,
    export::{integrated_lufs, level_to_target, read_wav_stereo, write_wav_stereo},
};
use anyhow::{Context, Result};
use hound::{SampleFormat, WavSpec, WavWriter};
use std::{
    collections::BTreeMap,
    fs::File,
    io::BufWriter,
    path::{Path, PathBuf},
    sync::mpsc::{SyncSender, sync_channel},
    thread::{self, JoinHandle},
    time::{SystemTime, UNIX_EPOCH},
};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use xdm100_core::{
    mixer::Tracks,
    recording::{
        Marker, PEAKS, RecorderState, RecordingEntry, delete_recording, recordings_dir, save_recording_meta,
    },
};

enum RecMsg {
    Mix(Vec<[f32; 2]>),
    Track(String, Vec<[f32; 2]>),
    Stop,
}

struct ActiveSession {
    entry: RecordingEntry,
    tx: SyncSender<RecMsg>,
    worker: JoinHandle<()>,
    frames_written: u64,
}

type Wav = WavWriter<BufWriter<File>>;

impl ActiveSession {
    fn new(entry: RecordingEntry, mut mix: Wav, mut tracks: BTreeMap<String, Wav>) -> Self {
        let frames_written = u64::from(mix.duration());
        let (tx, rx) = sync_channel::<RecMsg>(256);
        let worker = thread::spawn(move || {
            let write_frames = |w: &mut Wav, frames: &[[f32; 2]]| {
                let spec = w.spec();
                let full = ((1i64 << (spec.bits_per_sample - 1)) - 1) as f32;
                for frame in frames {
                    for s in &frame[..usize::from(spec.channels)] {
                        let _ = w.write_sample((s.clamp(-1.0, 1.0) * full) as i32);
                    }
                }
            };
            let mut unsaved = 0;
            while let Ok(msg) = rx.recv() {
                match msg {
                    RecMsg::Mix(frames) => {
                        write_frames(&mut mix, &frames);
                        unsaved += frames.len();
                    }
                    RecMsg::Track(key, frames) => {
                        if let Some(w) = tracks.get_mut(&key) {
                            write_frames(w, &frames);
                        }
                    }
                    RecMsg::Stop => break,
                }
                // A crash loses no more than the last second.
                if unsaved >= SAMPLE_RATE as usize {
                    unsaved = 0;
                    let _ = mix.flush();
                    tracks.values_mut().for_each(|w| drop(w.flush()));
                }
            }
            let _ = mix.finalize();
            for (_, w) in tracks {
                let _ = w.finalize();
            }
        });
        Self { entry, tx, worker, frames_written }
    }
}

pub struct Recorder {
    active: Option<ActiveSession>,
    /// Tracks are voices: one channel of 16 bits, a third of the size.
    pub voice_tracks: bool,
    pub audition: Option<AuditionPlayer>,
}

impl Default for Recorder {
    fn default() -> Self {
        Self::new()
    }
}

impl Recorder {
    pub fn new() -> Self {
        Self {
            active: None,
            voice_tracks: false,
            audition: None,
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
        let parent = recordings_dir()?;
        std::fs::create_dir_all(&parent)?;
        // Two recordings can start in the same second.
        let id = (0..)
            .map(|n| if n == 0 { format!("rec-{now}") } else { format!("rec-{now}-{n}") })
            .find(|id| !parent.join(id).exists())
            .context("name the recording")?;
        let dir = parent.join(&id);
        std::fs::create_dir(&dir)?;

        let mix_file = dir.join("mix.wav");
        let spec = |channels, bits_per_sample| WavSpec {
            channels,
            sample_rate: SAMPLE_RATE as u32,
            bits_per_sample,
            sample_format: SampleFormat::Int,
        };
        let mix_writer = WavWriter::create(&mix_file, spec(2, 24))?;
        let mut track_writers = BTreeMap::new();
        let mut track_files = vec![];
        if tracks == Tracks::Multi {
            let spec = if self.voice_tracks { spec(1, 16) } else { spec(2, 24) };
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
            loudness: None,
            levelled_db: None,
            peaks: vec![],
        };
        save_recording_meta(&entry)?;
        self.active = Some(ActiveSession::new(entry, mix_writer, track_writers));
        Ok(())
    }

    /// Go on with a recording that was cut off, for example by a restart.
    pub fn resume(&mut self, dir: &Path) -> Result<()> {
        let saved = std::fs::read_to_string(dir.join("recording.json"))?;
        let entry: RecordingEntry = serde_json::from_str(&saved)?;
        let mix_writer = WavWriter::append(&entry.mix_file)?;
        let mut track_writers = BTreeMap::new();
        for path in &entry.track_files {
            let key = path.file_stem().context("name of a track")?.to_string_lossy().into_owned();
            track_writers.insert(key, WavWriter::append(path)?);
        }
        self.active = Some(ActiveSession::new(entry, mix_writer, track_writers));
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
        }
    }

    /// Non-blocking push from the audio processing cycle.
    pub fn push_mix(&mut self, frames: &[[f32; 2]]) {
        if let Some(session) = &mut self.active {
            session.frames_written += frames.len() as u64;
            let _ = session.tx.try_send(RecMsg::Mix(frames.to_vec()));
        }
    }

    pub fn push_track(&mut self, key: &str, frames: &[[f32; 2]]) {
        if let Some(session) = &mut self.active
            && session.entry.tracks == Tracks::Multi
        {
            let _ = session
                .tx
                .try_send(RecMsg::Track(key.to_owned(), frames.to_vec()));
        }
    }

    /// Finalises the WAV files, then levels and analyses the mix on a background thread.
    /// The entry returned here has no loudness or peaks yet. [`analysis_generation`] changes
    /// once they are saved.
    pub fn stop(&mut self, auto_level: bool) -> Result<Option<RecordingEntry>> {
        let Some(mut session) = self.active.take() else {
            return Ok(None);
        };
        let _ = session.tx.send(RecMsg::Stop);
        let _ = session.worker.join();
        session.entry.duration_secs = session.frames_written as f64 / SAMPLE_RATE as f64;
        save_recording_meta(&session.entry)?;
        let entry = session.entry.clone();
        thread::spawn(move || {
            if analyse_recording(session.entry, auto_level).is_ok() {
                ANALYSIS_GENERATION.fetch_add(1, Ordering::SeqCst);
            }
        });
        Ok(Some(entry))
    }

    pub fn mix_audition(&mut self, out: &mut [[f32; 2]]) {
        let Some(player) = &mut self.audition else {
            return;
        };
        for frame in out.iter_mut() {
            if player.pos >= player.frames.len() {
                self.audition = None;
                return;
            }
            let s = player.frames[player.pos];
            frame[0] += s[0];
            frame[1] += s[1];
            player.pos += 1;
        }
    }

    /// Moves the audition position to `seconds`, kept within the file.
    pub fn seek(&mut self, seconds: f64) {
        if let Some(p) = &mut self.audition {
            let frame = (seconds.max(0.0) * p.sample_rate.max(1) as f64) as usize;
            p.pos = frame.min(p.frames.len());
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
                ..RecorderState::default()
            },
            None => RecorderState::default(),
        };
        if let Some(p) = &self.audition {
            st.playing = Some(p.path.display().to_string());
            st.play_position_secs = p.pos as f64 / p.sample_rate.max(1) as f64;
            st.play_duration_secs = p.frames.len() as f64 / p.sample_rate.max(1) as f64;
        }
        st
    }
}

pub struct AuditionPlayer {
    pub path: PathBuf,
    pub frames: Vec<[f32; 2]>,
    pub sample_rate: u32,
    pub pos: usize,
}

impl AuditionPlayer {
    pub fn open(path: &Path) -> Result<Self> {
        let (frames, sample_rate) = read_wav_stereo(path)?;
        Ok(Self {
            path: path.to_path_buf(),
            frames,
            sample_rate,
            pos: 0,
        })
    }
}

/// Bumped each time a recording's loudness and peaks are saved. The service compares it to
/// decide when to send the recordings list again.
static ANALYSIS_GENERATION: AtomicU64 = AtomicU64::new(0);
static BACKFILL_RUNNING: AtomicBool = AtomicBool::new(false);

pub fn analysis_generation() -> u64 {
    ANALYSIS_GENERATION.load(Ordering::SeqCst)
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
pub struct Analysis {
    /// Set only when the frames were levelled and must be written back.
    pub levelled_db: Option<f64>,
    pub loudness: f64,
    pub peaks: Vec<f32>,
}

/// Levels `frames` to -16 LUFS with a -1 dBFS ceiling when `auto_level` is on and the mix is
/// above -55 LUFS, so that an empty room stays quiet. Gain is limited to -12..=+30 dB. Peaks and loudness describe the frames
/// as they are after this call.
pub fn level_mix(frames: &mut [[f32; 2]], sample_rate: u32, auto_level: bool) -> Analysis {
    let measured = integrated_lufs(frames, sample_rate);
    let levelled_db = (auto_level && measured > -55.0).then(|| {
        level_to_target(frames, sample_rate, measured, -16.0, -1.0, (-12.0, 30.0))
    });
    let loudness = if levelled_db.is_some() {
        integrated_lufs(frames, sample_rate)
    } else {
        measured
    };
    Analysis {
        levelled_db,
        loudness,
        peaks: peaks(frames),
    }
}

/// Up to [`PEAKS`] maxima of |sample| over evenly sized spans of `frames`.
pub fn peaks(frames: &[[f32; 2]]) -> Vec<f32> {
    let bins = PEAKS.min(frames.len());
    (0..bins)
        .map(|i| {
            let start = i * frames.len() / bins;
            let end = (i + 1) * frames.len() / bins;
            frames[start..end]
                .iter()
                .fold(0.0f32, |max, f| max.max(f[0].abs()).max(f[1].abs()))
        })
        .collect()
}

/// Levels the mix file of `entry` in place when asked, then saves loudness and peaks to the
/// recording metadata. The levelled file replaces mix.wav by a rename, so readers see one
/// complete file.
fn analyse_recording(mut entry: RecordingEntry, auto_level: bool) -> Result<()> {
    let (mut frames, sample_rate) = read_wav_stereo(&entry.mix_file)?;
    let analysis = level_mix(&mut frames, sample_rate, auto_level);
    if analysis.levelled_db.is_some() {
        let tmp = entry.dir.join("mix.levelling.wav");
        write_wav_stereo(&tmp, &frames, sample_rate, 24)?;
        std::fs::rename(&tmp, &entry.mix_file)?;
    }
    // The recording may have been renamed or deleted while this ran.
    let saved = std::fs::read_to_string(entry.dir.join("recording.json"))
        .context("the recording was deleted")?;
    entry = serde_json::from_str(&saved)?;
    entry.levelled_db = analysis.levelled_db;
    entry.loudness = Some(analysis.loudness);
    entry.peaks = analysis.peaks;
    save_recording_meta(&entry)
}

/// Computes loudness and peaks for listed recordings that lack them, without changing audio.
/// Runs on one background thread at a time. Recordings that fail are skipped, and the
/// generation only moves when something was saved, so a broken file cannot cause a loop.
pub fn backfill_analysis(entries: &[RecordingEntry]) {
    let missing: Vec<RecordingEntry> = entries
        .iter()
        .filter(|e| e.loudness.is_none() && e.mix_file.exists())
        .cloned()
        .collect();
    if missing.is_empty() || BACKFILL_RUNNING.swap(true, Ordering::SeqCst) {
        return;
    }
    thread::spawn(move || {
        for entry in missing {
            if analyse_recording(entry, false).is_ok() {
                ANALYSIS_GENERATION.fetch_add(1, Ordering::SeqCst);
            }
        }
        BACKFILL_RUNNING.store(false, Ordering::SeqCst);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(amplitude: f32, seconds: usize, sample_rate: u32) -> Vec<[f32; 2]> {
        (0..seconds * sample_rate as usize)
            .map(|n| {
                let s = amplitude * (std::f32::consts::TAU * 1000.0 * n as f32 / sample_rate as f32).sin();
                [s, s]
            })
            .collect()
    }

    #[test]
    fn a_minus_45_lufs_tone_levels_to_minus_16_under_the_ceiling() {
        let sr = 48_000;
        // A 1 kHz sine of amplitude A on both channels measures -0.691 + 20 log10(A) LUFS.
        let mut frames = tone(0.0061, 4, sr);
        let before = integrated_lufs(&frames, sr);
        assert!((before + 45.0).abs() < 1.0, "before: {before}");
        let analysis = level_mix(&mut frames, sr, true);
        assert!(analysis.levelled_db.is_some());
        assert!((analysis.loudness + 16.0).abs() <= 1.0, "after: {}", analysis.loudness);
        let peak_db = 20.0 * analysis.peaks.iter().fold(0.0f32, |m, &p| m.max(p)).log10();
        assert!(peak_db <= -1.0 + 0.1, "peak: {peak_db}");
    }

    #[test]
    fn auto_level_off_keeps_the_audio_and_still_measures() {
        let sr = 48_000;
        let mut frames = tone(0.0061, 2, sr);
        let original = frames.clone();
        let analysis = level_mix(&mut frames, sr, false);
        assert!(analysis.levelled_db.is_none());
        assert_eq!(frames, original);
        assert!((analysis.loudness + 45.0).abs() < 1.0);
    }

    #[test]
    fn near_silence_is_not_levelled() {
        let sr = 48_000;
        let mut frames = vec![[0.0f32; 2]; sr as usize];
        let analysis = level_mix(&mut frames, sr, true);
        assert!(analysis.levelled_db.is_none());
        assert!(analysis.peaks.iter().all(|&p| p == 0.0));
    }

    #[test]
    fn peaks_take_the_max_of_each_span() {
        // Four frames are fewer than PEAKS, so each frame is its own span.
        let frames = [[0.1, -0.4], [0.2, 0.0], [-0.9, 0.3], [0.0, 0.0]];
        assert_eq!(peaks(&frames), vec![0.4, 0.2, 0.9, 0.0]);
    }

    #[test]
    fn peak_count_is_capped_and_short_files_get_one_per_frame() {
        let long = vec![[0.5f32, 0.5]; PEAKS * 3];
        assert_eq!(peaks(&long).len(), PEAKS);
        let short = vec![[0.5f32, 0.5]; 7];
        assert_eq!(peaks(&short).len(), 7);
        assert!(peaks(&[]).is_empty());
    }

    #[test]
    fn seek_clamps_to_the_file() {
        let mut rec = Recorder::new();
        rec.audition = Some(AuditionPlayer {
            path: PathBuf::from("mix.wav"),
            frames: vec![[0.0; 2]; 100],
            sample_rate: 10,
            pos: 0,
        });
        rec.seek(3.0);
        assert_eq!(rec.audition.as_ref().unwrap().pos, 30);
        rec.seek(-1.0);
        assert_eq!(rec.audition.as_ref().unwrap().pos, 0);
        rec.seek(1000.0);
        assert_eq!(rec.audition.as_ref().unwrap().pos, 100);
    }

    #[test]
    fn default_name_is_a_local_day_and_time() {
        let name = default_recording_name(1_766_430_300);
        let parts: Vec<&str> = name.split(' ').collect();
        assert_eq!(parts.len(), 3, "{name}");
        assert!(parts[2].contains(':'), "{name}");
    }
}
