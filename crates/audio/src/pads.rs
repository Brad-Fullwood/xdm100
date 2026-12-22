//! SMART Pads engine: audio file decoding (WAV/MP3/OGG/FLAC/AAC), 64-pad playback state,
//! Voice FX triggers, Mixer Actions (Censor, Trash-Talk, Fade, Backchannel, Ducking) and MIDI.
use crate::dsp::{SAMPLE_RATE, db_to_lin};
use anyhow::{Context, Result, bail};
use midir::{MidiOutput, MidiOutputConnection, os::unix::VirtualOutput};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    f32::consts::TAU,
    fs::File,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use symphonia::core::{
    audio::SampleBuffer,
    codecs::DecoderOptions,
    errors::Error as SymphoniaError,
    formats::FormatOptions,
    io::MediaSourceStream,
    meta::MetadataOptions,
    probe::Hint,
};
use xdm100_core::mixer::{
    ActiveActions, Midi, MixerAction, Pad, PadAction, PadStatus, Pads, Play, Sample, Source, Voice,
};

/// Decode any supported audio file into 48 kHz stereo `f32` frames.
pub fn decode_audio_file(path: &Path) -> Result<Vec<[f32; 2]>> {
    let file = File::open(path).with_context(|| format!("open pad audio {}", path.display()))?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }
    let probed = symphonia::default::get_probe()
        .format(&hint, mss, &FormatOptions::default(), &MetadataOptions::default())
        .with_context(|| format!("probe audio format for {}", path.display()))?;
    let mut format = probed.format;
    let track = format
        .default_track()
        .context("audio file has no default track")?;
    let track_id = track.id;
    let sr = track.codec_params.sample_rate.unwrap_or(SAMPLE_RATE as u32);
    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .context("create audio decoder")?;

    let mut raw: Vec<[f32; 2]> = Vec::new();
    loop {
        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(SymphoniaError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                break;
            }
            Err(SymphoniaError::ResetRequired) => continue,
            Err(e) => bail!("decode packet failed: {e}"),
        };
        if packet.track_id() != track_id {
            continue;
        }
        let decoded = match decoder.decode(&packet) {
            Ok(d) => d,
            Err(SymphoniaError::DecodeError(_)) => continue,
            Err(e) => bail!("decode audio failed: {e}"),
        };
        let spec = *decoded.spec();
        let ch = spec.channels.count().max(1);
        let mut buf = SampleBuffer::<f32>::new(decoded.capacity() as u64, spec);
        buf.copy_interleaved_ref(decoded);
        let samples = buf.samples();
        for frame in samples.chunks_exact(ch) {
            let l = frame[0];
            let r = if ch > 1 { frame[1] } else { l };
            raw.push([l, r]);
        }
    }

    if sr == SAMPLE_RATE as u32 || raw.is_empty() {
        return Ok(raw);
    }
    // Linear resample to 48 kHz
    let ratio = sr as f64 / SAMPLE_RATE as f64;
    let out_len = ((raw.len() as f64) / ratio).ceil() as usize;
    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let src_pos = i as f64 * ratio;
        let idx = (src_pos as usize).min(raw.len() - 1);
        let next = (idx + 1).min(raw.len() - 1);
        let frac = (src_pos - idx as f64) as f32;
        out.push([
            raw[idx][0] * (1.0 - frac) + raw[next][0] * frac,
            raw[idx][1] * (1.0 - frac) + raw[next][1] * frac,
        ]);
    }
    Ok(out)
}

struct PlayingSound {
    samples: Sound,
    start: usize,
    end: usize,
    pos: usize,
    gain: f32,
    repeat: bool,
    fade_in: usize,
    fade_out: usize,
    stopping: bool,
    stop_remaining: usize,
}

impl PlayingSound {
    fn progress(&self) -> f32 {
        let span = self.end.saturating_sub(self.start).max(1);
        let into = self.pos.saturating_sub(self.start).min(span);
        into as f32 / span as f32
    }
}

pub struct PadEngine {
    pads: Pads,
    sounds: Sounds,
    playing: BTreeMap<u8, PlayingSound>,
    resume_pos: HashMap<u8, usize>,
    /// Active voice pads in activation order (newest wins).
    active_voice_pads: Vec<u8>,
    /// Active mixer action pads.
    active_action_pads: BTreeSet<u8>,
    censor_phase: f32,
    censor_pos: usize,
    fade_gain: f32,
    duck_env: f32,
    duck_gain: f32,
    midi_out: Option<MidiOutputConnection>,
}

impl Default for PadEngine {
    fn default() -> Self {
        Self::new()
    }
}

type Sound = Arc<Vec<[f32; 2]>>;

/// The decoded sound files. Clones share them, so another thread can load while audio runs.
#[derive(Clone, Default)]
pub struct Sounds(Arc<Mutex<HashMap<PathBuf, Sound>>>);

impl Sounds {
    fn get(&self, file: &Path) -> Option<Sound> {
        self.0.lock().unwrap().get(file).cloned()
    }

    /// Read the files these pads play. This takes a while, so never call it from the audio thread.
    pub fn load(&self, pads: &Pads) {
        for pad in pads.values() {
            let file = match &pad.action {
                PadAction::Sound(s) => &s.file,
                PadAction::Mixer {
                    action: MixerAction::Censor { file: Some(f) },
                    ..
                } => f,
                _ => continue,
            };
            if file.as_os_str().is_empty() || self.get(file).is_some() {
                continue;
            }
            match decode_audio_file(file) {
                Ok(sound) => drop(self.0.lock().unwrap().insert(file.clone(), Arc::new(sound))),
                Err(e) => eprintln!("pad sound {}: {e:#}", file.display()),
            }
        }
    }
}

impl PadEngine {
    pub fn with_sounds(sounds: Sounds) -> Self {
        Self { sounds, ..Self::new() }
    }

    pub fn new() -> Self {
        let midi_out = MidiOutput::new("UNIFY")
            .ok()
            .and_then(|out| out.create_virtual("UNIFY MIDI Out").ok());
        Self {
            pads: BTreeMap::new(),
            sounds: Sounds::default(),
            playing: BTreeMap::new(),
            resume_pos: HashMap::new(),
            active_voice_pads: vec![],
            active_action_pads: BTreeSet::new(),
            censor_phase: 0.0,
            censor_pos: 0,
            fade_gain: 1.0,
            duck_env: 0.0,
            duck_gain: 1.0,
            midi_out,
        }
    }

    pub fn set_pads(&mut self, pads: Pads) {
        self.playing.retain(|id, _| pads.contains_key(id));
        self.active_voice_pads.retain(|id| pads.contains_key(id));
        self.active_action_pads.retain(|id| pads.contains_key(id));
        self.pads = pads;
    }

    /// Inject a pre-decoded sound buffer directly (useful for unit tests and built-in tones).
    pub fn preload_buffer(&mut self, key: PathBuf, samples: Vec<[f32; 2]>) {
        self.sounds.0.lock().unwrap().insert(key, Arc::new(samples));
    }

    pub fn press(&mut self, id: u8) {
        let Some(pad) = self.pads.get(&id).cloned() else {
            return;
        };
        match pad.action {
            PadAction::Sound(sample) => self.trigger_sound(id, &sample),
            PadAction::Voice { latch, .. } => {
                if latch {
                    if let Some(pos) = self.active_voice_pads.iter().position(|&p| p == id) {
                        self.active_voice_pads.remove(pos);
                    } else {
                        self.active_voice_pads.push(id);
                    }
                } else if !self.active_voice_pads.contains(&id) {
                    self.active_voice_pads.push(id);
                }
            }
            PadAction::Mixer { latch, .. } => {
                if latch {
                    if !self.active_action_pads.remove(&id) {
                        self.active_action_pads.insert(id);
                    }
                } else {
                    self.active_action_pads.insert(id);
                }
            }
            PadAction::Midi(midi) => {
                if midi.on_press {
                    self.send_midi(&midi, true);
                }
            }
        }
    }

    pub fn release(&mut self, id: u8) {
        let Some(pad) = self.pads.get(&id).cloned() else {
            return;
        };
        match pad.action {
            PadAction::Sound(sample) if sample.play == Play::Hold => {
                self.stop_sound(id, sample.resume);
            }
            PadAction::Voice { latch: false, .. } => {
                self.active_voice_pads.retain(|&p| p != id);
            }
            PadAction::Mixer { latch: false, .. } => {
                self.active_action_pads.remove(&id);
            }
            PadAction::Midi(midi) if midi.on_release => {
                self.send_midi(&midi, false);
            }
            _ => {}
        }
    }

    pub fn stop_all(&mut self) {
        self.playing.clear();
        self.active_voice_pads.clear();
        self.active_action_pads.clear();
    }

    fn trigger_sound(&mut self, id: u8, sample: &Sample) {
        if sample.play == Play::Toggle && self.playing.contains_key(&id) {
            self.stop_sound(id, sample.resume);
            return;
        }
        let Some(samples) = self.sounds.get(&sample.file) else {
            return;
        };
        if samples.is_empty() {
            return;
        }
        let start = ((sample.start.max(0.0) * SAMPLE_RATE as f64) as usize).min(samples.len() - 1);
        let end = sample
            .stop
            .map(|s| ((s.max(0.0) * SAMPLE_RATE as f64) as usize).min(samples.len()))
            .unwrap_or(samples.len())
            .max(start + 1);
        let pos = if sample.resume {
            self.resume_pos
                .get(&id)
                .copied()
                .filter(|&p| p >= start && p < end)
                .unwrap_or(start)
        } else {
            start
        };
        let fade_in = (sample.fade_in.max(0.0) * SAMPLE_RATE as f64) as usize;
        let fade_out = (sample.fade_out.max(0.0) * SAMPLE_RATE as f64) as usize;
        self.playing.insert(
            id,
            PlayingSound {
                samples,
                start,
                end,
                pos,
                gain: db_to_lin(sample.gain.clamp(-48.0, 18.0) as f32),
                repeat: sample.repeat,
                fade_in,
                fade_out,
                stopping: false,
                stop_remaining: 0,
            },
        );
    }

    fn stop_sound(&mut self, id: u8, resume: bool) {
        if let Some(st) = self.playing.get_mut(&id) {
            if resume {
                self.resume_pos.insert(id, st.pos);
            }
            if st.fade_out > 0 {
                st.stopping = true;
                st.stop_remaining = st.fade_out;
            } else {
                self.playing.remove(&id);
            }
        }
    }

    fn send_midi(&mut self, midi: &Midi, press: bool) {
        let Some(conn) = &mut self.midi_out else {
            return;
        };
        let ch = midi.channel.saturating_sub(1).min(15);
        let num = midi.number.min(127);
        let val = midi.value.min(127);
        let msg = if midi.note {
            let status = if press { 0x90 | ch } else { 0x80 | ch };
            [status, num, if press { val } else { 0 }]
        } else {
            [0xb0 | ch, num, val]
        };
        let _ = conn.send(&msg);
    }

    /// A pad sound is playing, or a voice or action pad is held.
    pub fn is_busy(&self) -> bool {
        !self.playing.is_empty() || !self.active_voice_pads.is_empty() || !self.active_action_pads.is_empty()
    }

    pub fn active_voice(&self) -> Option<Voice> {
        let id = *self.active_voice_pads.last()?;
        match &self.pads.get(&id)?.action {
            PadAction::Voice { voice, .. } => Some(voice.clone()),
            _ => None,
        }
    }

    pub fn active_actions(&self) -> ActiveActions {
        let mut a = ActiveActions::default();
        for id in &self.active_action_pads {
            if let Some(Pad {
                action: PadAction::Mixer { action, .. },
                ..
            }) = self.pads.get(id)
            {
                match action {
                    MixerAction::Censor { .. } => a.censor = true,
                    MixerAction::TrashTalk => a.trash_talk = true,
                    MixerAction::Fade { .. } => a.faded = true,
                    MixerAction::BackChannel { .. } => a.backchannel = true,
                    MixerAction::Ducking { .. } => a.ducking = true,
                }
            }
        }
        a
    }

    pub fn backchannel_sources(&self) -> Option<BTreeSet<Source>> {
        let mut merged = BTreeSet::new();
        let mut any = false;
        for id in &self.active_action_pads {
            if let Some(Pad {
                action:
                    PadAction::Mixer {
                        action: MixerAction::BackChannel { sources },
                        ..
                    },
                ..
            }) = self.pads.get(id)
            {
                any = true;
                merged.extend(sources.iter().cloned());
            }
        }
        any.then_some(merged)
    }

    pub fn fade_params(&self) -> (bool, f32, f32, bool) {
        for id in &self.active_action_pads {
            if let Some(Pad {
                action:
                    PadAction::Mixer {
                        action:
                            MixerAction::Fade {
                                in_seconds,
                                out_seconds,
                                exclude_host,
                            },
                        ..
                    },
                ..
            }) = self.pads.get(id)
            {
                return (
                    true,
                    (*in_seconds as f32).clamp(0.05, 10.0),
                    (*out_seconds as f32).clamp(0.05, 10.0),
                    *exclude_host,
                );
            }
        }
        // Use any configured fade pad's in_seconds when returning from fade
        for pad in self.pads.values() {
            if let PadAction::Mixer {
                action:
                    MixerAction::Fade {
                        in_seconds,
                        out_seconds,
                        exclude_host,
                    },
                ..
            } = &pad.action
            {
                return (
                    false,
                    (*in_seconds as f32).clamp(0.05, 10.0),
                    (*out_seconds as f32).clamp(0.05, 10.0),
                    *exclude_host,
                );
            }
        }
        (false, 0.5, 0.5, false)
    }

    pub fn ducking_depth_db(&self) -> Option<f32> {
        for id in &self.active_action_pads {
            if let Some(Pad {
                action:
                    PadAction::Mixer {
                        action: MixerAction::Ducking { depth },
                        ..
                    },
                ..
            }) = self.pads.get(id)
            {
                return Some((*depth as f32).clamp(-36.0, 0.0));
            }
        }
        None
    }

    /// Update fade and ducking gains for `n_frames` using the host mic's RMS/peak level,
    /// and render pad playback audio into `out`.
    pub fn render(&mut self, out: &mut [[f32; 2]], host_peak: f32) -> (f32, f32, bool) {
        out.fill([0.0, 0.0]);
        let mut finished = vec![];
        for (&id, st) in &mut self.playing {
            for frame in out.iter_mut() {
                if st.pos >= st.end {
                    if st.repeat && !st.stopping {
                        st.pos = st.start;
                    } else {
                        finished.push(id);
                        break;
                    }
                }
                let mut env = 1.0f32;
                let into = st.pos - st.start;
                if st.fade_in > 0 && into < st.fade_in {
                    env *= into as f32 / st.fade_in as f32;
                }
                let left = st.end - st.pos;
                if st.fade_out > 0 && left < st.fade_out && !st.repeat {
                    env *= left as f32 / st.fade_out as f32;
                }
                if st.stopping {
                    if st.stop_remaining == 0 {
                        finished.push(id);
                        break;
                    }
                    env *= st.stop_remaining as f32 / st.fade_out.max(1) as f32;
                    st.stop_remaining -= 1;
                }
                let s = st.samples[st.pos];
                let g = st.gain * env;
                frame[0] += s[0] * g;
                frame[1] += s[1] * g;
                st.pos += 1;
            }
        }
        for id in finished {
            self.playing.remove(&id);
            self.resume_pos.remove(&id);
        }

        // Update smooth Fade envelope
        let (faded, in_secs, out_secs, exclude_host) = self.fade_params();
        let step = if faded {
            -(out.len() as f32 / (out_secs * SAMPLE_RATE))
        } else {
            out.len() as f32 / (in_secs * SAMPLE_RATE)
        };
        self.fade_gain = (self.fade_gain + step).clamp(0.0, 1.0);

        // Update smooth Auto-Ducking envelope
        if let Some(depth_db) = self.ducking_depth_db() {
            let speaking = host_peak > 0.03; // ~ -30 dBFS
            self.duck_env = if speaking {
                1.0
            } else {
                (self.duck_env - out.len() as f32 / (0.4 * SAMPLE_RATE)).max(0.0)
            };
            let target = if self.duck_env > 0.1 {
                db_to_lin(depth_db)
            } else {
                1.0
            };
            let coeff = if target < self.duck_gain { 0.85 } else { 0.96 };
            self.duck_gain = coeff * self.duck_gain + (1.0 - coeff) * target;
        } else {
            self.duck_env = 0.0;
            self.duck_gain = 0.9 * self.duck_gain + 0.1;
        }

        (self.fade_gain, self.duck_gain, exclude_host)
    }

    /// Generate censor bleep (1 kHz sine or custom file) into `out`.
    pub fn render_censor(&mut self, out: &mut [[f32; 2]]) {
        let custom_file = self.active_action_pads.iter().find_map(|id| {
            if let Some(Pad {
                action:
                    PadAction::Mixer {
                        action: MixerAction::Censor { file: Some(f) },
                        ..
                    },
                ..
            }) = self.pads.get(id)
            {
                self.sounds.get(f)
            } else {
                None
            }
        });
        if let Some(buf) = custom_file
            && !buf.is_empty()
        {
            for frame in out.iter_mut() {
                *frame = buf[self.censor_pos % buf.len()];
                self.censor_pos = (self.censor_pos + 1) % buf.len();
            }
            return;
        }
        for frame in out.iter_mut() {
            let v = (self.censor_phase * TAU).sin() * 0.25;
            self.censor_phase = (self.censor_phase + 1000.0 / SAMPLE_RATE) % 1.0;
            *frame = [v, v];
        }
    }

    pub fn statuses(&self) -> BTreeMap<u8, PadStatus> {
        let mut map = BTreeMap::new();
        for (&id, st) in &self.playing {
            map.insert(
                id,
                PadStatus {
                    active: true,
                    progress: st.progress(),
                },
            );
        }
        for &id in &self.active_voice_pads {
            map.insert(
                id,
                PadStatus {
                    active: true,
                    progress: 1.0,
                },
            );
        }
        for &id in &self.active_action_pads {
            map.insert(
                id,
                PadStatus {
                    active: true,
                    progress: 1.0,
                },
            );
        }
        map
    }
}
