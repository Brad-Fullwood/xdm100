//! Non-blocking stereo and multitrack WAV recorder + built-in audition player.
use crate::{dsp::SAMPLE_RATE, export::read_wav_stereo};
use anyhow::Result;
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
use xdm100_core::{
    mixer::Tracks,
    recording::{Marker, RecorderState, RecordingEntry, recordings_dir, save_recording_meta},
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

pub struct Recorder {
    active: Option<ActiveSession>,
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
            audition: None,
        }
    }

    pub fn is_recording(&self) -> bool {
        self.active.is_some()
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
        let id = format!("rec-{now}");
        let display_name = name
            .map(|n| n.trim().to_owned())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| format!("Recording {now}"));
        let dir = recordings_dir()?.join(&id);
        std::fs::create_dir_all(&dir)?;

        let mix_file = dir.join("mix.wav");
        let spec = WavSpec {
            channels: 2,
            sample_rate: SAMPLE_RATE as u32,
            bits_per_sample: 24,
            sample_format: SampleFormat::Int,
        };
        let mut mix_writer = WavWriter::create(&mix_file, spec)?;
        let mut track_writers: BTreeMap<String, WavWriter<BufWriter<File>>> = BTreeMap::new();
        let mut track_files = vec![];
        if tracks == Tracks::Multi {
            for key in channel_keys {
                let path = dir.join(format!("{key}.wav"));
                track_writers.insert(key.clone(), WavWriter::create(&path, spec)?);
                track_files.push(path);
            }
        }

        let (tx, rx) = sync_channel::<RecMsg>(256);
        let worker = thread::spawn(move || {
            let write_frames = |w: &mut WavWriter<BufWriter<File>>, frames: &[[f32; 2]]| {
                for &[l, r] in frames {
                    let _ = w.write_sample((l.clamp(-1.0, 1.0) * 8_388_607.0) as i32);
                    let _ = w.write_sample((r.clamp(-1.0, 1.0) * 8_388_607.0) as i32);
                }
            };
            while let Ok(msg) = rx.recv() {
                match msg {
                    RecMsg::Mix(frames) => write_frames(&mut mix_writer, &frames),
                    RecMsg::Track(key, frames) => {
                        if let Some(w) = track_writers.get_mut(&key) {
                            write_frames(w, &frames);
                        }
                    }
                    RecMsg::Stop => break,
                }
            }
            let _ = mix_writer.finalize();
            for (_, w) in track_writers {
                let _ = w.finalize();
            }
        });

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
        self.active = Some(ActiveSession {
            entry,
            tx,
            worker,
            frames_written: 0,
        });
        Ok(())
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

    pub fn stop(&mut self) -> Result<Option<RecordingEntry>> {
        let Some(mut session) = self.active.take() else {
            return Ok(None);
        };
        let _ = session.tx.send(RecMsg::Stop);
        let _ = session.worker.join();
        session.entry.duration_secs = session.frames_written as f64 / SAMPLE_RATE as f64;
        save_recording_meta(&session.entry)?;
        Ok(Some(session.entry))
    }

    pub fn start_audition(&mut self, path: Option<&Path>) -> Result<()> {
        match path {
            None => {
                self.audition = None;
                Ok(())
            }
            Some(p) => {
                let (frames, sr) = read_wav_stereo(p)?;
                self.audition = Some(AuditionPlayer {
                    path: p.to_path_buf(),
                    frames,
                    sample_rate: sr,
                    pos: 0,
                });
                Ok(())
            }
        }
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
