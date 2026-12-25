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
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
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
    ActiveActions, Midi, MixerAction, Pad, PadAction, PadSound, PadStatus, Pads, Play, Sample, Source, Voice,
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

/// A pad's sound at its start, or at `from` where that is inside the part it plays.
fn playing(samples: Sound, sample: &Sample, from: Option<usize>) -> Option<PlayingSound> {
    if samples.is_empty() {
        return None;
    }
    let frames = |secs: f64| (secs.max(0.0) * f64::from(SAMPLE_RATE)) as usize;
    let start = frames(sample.start).min(samples.len() - 1);
    let end = sample.stop.map_or(samples.len(), |s| frames(s).min(samples.len())).max(start + 1);
    Some(PlayingSound {
        start,
        end,
        pos: from.filter(|p| (start..end).contains(p)).unwrap_or(start),
        gain: db_to_lin(sample.gain.clamp(-48.0, 18.0) as f32),
        repeat: sample.repeat,
        fade_in: frames(sample.fade_in),
        fade_out: frames(sample.fade_out),
        stopping: false,
        stop_remaining: 0,
        samples,
    })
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
    /// The sound of a pad that only the user hears.
    preview: Option<(u8, PlayingSound)>,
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

/// The parts a sound is divided in for its picture, enough for a wide window.
const PEAKS: usize = 600;

/// The decoded sound files. Clones share them, so another thread can load while audio runs.
#[derive(Clone, Default)]
pub struct Sounds(Arc<Loaded>);

#[derive(Default)]
struct Loaded {
    sounds: Mutex<HashMap<PathBuf, Sound>>,
    /// For the pictures. Apart from the sounds, because the audio thread waits for those.
    about: Mutex<BTreeMap<PathBuf, PadSound>>,
    /// Goes up when `about` changes.
    generation: AtomicU64,
}

fn describe(sound: &[[f32; 2]]) -> PadSound {
    let part = sound.len().div_ceil(PEAKS).max(1);
    let peak = |part: &[[f32; 2]]| part.iter().flatten().fold(0.0f32, |top, s| top.max(s.abs()));
    PadSound {
        secs: sound.len() as f64 / f64::from(SAMPLE_RATE),
        // Three decimals are more than a picture shows, and a third of the text to send.
        peaks: sound.chunks(part).map(|p| (peak(p) * 1000.0).round() / 1000.0).collect(),
        failed: None,
    }
}

impl Sounds {
    fn get(&self, file: &Path) -> Option<Sound> {
        self.0.sounds.lock().unwrap().get(file).cloned()
    }

    pub fn generation(&self) -> u64 {
        self.0.generation.load(Ordering::Acquire)
    }

    pub fn about(&self) -> BTreeMap<PathBuf, PadSound> {
        self.0.about.lock().unwrap().clone()
    }

    fn tell(&self, file: &Path, about: PadSound) {
        let mut all = self.0.about.lock().unwrap();
        if all.get(file) != Some(&about) {
            all.insert(file.to_owned(), about);
            self.0.generation.fetch_add(1, Ordering::Release);
        }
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
                Ok(sound) => {
                    let about = describe(&sound);
                    self.0.sounds.lock().unwrap().insert(file.clone(), Arc::new(sound));
                    self.tell(file, about);
                }
                Err(e) => {
                    eprintln!("pad sound {}: {e:#}", file.display());
                    let why = if file.exists() { "This file is not a sound that can be played." } else { "The file is not there any more." };
                    self.tell(file, PadSound { failed: Some(why.into()), ..PadSound::default() });
                }
            }
        }
    }
}

impl PlayingSound {
    /// Adds the next frames to `out`. True once it is at its end.
    fn play(&mut self, out: &mut [[f32; 2]]) -> bool {
        for frame in out {
            if self.pos >= self.end {
                if !self.repeat || self.stopping {
                    return true;
                }
                self.pos = self.start;
            }
            let mut env = 1.0f32;
            let into = self.pos - self.start;
            if self.fade_in > 0 && into < self.fade_in {
                env *= into as f32 / self.fade_in as f32;
            }
            let left = self.end - self.pos;
            if self.fade_out > 0 && left < self.fade_out && !self.repeat {
                env *= left as f32 / self.fade_out as f32;
            }
            if self.stopping {
                if self.stop_remaining == 0 {
                    return true;
                }
                env *= self.stop_remaining as f32 / self.fade_out.max(1) as f32;
                self.stop_remaining -= 1;
            }
            let s = self.samples[self.pos];
            let g = self.gain * env;
            frame[0] += s[0] * g;
            frame[1] += s[1] * g;
            self.pos += 1;
        }
        false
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
            preview: None,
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
        self.preview.take_if(|(id, _)| !pads.contains_key(id));
        self.active_voice_pads.retain(|id| pads.contains_key(id));
        self.active_action_pads.retain(|id| pads.contains_key(id));
        self.pads = pads;
    }

    /// Inject a pre-decoded sound buffer directly (useful for unit tests and built-in tones).
    pub fn preload_buffer(&mut self, key: PathBuf, samples: Vec<[f32; 2]>) {
        self.sounds.0.sounds.lock().unwrap().insert(key, Arc::new(samples));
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

    /// Plays the sound of a pad once to the user alone, whatever a press would do, or stops that.
    pub fn preview(&mut self, id: u8) {
        let before = self.preview.take();
        if before.is_some_and(|(playing, _)| playing == id) {
            return;
        }
        let Some(Pad { action: PadAction::Sound(sample), .. }) = self.pads.get(&id) else { return };
        let once = Sample { repeat: false, resume: false, ..sample.clone() };
        self.preview = self.sounds.get(&once.file).and_then(|samples| playing(samples, &once, None)).map(|sound| (id, sound));
    }

    pub fn is_previewing(&self) -> bool {
        self.preview.is_some()
    }

    /// Adds the preview to what the user hears.
    pub fn render_preview(&mut self, out: &mut [[f32; 2]]) {
        if self.preview.as_mut().is_some_and(|(_, sound)| sound.play(out)) {
            self.preview = None;
        }
    }

    pub fn stop(&mut self, id: u8) {
        self.stop_sound(id, false);
    }

    pub fn stop_all(&mut self) {
        self.preview = None;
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
        let from = self.resume_pos.get(&id).copied().filter(|_| sample.resume);
        if let Some(sound) = playing(samples, sample, from) {
            self.playing.insert(id, sound);
        }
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
            if st.play(out) {
                finished.push(id);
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
        if let Some((id, sound)) = &self.preview {
            map.insert(*id, PadStatus { active: false, progress: sound.progress(), preview: true });
        }
        for (&id, st) in &self.playing {
            map.insert(
                id,
                PadStatus {
                    active: true,
                    progress: st.progress(),
                    preview: false,
                },
            );
        }
        for &id in &self.active_voice_pads {
            map.insert(
                id,
                PadStatus {
                    active: true,
                    progress: 1.0,
                    preview: false,
                },
            );
        }
        for &id in &self.active_action_pads {
            map.insert(
                id,
                PadStatus {
                    active: true,
                    progress: 1.0,
                    preview: false,
                },
            );
        }
        map
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use xdm100_core::mixer::Mix;

    #[test]
    fn a_preview_is_heard_by_the_user_alone_and_ends() {
        use crate::engine::MixEngine;
        let file = PathBuf::from("tone");
        let mut engine = MixEngine::new(Default::default());
        engine.pads.preload_buffer(file.clone(), vec![[0.5; 2]; 1000]);
        let sample = Sample { file, repeat: true, ..Sample::default() };
        engine.pads.set_pads([(3, Pad { name: String::new(), colour: 0, action: PadAction::Sound(sample) })].into());
        engine.pads.preview(3);
        assert!(engine.pads.is_previewing() && !engine.pads.is_busy(), "the mic stays closed");
        let out = engine.process(480, &HashMap::new());
        for (mix, sound) in &out.mixes {
            let loud = sound.iter().any(|f| f[0] != 0.0);
            assert_eq!(loud, *mix == Mix::Monitor, "{mix:?}");
        }
        assert_eq!(out.meters.channels[&Source::Pads.key()], [0.0; 2], "nor in the track of a recording");
        assert!(engine.pads.statuses()[&3].preview && !engine.pads.statuses()[&3].active);
        engine.process(960, &HashMap::new());
        assert!(!engine.pads.is_previewing(), "once, though the pad plays on a loop");
        engine.pads.preview(3);
        engine.pads.preview(3);
        assert!(!engine.pads.is_previewing(), "a second click stops it");
        engine.pads.preview(3);
        engine.pads.stop_all();
        assert!(!engine.pads.is_previewing());
    }

    #[test]
    fn a_file_is_described_once_and_a_bad_one_says_why() {
        let folder = std::env::temp_dir().join(format!("xdm100-pads-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let (good, bad) = (folder.join("good.wav"), folder.join("bad.wav"));
        let spec = hound::WavSpec { channels: 1, sample_rate: 48_000, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
        let mut wav = hound::WavWriter::create(&good, spec).unwrap();
        // Half a second of silence, then half a second at half of full scale.
        for i in 0..48_000 {
            wav.write_sample(if i < 24_000 { 0i16 } else { 16_384 }).unwrap();
        }
        wav.finalize().unwrap();
        std::fs::write(&bad, "words").unwrap();
        let pad = |file: &Path| Pad {
            name: String::new(),
            colour: 0,
            action: PadAction::Sound(Sample { file: file.to_owned(), ..Sample::default() }),
        };
        let gone = folder.join("gone.wav");
        let pads: Pads = [(0, pad(&good)), (1, pad(&bad)), (2, pad(&gone))].into();
        let sounds = Sounds::default();
        sounds.load(&pads);
        let about = sounds.about();
        assert_eq!(about[&good].secs, 1.0);
        assert!(about[&good].peaks.len() <= PEAKS && about[&good].peaks[0] == 0.0);
        assert_eq!(*about[&good].peaks.last().unwrap(), 0.5);
        assert!(about[&bad].failed.as_ref().is_some_and(|why| why.contains("not a sound")));
        assert!(about[&gone].failed.as_ref().is_some_and(|why| why.contains("not there")));
        let generation = sounds.generation();
        sounds.load(&pads);
        assert_eq!(sounds.generation(), generation, "nothing changed, so nobody is told again");
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
