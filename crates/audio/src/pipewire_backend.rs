//! Native Rust PipeWire backend (`libpipewire-0.3`): dynamically creates virtual UNIFY
//! sinks and sources ONLY while the mixer is enabled, leaving the raw XDM-100 untouched.
//! With the mixer off, the mic captures and the Monitor playback stream open only while something
//! needs them, and close after `DEMAND_HOLD` of quiet.
use crate::{
    check::MicCheck,
    compare::{Player, Playing, TakeRecorder},
    dsp::SAMPLE_RATE,
    engine::MixEngine,
    filter::{FilterSound, INTRO_NODE, Introductions, LINK_GROUP, Linked, PULSE_STARTED, StudioFilter},
    keeping::Kept,
    pads::{PadEngine, Sounds},
    recorder::AuditionPlayer,
    ring::{Epoch, MAX, Privacy, Ring},
    study::Part,
    taste::Taster,
    tune::{Heard, Listener},
};
use anyhow::{Context, Result, bail};
use pipewire::{
    self as pw,
    channel::{self, Sender as PwSender},
    properties::properties,
    spa::{
        param::audio::{AudioFormat, AudioInfoRaw},
        pod::Pod,
        utils::{Direction, result::AsyncSeq},
    },
    stream::{StreamFlags, StreamListener, StreamRc, StreamState},
};
use serde_json::Value;
use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap},
    path::PathBuf,
    rc::Rc,
    sync::{Arc, Mutex},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use xdm100_core::{
    apps::STUDIO_NODE,
    ipc::{AudioDevice, AudioDevices, CheckState, KeepingUp, Meters},
    mixer::{ActiveActions, Mix, Mixer, PadSound, PadStatus, Pads, Source, Tracks},
    protocol::Firmware,
    recording::RecorderState,
    settings::Sound,
    studio::{Studio, Tune},
    study::Taste,
};

pub(crate) const BLOCK_FRAMES: usize = 256;
const XDM_PREFIX: &str = "alsa_input.usb-R__DE_R__DE_XDM-100_";
const XDM_HEADPHONES_PREFIX: &str = "alsa_output.usb-R__DE_R__DE_XDM-100_";
/// How long the on-demand streams stay open after nothing needs them.
const DEMAND_HOLD: Duration = Duration::from_secs(2);
/// How long programs stay on the filter after studio sound is turned off. Moving them back makes a
/// short gap, and somebody who compares the two turns it on again soon.
const FILTER_HOLD: Duration = Duration::from_secs(10);

#[derive(Clone, Debug, Default)]
pub struct AudioSnapshot {
    pub running: bool,
    /// Most recent enforced transition. Zero while pending or the private filter is unavailable.
    pub privacy_generation: u64,
    pub meters: Meters,
    pub pad_status: BTreeMap<u8, PadStatus>,
    pub actions: ActiveActions,
    pub recorder: RecorderState,
    pub check: Option<CheckState>,
    /// A part of a recording is played over and over.
    pub tasting: bool,
    /// Seconds of the take that is being made.
    pub take: Option<f32>,
    /// The take, when it has ended.
    pub taken: Option<Arc<[f32]>>,
    pub comparing: bool,
    /// Where the voice set-up is while it listens.
    pub tune: Option<Tune>,
    /// What it heard, when it has finished.
    pub heard: Option<Arc<Heard>>,
    /// Changes when a recording's loudness and peaks are saved. See `recorder::analysis_generation`.
    pub analysis_generation: u64,
    /// What went wrong with a request.
    pub error: Option<String>,
    /// The audio engine has ended.
    pub failed: Option<String>,
}

enum EngineCmd {
    SetMixer(Mixer),
    SetHardware {
        firmware: Option<Firmware>,
        sound: Sound,
    },
    SetPads(Pads),
    SetStudio(Studio),
    /// Somebody looks at the spectrum.
    Watch(bool),
    Silence(bool, u64),
    PadPress(u8),
    PadRelease(u8),
    PadStopAll,
    PadStop(u8),
    PadPreview(u8),
    RecordStart {
        tracks: Tracks,
        name: Option<String>,
    },
    RecordStop,
    RecordMarker(String),
    /// Stop, and keep nothing of it.
    RecordDiscard,
    Audition(Option<Arc<PathBuf>>),
    Opened(Arc<PathBuf>, Result<AuditionPlayer, String>),
    StopPlaybackIn(PathBuf),
    SeekRecording(f64),
    PlaySpeed(f64),
    MicCheck(bool),
    MicCheckReplay,
    MicCheckAsCall(bool),
    Solo(Option<[f64; 2]>),
    Tune(bool),
    Taste(Option<Taste>),
    /// Make a take, or end it.
    Take(bool),
    Compare(Option<Playing>),
    SeekCompare(f64),
    /// What there is to play.
    TastePart(Option<Part>),
    SeekTaste(f64),
    Shutdown,
}

pub struct AudioHandle {
    tx: PwSender<EngineCmd>,
    snapshot: Arc<Mutex<AudioSnapshot>>,
    sounds: Sounds,
    kept: Arc<Kept>,
    thread: Option<JoinHandle<()>>,
}

struct Startup {
    mixer: Mixer,
    pads: Pads,
    studio: Studio,
    private_generation: Option<u64>,
}

impl AudioHandle {
    pub fn start(mixer: Mixer, pads: Pads, studio: Studio) -> Result<Self> {
        Self::start_with_privacy(mixer, pads, studio, None)
    }

    /// A replacement engine must reapply the requested gate before it discovers
    /// devices. A later Silence command can race the first capture callback.
    pub fn start_with_privacy(mixer: Mixer, pads: Pads, studio: Studio, private_generation: Option<u64>) -> Result<Self> {
        let (tx, rx) = channel::channel::<EngineCmd>();
        let snapshot = Arc::new(Mutex::new(AudioSnapshot::default()));
        let snap_bg = snapshot.clone();
        let sounds = Sounds::default();
        let (loading, for_engine) = (pads.clone(), sounds.clone());
        let kept = Arc::<Kept>::default();
        let keeping = kept.clone();

        let initial = Startup { mixer, pads, studio, private_generation };
        let thread = thread::Builder::new()
            .name("xdm100-pipewire".into())
            .spawn(move || {
                crate::priority::first();
                if let Err(e) = run_pipewire_loop(rx, snap_bg.clone(), initial, for_engine, keeping) {
                    let mut s = snap_bg.lock().unwrap();
                    s.running = false;
                    s.privacy_generation = 0;
                    s.failed = Some(format!("audio engine: {e:#}"));
                }
            })
            .context("spawn PipeWire audio thread")?;

        let handle = Self {
            tx,
            snapshot,
            sounds,
            kept,
            thread: Some(thread),
        };
        handle.load_sounds(loading);
        Ok(handle)
    }

    pub fn snapshot(&self) -> AudioSnapshot {
        self.snapshot.lock().unwrap().clone()
    }

    /// What went wrong since the last call.
    pub fn take_error(&self) -> Option<String> {
        self.snapshot.lock().unwrap().error.take()
    }

    pub fn take(&self, on: bool) {
        let _ = self.tx.send(EngineCmd::Take(on));
    }

    pub fn compare(&self, playing: Option<Playing>) {
        let _ = self.tx.send(EngineCmd::Compare(playing));
    }

    pub fn seek_compare(&self, seconds: f64) {
        let _ = self.tx.send(EngineCmd::SeekCompare(seconds));
    }

    pub fn taste(&self, taste: Option<Taste>) {
        let _ = self.tx.send(EngineCmd::Taste(taste));
    }

    pub fn taste_part(&self, part: Option<Part>) {
        let _ = self.tx.send(EngineCmd::TastePart(part));
    }

    pub fn seek_taste(&self, seconds: f64) {
        let _ = self.tx.send(EngineCmd::SeekTaste(seconds));
    }

    pub fn mic_check(&self, on: bool) {
        let _ = self.tx.send(EngineCmd::MicCheck(on));
    }

    /// Listen for the voice set-up, or stop.
    pub fn tune(&self, on: bool) {
        self.snapshot.lock().unwrap().heard = None;
        let _ = self.tx.send(EngineCmd::Tune(on));
    }

    pub fn mic_check_replay(&self) {
        let _ = self.tx.send(EngineCmd::MicCheckReplay);
    }

    /// Play the mic check as a call sends it.
    pub fn mic_check_as_call(&self, on: bool) {
        let _ = self.tx.send(EngineCmd::MicCheckAsCall(on));
    }

    /// Play only a part of the mic check, from one pitch to another in Hz.
    pub fn solo(&self, part: Option<[f64; 2]>) {
        let _ = self.tx.send(EngineCmd::Solo(part));
    }

    pub fn set_mixer(&self, mixer: Mixer) {
        let _ = self.tx.send(EngineCmd::SetMixer(mixer));
    }

    pub fn set_hardware(&self, firmware: Option<Firmware>, sound: Sound) {
        let _ = self.tx.send(EngineCmd::SetHardware { firmware, sound });
    }

    pub fn set_pads(&self, pads: Pads) {
        self.load_sounds(pads.clone());
        let _ = self.tx.send(EngineCmd::SetPads(pads));
    }

    pub fn set_studio(&self, studio: Studio) {
        let _ = self.tx.send(EngineCmd::SetStudio(studio));
    }

    /// Programs hear nothing of this app, while everything in it goes on.
    pub fn silence(&self, on: bool, generation: u64) {
        let _ = self.tx.send(EngineCmd::Silence(on, generation));
    }

    pub fn watch(&self, on: bool) {
        let _ = self.tx.send(EngineCmd::Watch(on));
    }

    fn load_sounds(&self, pads: Pads) {
        let sounds = self.sounds.clone();
        thread::spawn(move || sounds.load(&pads));
    }

    /// What the pads' files hold, by file, and a number that goes up when that changes.
    pub fn pad_sounds(&self) -> (u64, BTreeMap<PathBuf, PadSound>) {
        // The number first: a file read in between is then sent twice instead of never.
        (self.sounds.generation(), self.sounds.about())
    }

    /// How the computer has kept up with the studio sound since the service started.
    pub fn keeping_up(&self) -> KeepingUp {
        self.kept.read()
    }

    pub fn pad_sounds_generation(&self) -> u64 {
        self.sounds.generation()
    }

    pub fn pad_press(&self, id: u8) {
        let _ = self.tx.send(EngineCmd::PadPress(id));
    }

    pub fn pad_release(&self, id: u8) {
        let _ = self.tx.send(EngineCmd::PadRelease(id));
    }

    pub fn pad_preview(&self, id: u8) {
        let _ = self.tx.send(EngineCmd::PadPreview(id));
    }

    pub fn pad_stop(&self, id: u8) {
        let _ = self.tx.send(EngineCmd::PadStop(id));
    }

    pub fn pad_stop_all(&self) {
        let _ = self.tx.send(EngineCmd::PadStopAll);
    }

    pub fn record_start(&self, tracks: Tracks, name: Option<String>) {
        let _ = self.tx.send(EngineCmd::RecordStart { tracks, name });
    }

    pub fn record_stop(&self) {
        let _ = self.tx.send(EngineCmd::RecordStop);
    }

    pub fn record_marker(&self, label: String) {
        let _ = self.tx.send(EngineCmd::RecordMarker(label));
    }

    pub fn record_discard(&self) {
        let _ = self.tx.send(EngineCmd::RecordDiscard);
    }

    pub fn play_recording(&self, path: Option<PathBuf>, span: Option<[f64; 2]>) {
        let request = path.map(Arc::new);
        let _ = self.tx.send(EngineCmd::Audition(request.clone()));
        let Some(request) = request else { return };
        // A long recording takes a while to read, and the audio thread must not wait for it.
        let tx = self.tx.clone();
        thread::spawn(move || {
            let result = match span {
                Some(span) => AuditionPlayer::clip(&request, span),
                None => AuditionPlayer::open(&request),
            }.map_err(|e| format!("{e:#}"));
            let _ = tx.send(EngineCmd::Opened(request, result));
        });
    }

    pub fn stop_playback_in(&self, dir: PathBuf) {
        let _ = self.tx.send(EngineCmd::StopPlaybackIn(dir));
    }

    pub fn seek_recording(&self, seconds: f64) {
        let _ = self.tx.send(EngineCmd::SeekRecording(seconds));
    }

    pub fn play_speed(&self, speed: f64) {
        let _ = self.tx.send(EngineCmd::PlaySpeed(speed));
    }
}

impl Drop for AudioHandle {
    fn drop(&mut self) {
        let _ = self.tx.send(EngineCmd::Shutdown);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Used by the PipeWire process callbacks and by our timer.
type SharedRing = Arc<Mutex<Ring>>;

struct ActiveStream {
    stream: StreamRc,
    _listener: StreamListener<()>,
    ring: SharedRing,
    /// The device it is tied to. It has to be made again when that comes back.
    target: Option<String>,
}

impl ActiveStream {
    /// PipeWire owns queues/converters as well as the ring we use between clocks.
    fn flush(&self, epoch: Epoch) -> bool {
        let Ok(mut ring) = self.ring.try_lock() else { return false };
        ring.begin(epoch);
        drop(ring);
        !matches!(self.stream.state(), StreamState::Paused | StreamState::Streaming)
            || self.stream.flush(false).is_ok()
    }
}

/// A nonblocking server round trip after clearing the queues. Superseding the
/// request or losing the filter invalidates even a reply already on its way.
#[derive(Default)]
struct PrivacyTransition {
    generation: Option<u64>,
    private: bool,
    pending: Option<AsyncSeq>,
    enforced: bool,
}

impl PrivacyTransition {
    fn request(&mut self, private: bool, generation: u64) {
        *self = Self { generation: Some(generation), private, ..Self::default() };
    }

    fn invalidate(&mut self) {
        self.pending = None;
        self.enforced = false;
    }

    fn done(&mut self, seq: AsyncSeq) {
        if self.pending == Some(seq) {
            self.pending = None;
            self.enforced = true;
        }
    }

    /// The close is immediate. During a pending Resume, capture and playback
    /// still see the private epoch, even if the settings already say public.
    fn apply_gate(&self, privacy: &Privacy) -> bool {
        if self.private || self.enforced {
            privacy.set(self.private);
        }
        privacy.current().private()
    }

    fn update(&mut self, available: bool, after_flush: impl FnOnce() -> Option<AsyncSeq>) -> u64 {
        let Some(generation) = self.generation else { return 0 };
        if !available {
            self.invalidate();
        } else if !self.enforced && self.pending.is_none() {
            self.pending = after_flush();
        }
        if self.enforced { generation } else { 0 }
    }
}

struct Device {
    name: String,
    channels: u32,
}

struct GraphState {
    engine: MixEngine,
    inputs: HashMap<Source, ActiveStream>,
    outputs: HashMap<Mix, ActiveStream>,
    /// PipeWire nodes by id.
    nodes: HashMap<u32, Device>,
    active_key: String,
    /// Something needs the mics while the mixer is off.
    mics: Demand,
    /// Something needs the speakers, whether or not the mixer is on.
    speakers: Demand,
    /// What programs that use the mic hear.
    filter: Option<StudioFilter>,
    filter_sound: Arc<Mutex<FilterSound>>,
    privacy: Arc<Privacy>,
    transition: PrivacyTransition,
    kept: Arc<Kept>,
    filter_wanted: Demand,
    introductions: Introductions,
    /// The part of the last study.
    taste_part: Option<Part>,
}

impl GraphState {
    /// Streams are wanted: the mixer's, or the on-demand ones.
    fn active(&self) -> bool {
        self.engine.mixer.enabled || self.mics.open || self.speakers.open || self.engine.chain.watched
    }

    fn wants_input(&self, source: &Source) -> bool {
        let mixer = self.engine.mixer.enabled;
        match source {
            Source::Pads => false,
            Source::Virtual(_) => mixer,
            Source::Mic(_) => mixer || self.mics.open,
            Source::Xdm100 => mixer || self.mics.open || self.engine.chain.watched,
        }
    }

    fn wants_output(&self, mix: Mix) -> bool {
        let mixer = &self.engine.mixer;
        let demanded = mix == Mix::Monitor && self.speakers.open;
        mix != Mix::Recording && (demanded || (mixer.enabled && mixer.output(mix).enabled))
    }

    fn linked(&mut self, id: u32, link: Linked) {
        if let Some(filter) = &mut self.filter {
            if link.to.0 == filter.capture_id() {
                filter.capture_link = Some((id, link.from.0));
            }
            self.introductions.linked(link, Some(filter.source_id()));
        }
    }

    fn silence(&mut self, on: bool, generation: u64) {
        self.transition.request(on, generation);
        self.engine.set_silent(self.transition.apply_gate(&self.privacy));
        if on {
            if self.active() {
                self.engine.prepare_studio();
            }
        } else {
            self.filter.take_if(|f| !self.nodes.values().any(|n| n.name == f.target));
        }
    }

    fn privacy_generation(&mut self, core: &pw::core::CoreRc) -> u64 {
        if self.transition.generation.is_none() {
            return 0;
        }
        let epoch = self.privacy.current().for_state(self.transition.private);
        let available = !epoch.private() || self.filter.as_ref().is_some_and(|filter| {
            filter.connected()
                && self.nodes.get(&filter.source_id()).is_some_and(|node| node.name == STUDIO_NODE)
                && filter.capture_link.is_some_and(|(_, mic)| self.nodes.get(&mic).is_some_and(|n| n.name == filter.target))
        });
        let generation = self.transition.update(available, || {
            let public = self.outputs.iter().filter_map(|(mix, stream)| mix.pipewire_name().map(|_| stream));
            if self.inputs.values().chain(public).all(|stream| stream.flush(epoch))
                && self.filter.as_ref().is_none_or(|filter| filter.flush(epoch))
            {
                core.sync(0).ok()
            } else {
                None
            }
        });
        if self.transition.enforced && !self.transition.private && self.engine.silent {
            self.engine.set_silent(self.transition.apply_gate(&self.privacy));
        }
        generation
    }

    /// Close the streams that were tied to a device that is gone.
    fn device_gone(&mut self, name: &str) {
        let stays = |s: &ActiveStream| s.target.as_deref() != Some(name);
        self.inputs.retain(|_, s| stays(s));
        self.outputs.retain(|_, s| stays(s));
        let lost_target = self.filter.as_ref().is_some_and(|f| f.target == name);
        // During privacy leave the silent source in the graph, ready before
        // WirePlumber reconnects clients to a returning device.
        if lost_target && !self.engine.silent {
            self.filter = None;
        }
        if self.engine.silent && (lost_target || name == STUDIO_NODE) {
            self.transition.invalidate();
        }
    }

    /// A stream is wanted on this device, and there is none yet.
    fn wants_device(&self, name: &str) -> bool {
        if self.filter_wanted.open && name.starts_with(XDM_PREFIX)
            && self.filter.as_ref().is_none_or(|f| !self.nodes.values().any(|n| n.name == f.target))
        {
            return true;
        }
        let mixer = &self.engine.mixer;
        let mic = mixer.channels.iter().any(|c| {
            let wanted = match &c.source {
                Source::Xdm100 => name.starts_with(XDM_PREFIX),
                Source::Mic(node) => node == name,
                _ => false,
            };
            wanted && self.wants_input(&c.source) && !self.inputs.contains_key(&c.source)
        });
        let speakers = Mix::ALL.into_iter().any(|m| {
            let wanted = match &mixer.output(m).device {
                Some(device) => device == name,
                None => m == Mix::Headphones1 && name.starts_with(XDM_HEADPHONES_PREFIX),
            };
            wanted && self.wants_output(m) && self.outputs.get(&m).is_none_or(|s| s.target.as_deref() != Some(name))
        });
        mic || speakers
    }
}

/// Something that opens at once when it is needed, and closes some time after the last need.
#[derive(Default)]
struct Demand {
    open: bool,
    idle_since: Option<Instant>,
}

impl Demand {
    /// True when it has opened or closed.
    fn update(&mut self, busy: bool, hold: Duration, now: Instant) -> bool {
        let was = self.open;
        if busy {
            (self.open, self.idle_since) = (true, None);
        } else if self.open {
            let since = *self.idle_since.get_or_insert(now);
            self.open = now.duration_since(since) < hold;
        }
        self.open != was
    }
}

pub(crate) fn audio_format_pod(channels: u32) -> Vec<u8> {
    let mut info = AudioInfoRaw::new();
    info.set_format(AudioFormat::F32LE);
    info.set_rate(SAMPLE_RATE as u32);
    info.set_channels(channels);
    // Without positions WirePlumber does not fit programs to our channels: a program linked to a mono
    // source then hears it in its left channel only.
    let mut position = [0; pw::spa::param::audio::MAX_CHANNELS];
    match channels {
        1 => position[0] = pw::spa::sys::SPA_AUDIO_CHANNEL_MONO,
        _ => position[..2].copy_from_slice(&[pw::spa::sys::SPA_AUDIO_CHANNEL_FL, pw::spa::sys::SPA_AUDIO_CHANNEL_FR]),
    }
    info.set_position(position);
    let obj = pw::spa::pod::Object {
        type_: pw::spa::utils::SpaTypes::ObjectParamFormat.as_raw(),
        id: pw::spa::param::ParamType::EnumFormat.as_raw(),
        properties: info.into(),
    };
    pw::spa::pod::serialize::PodSerializer::serialize(
        std::io::Cursor::new(Vec::new()),
        &pw::spa::pod::Value::Object(obj),
    )
    .expect("serialize PipeWire audio format pod")
    .0
    .into_inner()
}

/// Only the current chunk is valid. A reused buffer can still hold a previous
/// delivery before its offset, or in an empty/corrupt chunk.
pub(crate) fn capture_bytes(data: &mut pw::spa::buffer::Data) -> &[u8] {
    let chunk = data.chunk();
    if !chunk.flags().is_empty() {
        return &[];
    }
    let (offset, size) = (chunk.offset() as usize, chunk.size() as usize);
    let Some(bytes) = data.data().filter(|b| !b.is_empty()) else { return &[] };
    let start = offset % bytes.len();
    &bytes[start..start + size.min(bytes.len() - start)]
}

/// A mono mic needs a `mono` stream. PipeWire links it to the left side only of a stereo one.
fn spawn_input_stream(
    core: &pw::core::CoreRc,
    name: &str,
    props: pw::properties::PropertiesBox,
    mono: bool,
    privacy: Arc<Privacy>,
) -> Result<ActiveStream> {
    let target = props.get("target.object").map(str::to_owned);
    let ring = SharedRing::default();
    let writer = ring.clone();
    let mut previous = privacy.current();
    ring.lock().unwrap().begin(previous);
    let stream = StreamRc::new(core.clone(), name, props).context("create input stream")?;
    let listener = stream
        .add_local_listener_with_user_data(())
        .state_changed({
            let name = name.to_owned();
            move |_, _, old, new| {
                if matches!(new, pw::stream::StreamState::Error(_)) {
                    eprintln!("pipewire input stream '{name}': {old:?} -> {new:?}");
                }
            }
        })
        .process(move |stream, _| {
            let epoch = privacy.current();
            let mut boundary = None;
            while let Some(mut buf) = stream.dequeue_buffer() {
                let Some(data) = buf.datas_mut().first_mut() else { continue };
                let bytes = capture_bytes(data);
                if bytes.is_empty() || *boundary.get_or_insert_with(|| previous.changed(epoch)) {
                    continue;
                }
                let Ok(mut ring) = writer.try_lock() else { continue };
                if epoch != ring.epoch || epoch != privacy.current() {
                    continue;
                }
                let sample = |b: &[u8]| f32::from_le_bytes(b.try_into().unwrap());
                if mono {
                    ring.push(bytes.as_chunks::<4>().0.iter().map(|b| [sample(b); 2]));
                } else {
                    ring.push(bytes.as_chunks::<8>().0.iter().map(|b| [sample(&b[..4]), sample(&b[4..])]));
                }
            }
        })
        .register()
        .context("register input stream listener")?;

    let pod_bytes = audio_format_pod(if mono { 1 } else { 2 });
    let mut params = [Pod::from_bytes(&pod_bytes).expect("valid pod")];
    stream
        .connect(
            Direction::Input,
            None,
            StreamFlags::AUTOCONNECT | StreamFlags::MAP_BUFFERS | StreamFlags::RT_PROCESS,
            &mut params,
        )
        .context("connect input stream")?;
    Ok(ActiveStream {
        stream,
        _listener: listener,
        ring,
        target,
    })
}

fn spawn_output_stream(
    core: &pw::core::CoreRc,
    name: &str,
    props: pw::properties::PropertiesBox,
    privacy: Option<Arc<Privacy>>,
) -> Result<ActiveStream> {
    let target = props.get("target.object").map(str::to_owned);
    let ring = SharedRing::default();
    let reader = ring.clone();
    let current = move || privacy.as_ref().map_or_else(Epoch::default, |privacy| privacy.current());
    ring.lock().unwrap().begin(current());
    let mut frames = vec![[0.0; 2]; MAX];
    let stream = StreamRc::new(core.clone(), name, props).context("create output stream")?;
    let listener = stream
        .add_local_listener_with_user_data(())
        .state_changed({
            let name = name.to_owned();
            move |_, _, old, new| {
                if matches!(new, pw::stream::StreamState::Error(_)) {
                    eprintln!("pipewire output stream '{name}': {old:?} -> {new:?}");
                }
            }
        })
        .process(move |stream, _| {
            let epoch = current();
            let Some(mut buf) = stream.dequeue_buffer() else {
                return;
            };
            let requested = buf.requested() as usize;
            let datas = buf.datas_mut();
            if datas.is_empty() {
                return;
            }
            let stride = 8usize; // stereo f32
            *datas[0].chunk_mut().size_mut() = 0;
            let mut queue = reader.try_lock().ok();
            if let Some(slice) = datas[0].data() {
                let room = slice.len() / stride;
                let want = if requested == 0 { BLOCK_FRAMES } else { requested }.min(room);
                let samples = &mut slice.as_chunks_mut::<8>().0[..want];
                if let Some(ring) = &mut queue && ring.epoch == epoch && !epoch.private() {
                    for part in samples.chunks_mut(MAX) {
                        let frames = &mut frames[..part.len()];
                        ring.pull(frames);
                        for (to, frame) in part.iter_mut().zip(frames) {
                            to[..4].copy_from_slice(&frame[0].to_le_bytes());
                            to[4..].copy_from_slice(&frame[1].to_le_bytes());
                        }
                    }
                } else {
                    samples.fill([0; 8]);
                }
                if current() != epoch {
                    samples.fill([0; 8]);
                }
                let chunk = datas[0].chunk_mut();
                *chunk.offset_mut() = 0;
                *chunk.stride_mut() = stride as i32;
                *chunk.size_mut() = (want * stride) as u32;
            }
            drop(buf);
        })
        .register()
        .context("register output stream listener")?;

    let pod_bytes = audio_format_pod(2);
    let mut params = [Pod::from_bytes(&pod_bytes).expect("valid pod")];
    stream
        .connect(
            Direction::Output,
            None,
            StreamFlags::AUTOCONNECT | StreamFlags::MAP_BUFFERS | StreamFlags::RT_PROCESS,
            &mut params,
        )
        .context("connect output stream")?;
    Ok(ActiveStream {
        stream,
        _listener: listener,
        ring,
        target,
    })
}

/// The mixer's streams are made again when this changes.
fn topology_key(mixer: &Mixer) -> String {
    if !mixer.enabled {
        return "off".into();
    }
    let chs: Vec<String> = mixer.channels.iter().map(|c| c.source.key()).collect();
    let outs: Vec<String> = Mix::ALL
        .iter()
        .filter_map(|&m| {
            let o = mixer.output(m);
            o.enabled
                .then(|| format!("{m:?}:{}", o.device.as_deref().unwrap_or("default")))
        })
        .collect();
    format!(
        "on|{}|{}|{}",
        mixer.ultra_low_latency,
        chs.join(","),
        outs.join(",")
    )
}

/// Bring the streams in line with what is wanted now. Those that stay are not interrupted.
fn update_streams(core: &pw::core::CoreRc, state: &mut GraphState) {
    if state.active() {
        state.engine.prepare_studio();
    }
    let key = topology_key(&state.engine.mixer);
    let (mut inputs, mut outputs) = (std::mem::take(&mut state.inputs), std::mem::take(&mut state.outputs));
    if key == state.active_key {
        let sources: Vec<&Source> = state.engine.mixer.channels.iter().map(|c| &c.source).collect();
        inputs.retain(|source, _| sources.contains(&source) && state.wants_input(source));
        outputs.retain(|mix, _| state.wants_output(*mix));
        (state.inputs, state.outputs) = (inputs, outputs);
    }
    state.active_key = key;
    fill_streams(core, state);
}

/// Make the streams that are wanted and missing. A mic that is not connected gets its stream when
/// it appears, see `wants_device`.
fn fill_streams(core: &pw::core::CoreRc, state: &mut GraphState) {
    // Never ask another program such as `pw-dump` here. PipeWire makes it wait for this thread,
    // and every program that connects to PipeWire then hangs.
    let named = |prefix: &str| {
        let device = state.nodes.values().find(|n| n.name.starts_with(prefix))?;
        Some((device.name.clone(), device.channels))
    };
    let xdm_in = named(XDM_PREFIX);
    let xdm_hp = named(XDM_HEADPHONES_PREFIX);
    let latency = if state.engine.mixer.ultra_low_latency {
        "128/48000"
    } else {
        "256/48000"
    };

    if xdm_in.is_some() {
        state.filter.take_if(|f| !state.nodes.values().any(|n| n.name == f.target));
    }
    if !state.filter_wanted.open {
        state.filter = None;
    } else if state.filter.is_none()
        && let Some((target, _)) = &xdm_in
    {
        match StudioFilter::open(core, target, state.filter_sound.clone(), state.kept.clone(), state.privacy.clone()) {
            Ok(filter) => {
                state.filter = Some(filter);
                if state.transition.pending.is_some() {
                    state.transition.invalidate();
                }
            }
            Err(e) => eprintln!("failed to start studio sound: {e:#}"),
        }
    }

    // 1. Input streams: Virtual sinks (Audio/Sink) + Hardware mic captures
    for ch in &state.engine.mixer.channels {
        if state.inputs.contains_key(&ch.source) || !state.wants_input(&ch.source) {
            continue;
        }
        match &ch.source {
            Source::Pads => {}
            Source::Virtual(v) => {
                let props = properties! {
                    "media.type" => "Audio",
                    "media.class" => "Audio/Sink",
                    "node.name" => v.pipewire_name(),
                    "node.description" => v.pipewire_description(),
                    "application.name" => "XDM-100",
                    "audio.position" => "FL,FR",
                    "node.latency" => latency,
                    "node.virtual" => "true",
                };
                match spawn_input_stream(core, v.pipewire_description(), props, false, state.privacy.clone()) {
                    Ok(s) => {
                        state.inputs.insert(ch.source.clone(), s);
                    }
                    Err(e) => eprintln!("failed to create virtual sink {}: {e:#}", v.pipewire_name()),
                }
            }
            Source::Xdm100 => {
                if let Some((target, channels)) = &xdm_in {
                    let mono = *channels == 1;
                    let props = properties! {
                        "media.type" => "Audio",
                        "media.category" => "Capture",
                        "media.role" => "Production",
                        "node.name" => "unify_capture_xdm100",
                        "node.description" => "XDM-100 Input",
                        "application.name" => "XDM-100",
                        "audio.position" => if mono { "MONO" } else { "FL,FR" },
                        "target.object" => target.as_str(),
                        "node.link-group" => LINK_GROUP,
                        "node.dont-reconnect" => "true",
                        "node.dont-move" => "true",
                        "node.latency" => latency,
                    };
                    match spawn_input_stream(core, "XDM-100 Input", props, mono, state.privacy.clone()) {
                        Ok(s) => {
                        state.inputs.insert(Source::Xdm100, s);
                    }
                        Err(e) => eprintln!("failed to create XDM-100 capture stream ({target}): {e:#}"),
                    }
                }
            }
            Source::Mic(node) => {
                let Some(device) = state.nodes.values().find(|n| n.name == *node) else {
                    continue;
                };
                let mono = device.channels == 1;
                let name = format!("unify_capture_{}", ch.source.key());
                let props = properties! {
                    "media.type" => "Audio",
                    "media.category" => "Capture",
                    "media.role" => "Production",
                    "node.name" => name.as_str(),
                    "node.description" => ch.label().as_str(),
                    "application.name" => "XDM-100",
                    "audio.position" => if mono { "MONO" } else { "FL,FR" },
                    "target.object" => node.as_str(),
                    "node.link-group" => LINK_GROUP,
                    "node.dont-reconnect" => "true",
                    "node.dont-move" => "true",
                    "node.latency" => latency,
                };
                match spawn_input_stream(core, &name, props, mono, state.privacy.clone()) {
                    Ok(s) => {
                        state.inputs.insert(ch.source.clone(), s);
                    }
                    Err(e) => eprintln!("failed to create mic capture stream ({node}): {e:#}"),
                }
            }
        }
    }

    // 2. Output streams: Virtual capture sources (Stream, Chat) + Playback mixes (Monitor, Headphones 1..4)
    for mix in Mix::ALL {
        let out_cfg = state.engine.mixer.output(mix);
        if state.outputs.contains_key(&mix) || !state.wants_output(mix) {
            continue;
        }
        if let (Some(pw_name), Some(pw_desc)) = (mix.pipewire_name(), mix.pipewire_description()) {
            let props = properties! {
                "media.type" => "Audio",
                "media.class" => "Audio/Source",
                "node.name" => pw_name,
                "node.description" => pw_desc,
                "application.name" => "XDM-100",
                "audio.position" => "FL,FR",
                "node.latency" => latency,
                "node.virtual" => "true",
            };
            if let Ok(s) = spawn_output_stream(core, pw_desc, props, Some(state.privacy.clone())) {
                state.outputs.insert(mix, s);
            }
        } else if mix.is_output() {
            let target = out_cfg.device.clone().or_else(|| {
                if mix == Mix::Headphones1 {
                    xdm_hp.as_ref().map(|(name, _)| name.clone())
                } else {
                    None
                }
            });
            let pw_name = format!("unify_out_{mix:?}").to_lowercase();
            let desc = format!("XDM-100 {}", mix.label());
            let mut props = properties! {
                "media.type" => "Audio",
                "media.category" => "Playback",
                "media.role" => "Production",
                "node.name" => pw_name.as_str(),
                "node.description" => desc.as_str(),
                "application.name" => "XDM-100",
                "node.link-group" => LINK_GROUP,
                "node.latency" => latency,
            };
            if let Some(ref dev) = target {
                props.insert("target.object", dev.as_str());
                props.insert("node.dont-reconnect", "true");
            }
            if let Ok(s) = spawn_output_stream(core, &desc, props, None) {
                state.outputs.insert(mix, s);
            }
        }
    }
}

fn device_found(core: &pw::core::CoreRc, state: &mut GraphState, id: u32, device: Device) {
    let wanted = state.wants_device(&device.name);
    // The first headphones mix may be on the default device while the XDM-100 is away.
    if wanted && device.name.starts_with(XDM_HEADPHONES_PREFIX) {
        state.outputs.remove(&Mix::Headphones1);
    }
    state.nodes.insert(id, device);
    if wanted {
        fill_streams(core, state);
    }
}

fn run_pipewire_loop(
    rx: channel::Receiver<EngineCmd>,
    snapshot: Arc<Mutex<AudioSnapshot>>,
    initial: Startup,
    sounds: Sounds,
    kept: Arc<Kept>,
) -> Result<()> {
    pw::init();
    let mainloop = pw::main_loop::MainLoopRc::new(None).context("create PipeWire MainLoop")?;
    let context =
        pw::context::ContextRc::new(&mainloop, None).context("create PipeWire Context")?;
    let core = context.connect_rc(None).context("connect to PipeWire daemon")?;

    let Startup { mixer, pads, studio, private_generation } = initial;
    let mut engine = MixEngine::new(mixer.complete());
    engine.pads = PadEngine::with_sounds(sounds);
    engine.pads.set_pads(pads);
    engine.studio = studio;
    let state = Rc::new(RefCell::new(GraphState {
        engine,
        inputs: HashMap::new(),
        outputs: HashMap::new(),
        nodes: HashMap::new(),
        active_key: String::new(),
        mics: Demand::default(),
        speakers: Demand::default(),
        filter: None,
        filter_sound: Arc::default(),
        privacy: Arc::default(),
        transition: PrivacyTransition::default(),
        kept,
        filter_wanted: Demand::default(),
        introductions: Introductions::default(),
        taste_part: None,
    }));

    if let Some(generation) = private_generation {
        state.borrow_mut().silence(true, generation);
    }
    // Follow devices that are unplugged and plugged in again.
    let registry = core.get_registry_rc().context("follow PipeWire devices")?;
    let bound = Rc::new(RefCell::new(HashMap::new()));
    let _registry_listener = registry
        .add_listener_local()
        .global({
            let state = state.clone();
            let core = core.clone();
            let bound = bound.clone();
            let registry = registry.downgrade();
            move |global| {
                let prop = |key| global.props.and_then(|p| p.get(key));
                if global.type_ == pw::types::ObjectType::Port {
                    if prop("port.direction") == Some("out")
                        && let Some(node) = prop("node.id").and_then(|n| n.parse().ok())
                    {
                        let mut st = state.borrow_mut();
                        if st.nodes.get(&node).is_some_and(|d| d.name == INTRO_NODE) {
                            st.introductions.output(node, global.id);
                        }
                    }
                    return;
                }
                if global.type_ == pw::types::ObjectType::Link {
                    let end = |node, port| Some((prop(node)?.parse().ok()?, prop(port)?.parse().ok()?));
                    if let Some(from) = end("link.output.node", "link.output.port")
                        && let Some(to) = end("link.input.node", "link.input.port")
                    {
                        state.borrow_mut().linked(global.id, Linked { from, to });
                    }
                    return;
                }
                let bind = || registry.upgrade()?.bind::<pw::node::Node, _>(global).ok();
                if prop("client.api") == Some("pipewire-pulse") && prop("media.class") == Some("Stream/Input/Audio") {
                    let (id, Some(node)) = (global.id, bind()) else { return };
                    state.borrow_mut().introductions.pulse_node(id);
                    let listener = node
                        .add_listener_local()
                        .info({
                            let state = state.clone();
                            move |info| {
                                if info.props().is_some_and(|p| p.get(PULSE_STARTED).is_some()) {
                                    state.borrow_mut().introductions.started(id);
                                }
                            }
                        })
                        .register();
                    bound.borrow_mut().insert(id, (listener, node));
                    return;
                }
                let (pw::types::ObjectType::Node, Some(name)) = (&global.type_, prop("node.name")) else {
                    return;
                };
                let (id, name) = (global.id, name.to_owned());
                if prop("media.class") != Some("Audio/Source") || name.starts_with("unify_") {
                    return device_found(&core, &mut state.borrow_mut(), id, Device { name, channels: 2 });
                }
                // The channel count of a mic comes with its details.
                let Some(node) = bind() else { return };
                let listener = node
                    .add_listener_local()
                    .info({
                        let state = state.clone();
                        let core = core.clone();
                        move |info| {
                            let mut st = state.borrow_mut();
                            let channels = info.props().and_then(|p| p.get("audio.channels"));
                            if let Some(channels) = channels.and_then(|c| c.parse().ok())
                                && !st.nodes.contains_key(&id)
                            {
                                device_found(&core, &mut st, id, Device { name: name.clone(), channels });
                            }
                        }
                    })
                    .register();
                bound.borrow_mut().insert(id, (listener, node));
            }
        })
        .global_remove({
            let state = state.clone();
            let core = core.clone();
            let snapshot = snapshot.clone();
            move |id| {
                bound.borrow_mut().remove(&id);
                let mut st = state.borrow_mut();
                st.introductions.gone(id);
                if let Some(filter) = &mut st.filter
                    && filter.capture_link.take_if(|(link, _)| *link == id).is_some()
                    && st.engine.silent
                {
                    st.transition.invalidate();
                    snapshot.lock().unwrap().privacy_generation = 0;
                }
                let Some(device) = st.nodes.remove(&id) else { return };
                let count = st.outputs.len();
                st.device_gone(&device.name);
                if st.engine.silent && !st.transition.enforced {
                    snapshot.lock().unwrap().privacy_generation = 0;
                }
                if st.outputs.len() < count {
                    fill_streams(&core, &mut st);
                }
            }
        })
        .register();

    // Open the streams once PipeWire has named every device there is.
    let listed = core.sync(0).context("list PipeWire devices")?;
    let gone = Rc::new(RefCell::new(None));
    let _core_listener = core
        .add_listener_local()
        .error({
            let (gone, mainloop) = (gone.clone(), mainloop.downgrade());
            move |id, _, result, why| {
                // The core tells of other errors too, and those leave the engine running.
                if id == pw::core::PW_ID_CORE
                    && result == -libc::EPIPE
                    && let Some(mainloop) = mainloop.upgrade()
                {
                    gone.borrow_mut().get_or_insert_with(|| why.to_owned());
                    mainloop.quit();
                }
            }
        })
        .done({
            let state = state.clone();
            let core = core.clone();
            move |_, seq| {
                if seq == listed {
                    update_streams(&core, &mut state.borrow_mut());
                } else {
                    state.borrow_mut().transition.done(seq);
                }
            }
        })
        .register();

    // Command receiver attached to the PipeWire MainLoop
    let _rx_attached = rx.attach(mainloop.loop_(), {
        let state = state.clone();
        let core = core.clone();
        let snapshot = snapshot.clone();
        let ml = mainloop.downgrade();
        move |cmd| {
            let mut st = state.borrow_mut();
            let mut err: Option<String> = None;
            match cmd {
                EngineCmd::SetMixer(m) => {
                    st.engine.set_mixer(m);
                    update_streams(&core, &mut st);
                }
                EngineCmd::SetHardware { firmware, sound } => {
                    st.engine.set_xdm_hardware(firmware, sound)
                }
                EngineCmd::SetPads(pads) => st.engine.pads.set_pads(pads),
                EngineCmd::SetStudio(studio) => {
                    st.engine.studio = studio;
                    if st.active() {
                        st.engine.prepare_studio();
                    }
                }
                EngineCmd::Silence(on, generation) => {
                    st.silence(on, generation);
                    snapshot.lock().unwrap().privacy_generation = 0;
                }
                EngineCmd::Watch(on) => {
                    st.engine.chain.watched = on;
                    update_streams(&core, &mut st);
                }
                EngineCmd::PadPress(id) => st.engine.pads.press(id),
                EngineCmd::PadRelease(id) => st.engine.pads.release(id),
                EngineCmd::PadStop(id) => st.engine.pads.stop(id),
                EngineCmd::PadStopAll => st.engine.pads.stop_all(),
                EngineCmd::PadPreview(id) => st.engine.pads.preview(id),
                EngineCmd::RecordStart { tracks, name } => {
                    let keys: Vec<String> = st
                        .engine
                        .mixer
                        .channels
                        .iter()
                        .map(|c| c.source.key())
                        .collect();
                    if let Err(e) = st.engine.recorder.start(tracks, name, &keys) {
                        err = Some(format!("{e:#}"));
                    }
                }
                EngineCmd::RecordStop => {
                    let auto_level = st.engine.mixer.auto_level;
                    if let Err(e) = st.engine.recorder.stop(auto_level) {
                        err = Some(format!("{e:#}"));
                    }
                }
                EngineCmd::RecordMarker(label) => st.engine.recorder.add_marker(label),
                EngineCmd::RecordDiscard => {
                    if let Err(e) = st.engine.recorder.discard() {
                        err = Some(format!("{e:#}"));
                    }
                    crate::recorder::recordings_changed();
                }
                EngineCmd::SeekRecording(seconds) => st.engine.recorder.seek(seconds),
                EngineCmd::PlaySpeed(speed) => st.engine.recorder.play_at(speed),
                EngineCmd::MicCheck(on) => {
                    if on != st.engine.check.is_some() {
                        st.engine.check = on.then(MicCheck::default);
                    }
                }
                EngineCmd::Tune(on) => st.engine.tune = on.then(Listener::default),
                EngineCmd::Take(true) => {
                    snapshot.lock().unwrap().taken = None;
                    st.engine.take = Some(TakeRecorder::default());
                }
                EngineCmd::Take(false) => {
                    if let Some(take) = &mut st.engine.take {
                        take.end();
                    }
                }
                EngineCmd::Compare(None) => st.engine.player = None,
                EngineCmd::Compare(Some(playing)) => match &mut st.engine.player {
                    Some(player) => player.set(playing),
                    none => *none = Some(Player::new(playing)),
                },
                EngineCmd::SeekCompare(seconds) => {
                    if let Some(player) = &mut st.engine.player {
                        player.seek(seconds);
                    }
                }
                EngineCmd::Taste(None) => st.engine.taste = None,
                EngineCmd::Taste(Some(taste)) => {
                    let part = st.taste_part.clone();
                    match (&mut st.engine.taste, part) {
                        (Some(taster), _) => taster.set(taste),
                        (none, Some(part)) => *none = Some(Taster::new(part, taste)),
                        _ => {}
                    }
                }
                EngineCmd::TastePart(part) => {
                    match (&mut st.engine.taste, &part) {
                        (Some(taster), Some(part)) => taster.set_part(part.clone()),
                        (playing, _) => *playing = None,
                    }
                    st.taste_part = part;
                }
                EngineCmd::SeekTaste(seconds) => {
                    if let Some(taster) = &mut st.engine.taste {
                        taster.seek(seconds);
                    }
                }
                EngineCmd::MicCheckReplay => {
                    if let Some(check) = &mut st.engine.check {
                        check.replay();
                    }
                }
                EngineCmd::MicCheckAsCall(on) => {
                    if let Some(check) = &mut st.engine.check
                        && let Err(e) = check.as_call(on)
                    {
                        err = Some(e);
                    }
                }
                EngineCmd::Solo(part) => {
                    if let Some(check) = &mut st.engine.check {
                        check.solo(part);
                    }
                }
                EngineCmd::Audition(None) => st.engine.recorder.play(None),
                EngineCmd::Audition(Some(request)) => st.engine.recorder.opening(request),
                EngineCmd::Opened(request, result) => err = st.engine.recorder.opened(&request, result),
                EngineCmd::StopPlaybackIn(dir) => st.engine.recorder.stop_playback_in(&dir),
                EngineCmd::Shutdown => {
                    let auto_level = st.engine.mixer.auto_level;
                    let _ = st.engine.recorder.stop(auto_level);
                    st.inputs.clear();
                    st.outputs.clear();
                    st.filter = None;
                    if let Some(loop_ref) = ml.upgrade() {
                        loop_ref.quit();
                    }
                    return;
                }
            }
            let mut snap = snapshot.lock().unwrap();
            snap.running = st.engine.mixer.enabled;
            snap.analysis_generation = crate::recorder::analysis_generation();
            snap.pad_status = st.engine.pad_status();
            snap.actions = st.engine.active_actions();
            snap.recorder = st.engine.recorder.state();
            snap.check = st.engine.check.as_ref().map(MicCheck::state);
            snap.tasting = st.engine.taste.is_some();
            snap.comparing = st.engine.player.is_some();
            snap.take = st.engine.take.as_ref().map(TakeRecorder::seconds);
            snap.tune = st.engine.tune.as_ref().map(Listener::state);
            if err.is_some() {
                snap.error = err;
            }
        }
    });

    // Steady 48 kHz / 256-frame (~5.333 ms) mixing pump timer on the PipeWire loop
    let tick = Duration::from_nanos(5_333_333);
    let timer = mainloop.loop_().add_timer({
        let state = state.clone();
        let core = core.clone();
        let snapshot = snapshot.clone();
        let tick_count = std::cell::Cell::new(0u32);
        move |_| {
            let mut st = state.borrow_mut();
            let now = Instant::now();
            let sound = FilterSound { studio: st.engine.studio.clone(), voice: st.engine.voice(), silent: st.engine.silent };
            let engine = &st.engine;
            let checks = engine.check.is_some() || engine.tune.is_some() || engine.take.is_some();
            let pads = !engine.mixer.enabled && engine.pads.is_busy();
            let records = !engine.mixer.enabled && engine.recorder.is_recording();
            let plays = engine.recorder.is_auditioning() || engine.taste.is_some() || engine.player.is_some() || engine.pads.is_previewing();
            let mut changed = st.mics.update(checks || pads || records, DEMAND_HOLD, now);
            changed |= st.speakers.update(checks || pads || plays, DEMAND_HOLD, now);
            changed |= st.filter_wanted.update(sound.is_active(), FILTER_HOLD, now);
            {
                let mut shared = st.filter_sound.lock().unwrap();
                if *shared != sound {
                    *shared = sound;
                }
            }
            if changed {
                update_streams(&core, &mut st);
            }
            st.introductions.tick(&core, now);
            // Also cover the idle mixer. A smart filter with no clients has no
            // process callbacks, but still has to protect the first future client.
            let generation = st.privacy_generation(&core);
            if st.transition.generation.is_some() && let Ok(mut snap) = snapshot.try_lock() {
                snap.privacy_generation = generation;
            }
            if !st.active() {
                let mut snap = snapshot.lock().unwrap();
                snap.running = false;
                return;
            }
            let epoch = st.privacy.current();
            let mut inputs: HashMap<Source, Vec<[f32; 2]>> = HashMap::new();
            for (src, stream) in &st.inputs {
                let mut buf = vec![[0.0f32; 2]; BLOCK_FRAMES];
                if let Ok(mut ring) = stream.ring.try_lock() {
                    ring.begin(epoch);
                    ring.pull_block(&mut buf);
                }
                inputs.insert(src.clone(), buf);
            }

            let out = st.engine.process(BLOCK_FRAMES, &inputs);
            if st.engine.recorder.is_full() {
                let auto_level = st.engine.mixer.auto_level;
                if let Err(e) = st.engine.recorder.next_part(auto_level, false) {
                    snapshot.lock().unwrap().error = Some(format!("The recording stopped, because its file is full: {e:#}"));
                }
            }
            for (mix, stream) in &st.outputs {
                if let Some(bus) = out.mixes.get(mix)
                    && let Ok(mut ring) = stream.ring.try_lock()
                {
                    if mix.pipewire_name().is_some() {
                        ring.begin(epoch);
                    }
                    ring.push_block(bus);
                }
            }

            let next = tick_count.get().wrapping_add(1);
            tick_count.set(next);
            // Update shared UI snapshot at ~30 Hz (every 6 blocks)
            if next.is_multiple_of(6)
                && let Ok(mut snap) = snapshot.try_lock()
            {
                snap.running = st.engine.mixer.enabled;
                snap.meters = out.meters;
                snap.analysis_generation = crate::recorder::analysis_generation();
                snap.pad_status = st.engine.pad_status();
                snap.actions = st.engine.active_actions();
                snap.recorder = st.engine.recorder.state();
                snap.check = st.engine.check.as_ref().map(MicCheck::state);
                snap.tune = st.engine.tune.as_ref().map(Listener::state);
                snap.take = st.engine.take.as_ref().map(TakeRecorder::seconds);
                if let Some(sound) = st.engine.take.as_mut().and_then(TakeRecorder::finished) {
                    snap.taken = Some(sound.into());
                    snap.take = None;
                    st.engine.take = None;
                }
                if let Some(heard) = st.engine.tune.as_mut().and_then(Listener::finished) {
                    snap.heard = Some(Arc::new(heard));
                    st.engine.tune = None;
                }
            }
        }
    });
    timer.update_timer(Some(tick), Some(tick));

    mainloop.run();
    let Some(why) = gone.borrow_mut().take() else { return Ok(()) };
    let mut st = state.borrow_mut();
    let auto_level = st.engine.mixer.auto_level;
    // What was recorded until now stays, with its length.
    if let Err(e) = st.engine.recorder.stop(auto_level) {
        eprintln!("finish the recording: {e:#}");
    }
    bail!("PipeWire has gone: {why}")
}

/// Enumerate real PipeWire audio input sources and output sinks (excluding UNIFY's own virtual nodes).
pub fn list_audio_devices() -> Result<AudioDevices> {
    let mut result = AudioDevices::default();
    let out = xdm100_core::apps::pipewire_command("pw-dump").arg("Node").output().context("run pw-dump")?;
    if !out.status.success() {
        bail!("pw-dump exited with {}", out.status);
    }
    let dump: Vec<Value> = serde_json::from_slice(&out.stdout).context("read pw-dump device list")?;
    for node in dump {
        let props = &node["info"]["props"];
        let Some(name) = props["node.name"].as_str() else {
            continue;
        };
        if name.starts_with("unify_") {
            continue;
        }
        let class = props["media.class"].as_str().unwrap_or("");
        let desc = props["node.description"]
            .as_str()
            .or_else(|| props["node.nick"].as_str())
            .unwrap_or(name)
            .to_owned();
        if class == "Audio/Source" {
            result.inputs.push(AudioDevice {
                name: name.to_owned(),
                description: desc,
            });
        } else if class == "Audio/Sink" {
            result.outputs.push(AudioDevice {
                name: name.to_owned(),
                description: desc,
            });
        }
    }
    result.inputs.sort_by(|a, b| a.description.cmp(&b.description));
    result.outputs.sort_by(|a, b| a.description.cmp(&b.description));
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn privacy_resume_waits_for_a_flush_even_when_an_earlier_reply_arrives() {
        let mut transition = PrivacyTransition::default();
        let privacy = Privacy::default();
        let (close, resume) = (AsyncSeq::from_seq(15), AsyncSeq::from_seq(16));
        transition.request(true, 1);
        assert!(transition.apply_gate(&privacy));
        assert_eq!(transition.update(true, || Some(close)), 0);
        let private = privacy.current();
        let expected = private.for_state(false);
        transition.request(false, 2);
        assert!(transition.apply_gate(&privacy));
        assert_eq!(transition.update(true, || None), 0);
        assert_eq!(transition.update(true, || Some(resume)), 0);
        transition.done(close);
        assert!(transition.apply_gate(&privacy));
        assert_eq!(privacy.current(), private);
        transition.done(resume);
        assert_eq!(transition.update(true, || panic!("already flushed")), 2);
        assert!(!transition.apply_gate(&privacy));
        assert_eq!(privacy.current(), expected);
    }

    #[test]
    fn privacy_requires_a_connected_filter_flushed_queues_and_the_current_server_reply() {
        let mut transition = PrivacyTransition::default();
        assert_eq!(AudioSnapshot::default().privacy_generation, 0);
        let (first, second, reconnect) = (AsyncSeq::from_seq(4), AsyncSeq::from_seq(5), AsyncSeq::from_seq(6));
        transition.request(true, 90);
        assert_eq!(transition.update(false, || panic!("no filter")), 0);
        assert_eq!(transition.update(true, || None), 0, "a queue was still busy");
        assert_eq!(transition.update(true, || Some(first)), 0);
        assert_eq!(transition.update(true, || panic!("already waiting")), 0);
        transition.request(true, 91);
        assert_eq!(transition.update(true, || Some(second)), 0);
        transition.done(first);
        assert_eq!(transition.update(true, || panic!("waiting for second")), 0);
        transition.done(second);
        assert_eq!(transition.update(true, || panic!("already enforced")), 91);
        assert_eq!(transition.update(false, || panic!("disconnected")), 0);
        transition.done(second);
        assert_eq!(transition.update(true, || Some(reconnect)), 0);
        transition.done(reconnect);
        assert_eq!(transition.update(true, || panic!("already enforced")), 91);
    }

    #[test]
    fn a_demand_opens_at_once_and_closes_after_the_hold() {
        let start = Instant::now();
        let after = |millis| start + Duration::from_millis(millis);
        let mut demand = Demand::default();
        assert!(!demand.update(false, DEMAND_HOLD, start));
        assert!(demand.update(true, DEMAND_HOLD, start) && demand.open);
        assert!(!demand.update(false, DEMAND_HOLD, start));
        assert!(!demand.update(false, DEMAND_HOLD, after(1999)));
        // A new need starts the time again.
        assert!(!demand.update(true, DEMAND_HOLD, after(1999)));
        assert!(!demand.update(false, DEMAND_HOLD, after(3000)));
        assert!(!demand.update(false, DEMAND_HOLD, after(4999)) && demand.open);
        assert!(demand.update(false, DEMAND_HOLD, after(5000)) && !demand.open);
    }
}
