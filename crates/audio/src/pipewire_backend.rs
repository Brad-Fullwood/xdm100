//! Native Rust PipeWire backend (`libpipewire-0.3`): dynamically creates virtual UNIFY
//! sinks and sources ONLY while the mixer is enabled, leaving the raw XDM-100 untouched.
//! With the mixer off, the mic captures and the Monitor playback stream open only while a
//! recording, an audition or a pad needs them, and close after `DEMAND_HOLD` of quiet.
use crate::{dsp::SAMPLE_RATE, engine::MixEngine};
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
    collections::{BTreeMap, HashMap, VecDeque},
    path::PathBuf,
    process::Command,
    rc::Rc,
    sync::{Arc, Mutex},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use xdm100_core::{
    ipc::{AudioDevice, AudioDevices, Meters},
    mixer::{ActiveActions, Mix, Mixer, PadStatus, Pads, Source, Tracks},
    protocol::Firmware,
    recording::RecorderState,
    settings::Sound,
};

const BLOCK_FRAMES: usize = 256;
const MAX_RING_FRAMES: usize = 4096;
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
    /// Changes when a recording's loudness and peaks are saved. See `recorder::analysis_generation`.
    pub analysis_generation: u64,
    pub error: Option<String>,
}

enum EngineCmd {
    SetMixer(Mixer),
    SetHardware {
        firmware: Option<Firmware>,
        sound: Sound,
    },
    SetPads(Pads),
    PadPress(u8),
    PadRelease(u8),
    PadStopAll,
    RecordStart {
        tracks: Tracks,
        name: Option<String>,
    },
    RecordStop,
    RecordMarker(String),
    PlayRecording(Option<PathBuf>),
    SeekRecording(f64),
    Shutdown,
}

pub struct AudioHandle {
    tx: PwSender<EngineCmd>,
    snapshot: Arc<Mutex<AudioSnapshot>>,
    thread: Option<JoinHandle<()>>,
}

impl AudioHandle {
    pub fn start(mixer: Mixer, pads: Pads) -> Result<Self> {
        let (tx, rx) = channel::channel::<EngineCmd>();
        let snapshot = Arc::new(Mutex::new(AudioSnapshot::default()));
        let snap_bg = snapshot.clone();

        let thread = thread::Builder::new()
            .name("xdm100-pipewire".into())
            .spawn(move || {
                if let Err(e) = run_pipewire_loop(rx, snap_bg.clone(), mixer, pads) {
                    let mut s = snap_bg.lock().unwrap();
                    s.running = false;
                    s.error = Some(format!("audio engine: {e:#}"));
                }
            })
            .context("spawn PipeWire audio thread")?;

        Ok(Self {
            tx,
            snapshot,
            thread: Some(thread),
        })
    }

    pub fn snapshot(&self) -> AudioSnapshot {
        self.snapshot.lock().unwrap().clone()
    }

    pub fn set_mixer(&self, mixer: Mixer) {
        let _ = self.tx.send(EngineCmd::SetMixer(mixer));
    }

    pub fn set_hardware(&self, firmware: Option<Firmware>, sound: Sound) {
        let _ = self.tx.send(EngineCmd::SetHardware { firmware, sound });
    }

    pub fn set_pads(&self, pads: Pads) {
        let _ = self.tx.send(EngineCmd::SetPads(pads));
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
        let _ = self.tx.send(EngineCmd::PlayRecording(path));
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

/// Shared per-stream ring buffer (accessed from PipeWire process callbacks and our timer).
type Ring = Arc<Mutex<VecDeque<[f32; 2]>>>;

struct ActiveStream {
    _stream: StreamRc,
    _listener: StreamListener<()>,
}

struct GraphState {
    engine: MixEngine,
    in_rings: HashMap<Source, Ring>,
    out_rings: HashMap<Mix, Ring>,
    streams: Vec<ActiveStream>,
    active_key: String,
    /// Streams are open: the mixer's streams, or the on-demand streams while the mixer is off.
    active: bool,
    /// Mixer off, and the on-demand streams are wanted.
    demand_open: bool,
}

impl GraphState {
    /// Virtual devices exist. The on-demand streams do not count.
    fn mixer_running(&self) -> bool {
        self.active && self.engine.mixer.enabled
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

fn audio_format_pod(channels: u32) -> Vec<u8> {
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

fn spawn_input_stream(
    core: &pw::core::CoreRc,
    name: &str,
    props: pw::properties::PropertiesBox,
    ring: Ring,
    mono: bool,
) -> Result<ActiveStream> {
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
                let floats = bytes.len() / 4;
                if mono {
                    if floats >= 1
                        && let Ok(mut q) = ring.try_lock()
                    {
                        for sample in bytes[..floats * 4].as_chunks::<4>().0 {
                            let s = f32::from_le_bytes(*sample);
                            if q.len() >= MAX_RING_FRAMES {
                                q.pop_front();
                            }
                            q.push_back([s, s]);
                        }
                    }
                } else if floats >= 2
                    && let Ok(mut q) = ring.try_lock()
                {
                    for pair in bytes[..floats * 4].as_chunks::<8>().0 {
                        let l = f32::from_le_bytes(pair[0..4].try_into().unwrap());
                        let r = f32::from_le_bytes(pair[4..8].try_into().unwrap());
                        if q.len() >= MAX_RING_FRAMES {
                            q.pop_front();
                        }
                        q.push_back([l, r]);
                    }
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
    })
}

fn spawn_output_stream(
    core: &pw::core::CoreRc,
    name: &str,
    props: pw::properties::PropertiesBox,
    ring: Ring,
) -> Result<ActiveStream> {
    let stream = StreamRc::new(core.clone(), name, props).context("create output stream")?;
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
            let stride = 8usize; // stereo f32
            let max_frames = datas[0].data().map_or(0, |d| d.len() / stride);
            let want = max_frames.min(BLOCK_FRAMES);
            if want == 0 {
                return;
            }
            if let Some(slice) = datas[0].data() {
                let mut written = 0usize;
                if let Ok(mut q) = ring.try_lock() {
                    while written < want {
                        let frame = q.pop_front().unwrap_or([0.0, 0.0]);
                        let off = written * stride;
                        slice[off..off + 4].copy_from_slice(&frame[0].to_le_bytes());
                        slice[off + 4..off + 8].copy_from_slice(&frame[1].to_le_bytes());
                        written += 1;
                    }
                } else {
                    slice[..want * stride].fill(0);
                    written = want;
                }
                let chunk = datas[0].chunk_mut();
                *chunk.offset_mut() = 0;
                *chunk.stride_mut() = stride as i32;
                *chunk.size_mut() = (written * stride) as u32;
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

fn find_node_with_prefix(prefix: &str) -> Option<(String, u32)> {
    let out = Command::new("pw-dump").arg("Node").output().ok()?;
    if !out.status.success() {
        return None;
    }
    let dump: Vec<Value> = serde_json::from_slice(&out.stdout).ok()?;
    dump.into_iter().find_map(|n| {
        let props = &n["info"]["props"];
        let name = props["node.name"].as_str()?;
        let ch = props["audio.channels"].as_u64().unwrap_or(2) as u32;
        name.starts_with(prefix).then(|| (name.to_owned(), ch))
    })
}

fn node_channels(node_name: &str) -> u32 {
    find_node_with_prefix(node_name).map_or(2, |(_, ch)| ch)
}

fn rebuild_streams(core: &pw::core::CoreRc, state: &mut GraphState) -> Result<()> {
    let key = topology_key(&state.engine.mixer, state.demand_open);
    if key == state.active_key {
        return Ok(());
    }
    state.streams.clear();
    state.in_rings.clear();
    state.out_rings.clear();
    state.active_key = key;

    // Mixer off: only the mic captures and the Monitor playback, and only while demanded.
    let on_demand = !state.engine.mixer.enabled;
    if on_demand && !state.demand_open {
        state.active = false;
        return Ok(());
    }

    let xdm_in = find_node_with_prefix(XDM_PREFIX);
    let xdm_hp = find_node_with_prefix(XDM_HEADPHONES_PREFIX).map(|(n, _)| n);
    let latency = if state.engine.mixer.ultra_low_latency {
        "128/48000"
    } else {
        "256/48000"
    };

    // 1. Input streams: Virtual sinks (Audio/Sink) + Hardware mic captures
    for ch in &state.engine.mixer.channels {
        if on_demand && !ch.source.is_mic() {
            continue;
        }
        match &ch.source {
            Source::Pads => {}
            Source::Virtual(v) => {
                let ring: Ring = Arc::new(Mutex::new(VecDeque::with_capacity(MAX_RING_FRAMES)));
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
                match spawn_input_stream(core, v.pipewire_description(), props, ring.clone(), false) {
                    Ok(s) => {
                        state.in_rings.insert(ch.source.clone(), ring);
                        state.streams.push(s);
                    }
                    Err(e) => eprintln!("failed to create virtual sink {}: {e:#}", v.pipewire_name()),
                }
            }
            Source::Xdm100 => {
                if let Some((ref target, ch_count)) = xdm_in {
                    let mono = ch_count == 1;
                    let ring: Ring = Arc::new(Mutex::new(VecDeque::with_capacity(MAX_RING_FRAMES)));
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
                    match spawn_input_stream(core, "XDM-100 Input", props, ring.clone(), mono) {
                        Ok(s) => {
                            state.in_rings.insert(Source::Xdm100, ring);
                            state.streams.push(s);
                        }
                        Err(e) => eprintln!("failed to create XDM-100 capture stream ({target}): {e:#}"),
                    }
                } else {
                    eprintln!("XDM-100 PipeWire source not found (prefix {XDM_PREFIX})");
                }
            }
            Source::Mic(node) => {
                let mono = node_channels(node) == 1;
                let ring: Ring = Arc::new(Mutex::new(VecDeque::with_capacity(MAX_RING_FRAMES)));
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
                match spawn_input_stream(core, &name, props, ring.clone(), mono) {
                    Ok(s) => {
                        state.in_rings.insert(ch.source.clone(), ring);
                        state.streams.push(s);
                    }
                    Err(e) => eprintln!("failed to create mic capture stream ({node}): {e:#}"),
                }
            }
        }
    }

    // 2. Output streams: Virtual capture sources (Stream, Chat) + Playback mixes (Monitor, Headphones 1..4)
    for mix in Mix::ALL {
        let out_cfg = state.engine.mixer.output(mix);
        if mix == Mix::Recording || (on_demand && mix != Mix::Monitor) || (!on_demand && !out_cfg.enabled) {
            continue;
        }
        let ring: Ring = Arc::new(Mutex::new(VecDeque::with_capacity(MAX_RING_FRAMES)));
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
            if let Ok(s) = spawn_output_stream(core, pw_desc, props, ring.clone()) {
                state.out_rings.insert(mix, ring);
                state.streams.push(s);
            }
        } else if mix.is_output() {
            let target = out_cfg.device.clone().or_else(|| {
                if mix == Mix::Headphones1 {
                    xdm_hp.clone()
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
            if let Ok(s) = spawn_output_stream(core, &desc, props, ring.clone()) {
                state.out_rings.insert(mix, ring);
                state.streams.push(s);
            }
        }
    }

    state.active = true;
    Ok(())
}

fn run_pipewire_loop(
    rx: channel::Receiver<EngineCmd>,
    snapshot: Arc<Mutex<AudioSnapshot>>,
    mixer: Mixer,
    pads: Pads,
) -> Result<()> {
    pw::init();
    let mainloop = pw::main_loop::MainLoopRc::new(None).context("create PipeWire MainLoop")?;
    let context =
        pw::context::ContextRc::new(&mainloop, None).context("create PipeWire Context")?;
    let core = context.connect_rc(None).context("connect to PipeWire daemon")?;

    let mut engine = MixEngine::new(mixer.complete());
    engine.pads.set_pads(pads);
    let state = Rc::new(RefCell::new(GraphState {
        engine,
        in_rings: HashMap::new(),
        out_rings: HashMap::new(),
        streams: vec![],
        active_key: String::new(),
        active: false,
        demand_open: false,
    }));

    if let Err(e) = rebuild_streams(&core, &mut state.borrow_mut()) {
        snapshot.lock().unwrap().error = Some(format!("{e:#}"));
    }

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
                    st.demand_open = false;
                    if let Err(e) = rebuild_streams(&core, &mut st) {
                        err = Some(format!("{e:#}"));
                    }
                }
                EngineCmd::SetHardware { firmware, sound } => {
                    st.engine.set_xdm_hardware(firmware, sound);
                    if firmware.is_some()
                        && st.engine.mixer.enabled
                        && !st.in_rings.contains_key(&Source::Xdm100)
                    {
                        st.active_key.clear();
                        if let Err(e) = rebuild_streams(&core, &mut st) {
                            err = Some(format!("{e:#}"));
                        }
                    }
                }
                EngineCmd::SetPads(pads) => st.engine.pads.set_pads(pads),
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
                EngineCmd::PlayRecording(path) => {
                    if let Err(e) = st.engine.recorder.start_audition(path.as_deref()) {
                        err = Some(format!("{e:#}"));
                    }
                }
                EngineCmd::Shutdown => {
                    let auto_level = st.engine.mixer.auto_level;
                    let _ = st.engine.recorder.stop(auto_level);
                    st.streams.clear();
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
            if !st.engine.mixer.enabled {
                let busy = st.engine.recorder.is_recording()
                    || st.engine.recorder.is_auditioning()
                    || st.engine.pads.is_busy();
                let (open, since) =
                    demand_stays_open(busy, st.demand_open, idle_since.get(), Instant::now());
                idle_since.set(since);
                if open != st.demand_open {
                    st.demand_open = open;
                    if let Err(e) = rebuild_streams(&core, &mut st) {
                        snapshot.lock().unwrap().error = Some(format!("{e:#}"));
                    }
                }
            }
            if !st.active {
                let mut snap = snapshot.lock().unwrap();
                snap.running = false;
                return;
            }
            let mut inputs: HashMap<Source, Vec<[f32; 2]>> = HashMap::new();
            for (src, ring) in &st.in_rings {
                let mut buf = vec![[0.0f32; 2]; BLOCK_FRAMES];
                if let Ok(mut q) = ring.try_lock() {
                    let avail = q.len().min(BLOCK_FRAMES);
                    for frame in buf.iter_mut().take(avail) {
                        *frame = q.pop_front().unwrap_or([0.0, 0.0]);
                    }
                }
                inputs.insert(src.clone(), buf);
            }

            let out = st.engine.process(BLOCK_FRAMES, &inputs);
            for (mix, ring) in &st.out_rings {
                if let Some(bus) = out.mixes.get(mix)
                    && let Ok(mut q) = ring.try_lock()
                {
                    for &frame in bus {
                        if q.len() >= MAX_RING_FRAMES {
                            q.pop_front();
                        }
                        q.push_back(frame);
                    }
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
