//! Native Rust PipeWire backend (`libpipewire-0.3`): dynamically creates virtual UNIFY
//! sinks and sources ONLY while the mixer is enabled, leaving the raw XDM-100 untouched.
//! With the mixer off, the mic captures and the Monitor playback stream open only while a
//! recording, an audition or a pad needs them, and close after `DEMAND_HOLD` of quiet.
use crate::{check::MicCheck, dsp::SAMPLE_RATE, engine::MixEngine, pads::{PadEngine, Sounds}, recorder::AuditionPlayer, ring::Ring};
use anyhow::{Context, Result};
use pipewire::{
    self as pw,
    channel::{self, Sender as PwSender},
    properties::properties,
    spa::{
        param::audio::{AudioFormat, AudioInfoRaw},
        pod::Pod,
        utils::Direction,
    },
    stream::{StreamFlags, StreamListener, StreamRc},
};
use serde_json::Value;
use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap},
    path::PathBuf,
    process::Command,
    rc::Rc,
    sync::{Arc, Mutex},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use xdm100_core::{
    ipc::{AudioDevice, AudioDevices, CheckState, Meters},
    mixer::{ActiveActions, Mix, Mixer, PadStatus, Pads, Source, Tracks},
    protocol::Firmware,
    recording::RecorderState,
    settings::Sound,
    studio::Studio,
};

const BLOCK_FRAMES: usize = 256;
const XDM_PREFIX: &str = "alsa_input.usb-R__DE_R__DE_XDM-100_";
const XDM_HEADPHONES_PREFIX: &str = "alsa_output.usb-R__DE_R__DE_XDM-100_";
/// How long the on-demand streams stay open after nothing needs them.
const DEMAND_HOLD: Duration = Duration::from_secs(2);

#[derive(Clone, Debug, Default)]
pub struct AudioSnapshot {
    pub running: bool,
    pub meters: Meters,
    pub pad_status: BTreeMap<u8, PadStatus>,
    pub actions: ActiveActions,
    pub recorder: RecorderState,
    pub check: Option<CheckState>,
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
    PadPress(u8),
    PadRelease(u8),
    PadStopAll,
    RecordStart {
        tracks: Tracks,
        name: Option<String>,
    },
    RecordStop,
    RecordMarker(String),
    Audition(Option<AuditionPlayer>),
    SeekRecording(f64),
    MicCheck(bool),
    MicCheckReplay,
    Shutdown,
}

pub struct AudioHandle {
    tx: PwSender<EngineCmd>,
    snapshot: Arc<Mutex<AudioSnapshot>>,
    sounds: Sounds,
    thread: Option<JoinHandle<()>>,
}

impl AudioHandle {
    pub fn start(mixer: Mixer, pads: Pads, studio: Studio) -> Result<Self> {
        let (tx, rx) = channel::channel::<EngineCmd>();
        let snapshot = Arc::new(Mutex::new(AudioSnapshot::default()));
        let snap_bg = snapshot.clone();
        let sounds = Sounds::default();
        let (loading, for_engine) = (pads.clone(), sounds.clone());

        let thread = thread::Builder::new()
            .name("xdm100-pipewire".into())
            .spawn(move || {
                if let Err(e) = run_pipewire_loop(rx, snap_bg.clone(), mixer, pads, studio, for_engine) {
                    let mut s = snap_bg.lock().unwrap();
                    s.running = false;
                    s.failed = Some(format!("audio engine: {e:#}"));
                }
            })
            .context("spawn PipeWire audio thread")?;

        let handle = Self {
            tx,
            snapshot,
            sounds,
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

    pub fn mic_check(&self, on: bool) {
        let _ = self.tx.send(EngineCmd::MicCheck(on));
    }

    pub fn mic_check_replay(&self) {
        let _ = self.tx.send(EngineCmd::MicCheckReplay);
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

    fn load_sounds(&self, pads: Pads) {
        let sounds = self.sounds.clone();
        thread::spawn(move || sounds.load(&pads));
    }

    pub fn pad_press(&self, id: u8) {
        let _ = self.tx.send(EngineCmd::PadPress(id));
    }

    pub fn pad_release(&self, id: u8) {
        let _ = self.tx.send(EngineCmd::PadRelease(id));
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

    pub fn play_recording(&self, path: Option<PathBuf>) {
        let Some(path) = path else {
            let _ = self.tx.send(EngineCmd::Audition(None));
            return;
        };
        // A long recording takes a while to read, and the audio thread must not wait for it.
        let (tx, snapshot) = (self.tx.clone(), self.snapshot.clone());
        thread::spawn(move || match AuditionPlayer::open(&path) {
            Ok(player) => drop(tx.send(EngineCmd::Audition(Some(player)))),
            Err(e) => snapshot.lock().unwrap().error = Some(format!("{e:#}")),
        });
    }

    pub fn seek_recording(&self, seconds: f64) {
        let _ = self.tx.send(EngineCmd::SeekRecording(seconds));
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
    _stream: StreamRc,
    _listener: StreamListener<()>,
    ring: SharedRing,
    /// The device it is tied to. It has to be made again when that comes back.
    target: Option<String>,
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
    /// Streams are open: the mixer's streams, or the on-demand streams while the mixer is off.
    active: bool,
    /// Something needs the mics or the speakers, whether or not the mixer is on.
    demand_open: bool,
}

impl GraphState {
    /// Virtual devices exist. The on-demand streams do not count.
    fn mixer_running(&self) -> bool {
        self.active && self.engine.mixer.enabled
    }

    /// Close the streams that were tied to a device that is gone.
    fn device_gone(&mut self, name: &str) {
        let stays = |s: &ActiveStream| s.target.as_deref() != Some(name);
        self.inputs.retain(|_, s| stays(s));
        self.outputs.retain(|_, s| stays(s));
    }

    /// A stream is wanted on this device, and there is none yet.
    fn wants_device(&self, name: &str) -> bool {
        if !self.active {
            return false;
        }
        let mixer = &self.engine.mixer;
        let mic = mixer.channels.iter().any(|c| {
            let wanted = match &c.source {
                Source::Xdm100 => name.starts_with(XDM_PREFIX),
                Source::Mic(node) => node == name,
                _ => false,
            };
            wanted && !self.inputs.contains_key(&c.source)
        });
        let speakers = Mix::ALL.into_iter().any(|m| {
            let wanted = match &mixer.output(m).device {
                Some(device) => device == name,
                None => m == Mix::Headphones1 && name.starts_with(XDM_HEADPHONES_PREFIX),
            };
            wanted && self.outputs.get(&m).is_none_or(|s| s.target.as_deref() != Some(name))
        });
        mic || speakers
    }
}

/// Decides whether the on-demand streams stay open. They open while something is busy, stay
/// open until `DEMAND_HOLD` after the last busy tick, and stay closed otherwise.
fn demand_stays_open(busy: bool, open: bool, idle_since: Option<Instant>, now: Instant) -> (bool, Option<Instant>) {
    if busy {
        return (true, None);
    }
    if !open {
        return (false, None);
    }
    let since = idle_since.unwrap_or(now);
    (now.duration_since(since) < DEMAND_HOLD, Some(since))
}

pub(crate) fn audio_format_pod(channels: u32) -> Vec<u8> {
    let mut info = AudioInfoRaw::new();
    info.set_format(AudioFormat::F32LE);
    info.set_rate(SAMPLE_RATE as u32);
    info.set_channels(channels);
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

/// A mono mic needs a `mono` stream. PipeWire links it to the left side only of a stereo one.
fn spawn_input_stream(
    core: &pw::core::CoreRc,
    name: &str,
    props: pw::properties::PropertiesBox,
    mono: bool,
) -> Result<ActiveStream> {
    let target = props.get("target.object").map(str::to_owned);
    let ring = SharedRing::default();
    let writer = ring.clone();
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
            let Some(mut buf) = stream.dequeue_buffer() else {
                return;
            };
            let datas = buf.datas_mut();
            if datas.is_empty() {
                return;
            }
            let size = datas[0].chunk().size() as usize;
            if let Some(slice) = datas[0].data() {
                let bytes = &slice[..size.min(slice.len())];
                let sample = |b: &[u8]| f32::from_le_bytes(b.try_into().unwrap());
                let mut ring = writer.lock().unwrap();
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
        _stream: stream,
        _listener: listener,
        ring,
        target,
    })
}

fn spawn_output_stream(
    core: &pw::core::CoreRc,
    name: &str,
    props: pw::properties::PropertiesBox,
) -> Result<ActiveStream> {
    let target = props.get("target.object").map(str::to_owned);
    let ring = SharedRing::default();
    let reader = ring.clone();
    let mut frames = Vec::new();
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
            let Some(mut buf) = stream.dequeue_buffer() else {
                return;
            };
            let requested = buf.requested() as usize;
            let datas = buf.datas_mut();
            if datas.is_empty() {
                return;
            }
            let stride = 8usize; // stereo f32
            if let Some(slice) = datas[0].data() {
                let room = slice.len() / stride;
                let want = if requested == 0 { BLOCK_FRAMES } else { requested }.min(room);
                frames.resize(want, [0.0f32; 2]);
                reader.lock().unwrap().pull(&mut frames);
                for (to, frame) in slice.as_chunks_mut::<8>().0.iter_mut().zip(&frames) {
                    to[..4].copy_from_slice(&frame[0].to_le_bytes());
                    to[4..].copy_from_slice(&frame[1].to_le_bytes());
                }
                let chunk = datas[0].chunk_mut();
                *chunk.offset_mut() = 0;
                *chunk.stride_mut() = stride as i32;
                *chunk.size_mut() = (want * stride) as u32;
            }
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
        _stream: stream,
        _listener: listener,
        ring,
        target,
    })
}

fn topology_key(mixer: &Mixer, demand: bool) -> String {
    if !mixer.enabled {
        if !demand {
            return "disabled".into();
        }
        let mics: Vec<String> = mixer
            .channels
            .iter()
            .filter(|c| c.source.is_mic())
            .map(|c| c.source.key())
            .collect();
        return format!("demand|{}", mics.join(","));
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

fn rebuild_streams(core: &pw::core::CoreRc, state: &mut GraphState) -> Result<()> {
    let key = topology_key(&state.engine.mixer, state.demand_open);
    if key == state.active_key {
        return Ok(());
    }
    state.inputs.clear();
    state.outputs.clear();
    state.active_key = key;

    // Mixer off: only the mic captures and the Monitor playback, and only while demanded.
    let on_demand = !state.engine.mixer.enabled;
    if on_demand && !state.demand_open {
        state.active = false;
        return Ok(());
    }
    state.active = true;
    fill_streams(core, state);
    Ok(())
}

/// Make the streams that are wanted and missing. A mic that is not connected gets its stream when
/// it appears, see `wants_device`.
fn fill_streams(core: &pw::core::CoreRc, state: &mut GraphState) {
    let on_demand = !state.engine.mixer.enabled;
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

    // 1. Input streams: Virtual sinks (Audio/Sink) + Hardware mic captures
    for ch in &state.engine.mixer.channels {
        if state.inputs.contains_key(&ch.source) || (on_demand && !ch.source.is_mic()) {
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
                match spawn_input_stream(core, v.pipewire_description(), props, false) {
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
                        "node.link-group" => "xdm100.unify",
                        "node.dont-reconnect" => "true",
                        "node.dont-move" => "true",
                        "node.latency" => latency,
                    };
                    match spawn_input_stream(core, "XDM-100 Input", props, mono) {
                        Ok(s) => {
                        state.inputs.insert(Source::Xdm100, s);
                    }
                        Err(e) => eprintln!("failed to create XDM-100 capture stream ({target}): {e:#}"),
                    }
                } else {
                    eprintln!("XDM-100 PipeWire source not found (prefix {XDM_PREFIX})");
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
                    "node.link-group" => "xdm100.unify",
                    "node.dont-reconnect" => "true",
                    "node.dont-move" => "true",
                    "node.latency" => latency,
                };
                match spawn_input_stream(core, &name, props, mono) {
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
        if mix == Mix::Recording || (on_demand && mix != Mix::Monitor) || (!on_demand && !out_cfg.enabled && !(mix == Mix::Monitor && state.demand_open)) {
            continue;
        }
        if state.outputs.contains_key(&mix) {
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
            if let Ok(s) = spawn_output_stream(core, pw_desc, props) {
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
                "node.link-group" => "xdm100.unify",
                "node.latency" => latency,
            };
            if let Some(ref dev) = target {
                props.insert("target.object", dev.as_str());
                props.insert("node.dont-reconnect", "true");
            }
            if let Ok(s) = spawn_output_stream(core, &desc, props) {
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
    mixer: Mixer,
    pads: Pads,
    studio: Studio,
    sounds: Sounds,
) -> Result<()> {
    pw::init();
    let mainloop = pw::main_loop::MainLoopRc::new(None).context("create PipeWire MainLoop")?;
    let context =
        pw::context::ContextRc::new(&mainloop, None).context("create PipeWire Context")?;
    let core = context.connect_rc(None).context("connect to PipeWire daemon")?;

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
        active: false,
        demand_open: false,
    }));

    // Follow devices that are unplugged and plugged in again.
    let registry = core.get_registry_rc().context("follow PipeWire devices")?;
    let mics = Rc::new(RefCell::new(HashMap::new()));
    let _registry_listener = registry
        .add_listener_local()
        .global({
            let state = state.clone();
            let core = core.clone();
            let mics = mics.clone();
            let registry = registry.downgrade();
            move |global| {
                let prop = |key| global.props.and_then(|p| p.get(key));
                let (pw::types::ObjectType::Node, Some(name)) = (&global.type_, prop("node.name")) else {
                    return;
                };
                let (id, name) = (global.id, name.to_owned());
                if prop("media.class") != Some("Audio/Source") || name.starts_with("unify_") {
                    return device_found(&core, &mut state.borrow_mut(), id, Device { name, channels: 2 });
                }
                // The channel count of a mic comes with its details.
                let Some(Ok(node)) = registry.upgrade().map(|r| r.bind::<pw::node::Node, _>(global)) else {
                    return;
                };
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
                mics.borrow_mut().insert(id, (listener, node));
            }
        })
        .global_remove({
            let state = state.clone();
            let core = core.clone();
            move |id| {
                mics.borrow_mut().remove(&id);
                let mut st = state.borrow_mut();
                let Some(device) = st.nodes.remove(&id) else { return };
                let count = st.outputs.len();
                st.device_gone(&device.name);
                if st.outputs.len() < count {
                    fill_streams(&core, &mut st);
                }
            }
        })
        .register();

    // Open the streams once PipeWire has named every device there is.
    let listed = core.sync(0).context("list PipeWire devices")?;
    let _core_listener = core
        .add_listener_local()
        .done({
            let state = state.clone();
            let core = core.clone();
            let snapshot = snapshot.clone();
            move |_, seq| {
                if seq == listed
                    && let Err(e) = rebuild_streams(&core, &mut state.borrow_mut())
                {
                    snapshot.lock().unwrap().error = Some(format!("{e:#}"));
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
                    if let Err(e) = rebuild_streams(&core, &mut st) {
                        err = Some(format!("{e:#}"));
                    }
                }
                EngineCmd::SetHardware { firmware, sound } => {
                    st.engine.set_xdm_hardware(firmware, sound)
                }
                EngineCmd::SetPads(pads) => st.engine.pads.set_pads(pads),
                EngineCmd::SetStudio(studio) => st.engine.studio = studio,
                EngineCmd::PadPress(id) => st.engine.pads.press(id),
                EngineCmd::PadRelease(id) => st.engine.pads.release(id),
                EngineCmd::PadStopAll => st.engine.pads.stop_all(),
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
                EngineCmd::SeekRecording(seconds) => st.engine.recorder.seek(seconds),
                EngineCmd::MicCheck(on) => {
                    if on != st.engine.check.is_some() {
                        st.engine.check = on.then(MicCheck::default);
                    }
                }
                EngineCmd::MicCheckReplay => {
                    if let Some(check) = &mut st.engine.check {
                        check.replay();
                    }
                }
                EngineCmd::Audition(player) => st.engine.recorder.audition = player,
                EngineCmd::Shutdown => {
                    let auto_level = st.engine.mixer.auto_level;
                    let _ = st.engine.recorder.stop(auto_level);
                    st.inputs.clear();
                    st.outputs.clear();
                    if let Some(loop_ref) = ml.upgrade() {
                        loop_ref.quit();
                    }
                    return;
                }
            }
            let mut snap = snapshot.lock().unwrap();
            snap.running = st.mixer_running();
            snap.analysis_generation = crate::recorder::analysis_generation();
            snap.pad_status = st.engine.pad_status();
            snap.actions = st.engine.active_actions();
            snap.recorder = st.engine.recorder.state();
            snap.check = st.engine.check.as_ref().map(MicCheck::state);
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
        let idle_since = std::cell::Cell::new(None::<Instant>);
        move |_| {
            let mut st = state.borrow_mut();
            let plays = st.engine.recorder.is_auditioning() || st.engine.check.is_some();
            let busy = plays
                || (!st.engine.mixer.enabled
                    && (st.engine.recorder.is_recording() || st.engine.pads.is_busy()));
            let (open, since) =
                demand_stays_open(busy, st.demand_open, idle_since.get(), Instant::now());
            idle_since.set(since);
            if open != st.demand_open {
                st.demand_open = open;
                if let Err(e) = rebuild_streams(&core, &mut st) {
                    snapshot.lock().unwrap().error = Some(format!("{e:#}"));
                }
                // The mixer keeps its devices, and only the Speakers mix comes and goes.
                if st.engine.mixer.enabled && !st.engine.mixer.output(Mix::Monitor).enabled {
                    if open {
                        fill_streams(&core, &mut st);
                    } else {
                        st.outputs.remove(&Mix::Monitor);
                    }
                }
            }
            if !st.active {
                let mut snap = snapshot.lock().unwrap();
                snap.running = false;
                return;
            }
            let mut inputs: HashMap<Source, Vec<[f32; 2]>> = HashMap::new();
            for (src, stream) in &st.inputs {
                let mut buf = vec![[0.0f32; 2]; BLOCK_FRAMES];
                stream.ring.lock().unwrap().pull_block(&mut buf);
                inputs.insert(src.clone(), buf);
            }

            let out = st.engine.process(BLOCK_FRAMES, &inputs);
            for (mix, stream) in &st.outputs {
                if let Some(bus) = out.mixes.get(mix) {
                    stream.ring.lock().unwrap().push_block(bus);
                }
            }

            let next = tick_count.get().wrapping_add(1);
            tick_count.set(next);
            // Update shared UI snapshot at ~30 Hz (every 6 blocks)
            if next.is_multiple_of(6)
                && let Ok(mut snap) = snapshot.try_lock()
            {
                snap.running = st.mixer_running();
                snap.meters = out.meters;
                snap.analysis_generation = crate::recorder::analysis_generation();
                snap.pad_status = st.engine.pad_status();
                snap.actions = st.engine.active_actions();
                snap.recorder = st.engine.recorder.state();
                snap.check = st.engine.check.as_ref().map(MicCheck::state);
            }
        }
    });
    timer.update_timer(Some(tick), Some(tick));

    mainloop.run();
    Ok(())
}

/// Enumerate real PipeWire audio input sources and output sinks (excluding UNIFY's own virtual nodes).
pub fn list_audio_devices() -> AudioDevices {
    let mut result = AudioDevices::default();
    let Ok(out) = Command::new("pw-dump").arg("Node").output() else {
        return result;
    };
    if !out.status.success() {
        return result;
    }
    let Ok(dump) = serde_json::from_slice::<Vec<Value>>(&out.stdout) else {
        return result;
    };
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
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn on_demand_streams_open_when_busy_and_close_after_the_hold() {
        let t0 = Instant::now();
        // Busy opens them.
        assert_eq!(demand_stays_open(true, false, None, t0), (true, None));
        // Idle while open starts the hold timer and keeps them open.
        let (open, since) = demand_stays_open(false, true, None, t0);
        assert_eq!((open, since), (true, Some(t0)));
        let (open, _) = demand_stays_open(false, true, since, t0 + Duration::from_millis(1999));
        assert!(open);
        // The hold has run out, so they close.
        let (open, since) = demand_stays_open(false, true, since, t0 + DEMAND_HOLD);
        assert_eq!((open, since), (false, Some(t0)));
        // Idle while closed stays closed with no timer running.
        assert_eq!(demand_stays_open(false, false, None, t0), (false, None));
        // Busy again clears the idle timer.
        assert_eq!(demand_stays_open(true, true, Some(t0), t0 + Duration::from_secs(1)), (true, None));
    }
}
