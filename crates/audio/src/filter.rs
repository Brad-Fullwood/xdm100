//! The studio sound that programs hear instead of the plain mic.
//!
//! WirePlumber puts this smart filter between the XDM-100 and every program that uses it, see
//! `docs/audio.md`. Both streams run in the same cycle of the mic, so it adds [`crate::studio::DELAY`]
//! and nothing else.
use crate::{
    dsp::SAMPLE_RATE,
    keeping::{Kept, Watch},
    pipewire_backend::{BLOCK_FRAMES, audio_format_pod, capture_bytes},
    ring::{Epoch, Privacy},
    studio::StudioChain,
    voice_fx::VoiceFxProcessor,
};
use anyhow::{Context, Result};
use pipewire::{
    self as pw,
    properties::properties,
    spa::{pod::Pod, utils::Direction},
    stream::{StreamFlags, StreamListener, StreamRc, StreamState},
};
use std::{
    collections::{HashSet, VecDeque},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};
use xdm100_core::{apps::STUDIO_NODE, mixer::Voice, studio::Studio};

/// Streams of this app that must hear the plain mic are in this group.
pub use xdm100_core::gain::LINK_GROUP;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct FilterSound {
    pub studio: Studio,
    pub voice: Voice,
    /// Programs hear nothing.
    pub silent: bool,
}

impl FilterSound {
    /// Programs have to hear something else than the plain mic.
    pub fn is_active(&self) -> bool {
        self.silent || self.studio.is_active() || self.voice.is_active()
    }
}

pub struct StudioFilter {
    // Dropped in this order: the capture starts the other one.
    _hears: StreamListener<()>,
    capture: StreamRc,
    _speaks: StreamListener<()>,
    source: StreamRc,
    ready: Arc<Mutex<Ready>>,
    /// A passive capture link is present even with no outside listener.
    pub(crate) capture_link: Option<(u32, u32)>,
    /// `node.name` of the mic.
    pub target: String,
}

/// More than this can only pile up when the program side has stopped.
const MOST: usize = 8192;

/// A capture in flight when the control loop clears the queue cannot put
/// samples from the previous route back in it.
struct Ready {
    epoch: Epoch,
    frames: VecDeque<f32>,
}

impl Ready {
    fn new(epoch: Epoch) -> Self {
        Self { epoch, frames: VecDeque::with_capacity(MOST) }
    }

    fn begin(&mut self, epoch: Epoch) {
        if self.epoch.changed(epoch) {
            self.frames.clear();
        }
    }

    fn push(&mut self, epoch: Epoch, mono: &[f32]) {
        if epoch != self.epoch {
            return;
        }
        let mono = &mono[mono.len().saturating_sub(MOST)..];
        self.frames.drain(..(self.frames.len() + mono.len()).saturating_sub(MOST));
        self.frames.extend(mono);
    }

    fn write(&mut self, epoch: Epoch, samples: &mut [[u8; 4]]) {
        if epoch != self.epoch || epoch.private() {
            if epoch == self.epoch {
                self.frames.drain(..samples.len().min(self.frames.len()));
            }
            samples.fill([0; 4]);
            return;
        }
        for to in samples {
            *to = self.frames.pop_front().unwrap_or_default().to_le_bytes();
        }
    }
}

struct PublicVoice {
    epoch: Epoch,
    chain: StudioChain,
    pedals: VoiceFxProcessor,
    both: Vec<[f32; 2]>,
}

impl PublicVoice {
    fn new(epoch: Epoch, chain: StudioChain) -> Self {
        Self { epoch, chain, pedals: VoiceFxProcessor::default(), both: vec![[0.0; 2]; MOST] }
    }

    /// A callback can miss both edges while there is no listener.
    fn begin(&mut self, epoch: Epoch) -> bool {
        if !self.epoch.changed(epoch) {
            return false;
        }
        self.chain.discard_audio();
        self.pedals.discard_audio();
        true
    }

    fn process(&mut self, mono: &mut [f32], sound: &FilterSound, discard: bool) {
        // A mute after the pedals alone plays the end of the last private word on Resume.
        // The atomic epoch is authoritative even if the settings lock is busy.
        if self.epoch.private() || discard || sound.silent {
            mono.fill(0.0);
            return;
        }
        self.chain.process(mono, &sound.studio);
        if sound.voice.is_active() {
            let both = &mut self.both[..mono.len()];
            for (to, s) in both.iter_mut().zip(&*mono) {
                *to = [*s; 2];
            }
            self.pedals.process(both, &sound.voice);
            for (to, [l, r]) in mono.iter_mut().zip(&*both) {
                *to = ((l + r) / 2.0).clamp(-1.0, 1.0);
            }
        }
    }
}

impl StudioFilter {
    pub(crate) fn connected(&self) -> bool {
        // With no listener both streams may stay paused indefinitely.
        [&self.capture, &self.source].iter().all(|stream| {
            matches!(stream.state(), StreamState::Paused | StreamState::Streaming)
        })
    }

    pub(crate) fn source_id(&self) -> u32 {
        self.source.node_id()
    }

    pub(crate) fn capture_id(&self) -> u32 {
        self.capture.node_id()
    }

    pub(crate) fn flush(&self, epoch: Epoch) -> bool {
        let Ok(mut ready) = self.ready.try_lock() else { return false };
        ready.begin(epoch);
        drop(ready);
        [&self.capture, &self.source].iter().all(|stream| {
            !matches!(stream.state(), StreamState::Paused | StreamState::Streaming)
                || stream.flush(false).is_ok()
        })
    }

    pub(crate) fn open(
        core: &pw::core::CoreRc,
        target: &str,
        sound: Arc<Mutex<FilterSound>>,
        kept: Arc<Kept>,
        privacy: Arc<Privacy>,
    ) -> Result<Self> {
        let ready = Arc::new(Mutex::new(Ready::new(privacy.current())));
        let source = StreamRc::new(
            core.clone(),
            "XDM-100 studio sound",
            properties! {
                "media.type" => "Audio",
                "media.class" => "Audio/Source/Internal",
                "node.name" => STUDIO_NODE,
                "node.description" => "XDM-100 studio sound",
                "application.name" => "XDM-100",
                "audio.position" => "MONO",
                "node.link-group" => LINK_GROUP,
                "filter.smart" => "true",
                "filter.smart.name" => "xdm100-studio",
                "filter.smart.target" => format!("{{ node.name = \"{target}\" }}").as_str(),
            },
        )
        .context("create the studio source")?;
        let speaks = source
            .add_local_listener_with_user_data(())
            .process({
                let ready = ready.clone();
                let privacy = privacy.clone();
                move |stream, _| {
                    let epoch = privacy.current();
                    let Some(mut buf) = stream.dequeue_buffer() else { return };
                    let requested = buf.requested() as usize;
                    let Some(data) = buf.datas_mut().first_mut() else { return };
                    *data.chunk_mut().size_mut() = 0;
                    let mut queue = ready.try_lock().ok();
                    let count = if requested == 0 {
                        queue.as_ref().map(|q| q.frames.len()).filter(|n| *n > 0).unwrap_or(BLOCK_FRAMES)
                    } else {
                        requested
                    };
                    let Some(slice) = data.data() else { return };
                    let samples = slice.as_chunks_mut::<4>().0;
                    let count = count.min(samples.len());
                    if let Some(ready) = &mut queue {
                        ready.write(epoch, &mut samples[..count]);
                    }
                    if queue.is_none() || privacy.current() != epoch {
                        samples[..count].fill([0; 4]);
                    }
                    let chunk = data.chunk_mut();
                    *chunk.offset_mut() = 0;
                    *chunk.stride_mut() = 4;
                    *chunk.size_mut() = (count * 4) as u32;
                    // Keep the queue locked through the hand-off to PipeWire. A successful
                    // control-loop flush then also covers this delivery.
                    drop(buf);
                }
            })
            .register()
            .context("register the studio source")?;

        let paused = Arc::new(AtomicBool::new(true));
        let capture = StreamRc::new(
            core.clone(),
            "XDM-100 plain",
            properties! {
                "media.type" => "Audio",
                "media.category" => "Capture",
                "node.name" => "unify_studio_input",
                "node.description" => "XDM-100 studio sound input",
                "application.name" => "XDM-100",
                "audio.position" => "MONO",
                "target.object" => target,
                "node.link-group" => LINK_GROUP,
                // Keep the same smart filter in place for a private unplug/replug.
                // Wait for this particular target instead of falling back to another mic.
                "node.dont-fallback" => "true",
                "node.dont-move" => "true",
                "node.linger" => "true",
                // The mic can sleep while no program listens.
                "node.passive" => "true",
            },
        )
        .context("create the studio input")?;
        let hears = capture
            .add_local_listener_with_user_data(())
            .state_changed({
                let paused = paused.clone();
                move |_, _, _, _| paused.store(true, Relaxed)
            })
            .process({
                let source = source.clone();
                let ready = ready.clone();
                let mut voice = PublicVoice::new(privacy.current(), StudioChain::prepared());
                let mut now = FilterSound::default();
                let mut watch = Watch::default();
                let mut mono = vec![0.0; MOST];
                move |stream, _| {
                    // Never wait for the thread that changes it.
                    if let Ok(sound) = sound.try_lock()
                        && *sound != now
                    {
                        now.clone_from(&sound);
                    }
                    let epoch = privacy.current();
                    let mut boundary = None;
                    let (late, mut heard) = (voice.chain.late, 0);
                    while let Some(mut buf) = stream.dequeue_buffer() {
                        let Some(data) = buf.datas_mut().first_mut() else { break };
                        let samples = capture_bytes(data).as_chunks::<4>().0;
                        heard += samples.len() as u64;
                        for part in samples.chunks(MOST) {
                            let discard = *boundary.get_or_insert_with(|| voice.begin(epoch));
                            let mono = &mut mono[..part.len()];
                            for (to, bytes) in mono.iter_mut().zip(part) {
                                *to = f32::from_le_bytes(*bytes);
                            }
                            voice.process(mono, &now, discard || privacy.current() != epoch);
                            if let Ok(mut ready) = ready.try_lock() {
                                ready.push(epoch, mono);
                            }
                        }
                    }
                    let _ = source.trigger_process();
                    if paused.swap(false, Relaxed) {
                        watch.pause();
                    }
                    if let Ok(time) = stream.time() {
                        let rate = time.rate();
                        let clock = time.ticks() as u128 * SAMPLE_RATE as u128 * rate.num as u128 / rate.denom.max(1) as u128;
                        watch.cycle(clock as u64, heard, voice.chain.late > late, Instant::now(), &kept);
                    }
                }
            })
            .register()
            .context("register the studio input")?;

        let pod = audio_format_pod(1);
        let mut params = [Pod::from_bytes(&pod).expect("valid pod")];
        let flags = StreamFlags::AUTOCONNECT | StreamFlags::MAP_BUFFERS | StreamFlags::RT_PROCESS;
        capture
            .connect(Direction::Input, None, flags, &mut params)
            .context("connect the studio input")?;
        source
            .connect(Direction::Output, None, flags | StreamFlags::TRIGGER, &mut params)
            .context("connect the studio source")?;
        Ok(Self {
            _hears: hears,
            capture,
            _speaks: speaks,
            source,
            ready,
            capture_link: None,
            target: target.to_owned(),
        })
    }
}

/// pipewire-pulse waits for a recordable peer before acknowledging a new recording.
/// Its standard check (`pw_manager_object_is_recordable`) excludes Audio/Source/Internal.
/// A passive link to the real mic still carries audio when the graph runs. Instead,
/// create a zero-only peer for the handshake and drop it as soon as Pulse has replied.
/// The regular smart filter remains the only path that can deliver a voice.
struct SilentPeer {
    _listener: StreamListener<()>,
    stream: StreamRc,
    opened: Instant,
}

pub(crate) use xdm100_core::apps::INTRO_NODE;

impl SilentPeer {
    fn open(core: &pw::core::CoreRc) -> Result<Self> {
        let stream = StreamRc::new(
            core.clone(),
            "XDM-100 recording start",
            properties! {
                "media.type" => "Audio",
                "media.class" => "Audio/Source/Virtual",
                "node.name" => INTRO_NODE,
                "node.description" => "XDM-100 recording start",
                "application.name" => "XDM-100",
                "node.virtual" => "true",
                "priority.session" => "0",
                "audio.position" => "MONO",
                "node.autoconnect" => "false",
                // WirePlumber does not configure the ports of an unconnected virtual
                // source. Ask the PipeWire adapter for its mono port before we link it.
                "adapter.auto-port-config" => "{ mode = dsp position = preserve }",
            },
        )?;
        let listener = stream.add_local_listener_with_user_data(()).process(|stream, _| {
            let Some(mut buf) = stream.dequeue_buffer() else { return };
            let requested = buf.requested() as usize;
            let Some(data) = buf.datas_mut().first_mut() else { return };
            *data.chunk_mut().size_mut() = 0;
            let Some(bytes) = data.data() else { return };
            let count = write_silence(bytes, requested);
            let chunk = data.chunk_mut();
            *chunk.offset_mut() = 0;
            *chunk.stride_mut() = 4;
            *chunk.size_mut() = (count * 4) as u32;
        }).register()?;
        let pod = audio_format_pod(1);
        stream.connect(
            Direction::Output,
            None,
            StreamFlags::MAP_BUFFERS | StreamFlags::RT_PROCESS,
            &mut [Pod::from_bytes(&pod).expect("valid pod")],
        )?;
        Ok(Self { _listener: listener, stream, opened: Instant::now() })
    }
}

fn write_silence(bytes: &mut [u8], requested: usize) -> usize {
    let count = if requested == 0 { BLOCK_FRAMES } else { requested }.min(bytes.len() / 4);
    bytes[..count * 4].fill(0);
    count
}

#[derive(Default)]
pub struct Introductions {
    /// Recordings that pipewire-pulse made and that have not started yet.
    pulse: HashSet<u32>,
    peer: Option<SilentPeer>,
    port: Option<(u32, u32)>,
    /// Node and input port of the recordings that wait for an introduction.
    waiting: Vec<(u32, u32)>,
    /// By node. They end when they are dropped.
    links: Vec<(u32, Instant, pw::link::Link)>,
}

/// pipewire-pulse sets this on a recording's node when it tells the program that it has started.
pub const PULSE_STARTED: &str = "pulse.attr.fragsize";

/// A program that has not started by now has given up.
const LONGEST: Duration = Duration::from_secs(10);

/// A link that PipeWire announced: node and port of both ends.
#[derive(Clone, Copy)]
pub struct Linked {
    pub from: (u32, u32),
    pub to: (u32, u32),
}

impl Introductions {
    pub fn pulse_node(&mut self, id: u32) {
        self.pulse.insert(id);
    }

    pub fn started(&mut self, id: u32) {
        self.pulse.remove(&id);
        self.waiting.retain(|(node, _)| *node != id);
        self.links.retain(|(node, ..)| *node != id);
    }

    pub fn gone(&mut self, id: u32) {
        self.started(id);
        self.waiting.retain(|(_, input)| *input != id);
        self.port.take_if(|(node, port)| *node == id || *port == id);
    }

    pub(crate) fn output(&mut self, node: u32, port: u32) {
        self.port = Some((node, port));
    }

    pub fn linked(&mut self, link: Linked, studio: Option<u32>) {
        if Some(link.from.0) == studio && self.pulse.contains(&link.to.0) && !self.waiting.contains(&link.to) {
            self.waiting.push(link.to);
        }
    }

    pub fn tick(&mut self, core: &pw::core::CoreRc, now: Instant) {
        self.links.retain(|(_, since, _)| now.duration_since(*since) < LONGEST);
        // A peer whose port never appeared must not stay in the device list.
        if self.port.is_none() && self.peer.as_ref().is_some_and(|p| now.duration_since(p.opened) >= LONGEST) {
            self.waiting.clear();
        }
        if self.waiting.is_empty() {
            if self.links.is_empty() {
                self.peer = None;
                self.port = None;
            }
            return;
        }
        let Some(peer) = &self.peer else {
            match SilentPeer::open(core) {
                Ok(peer) => self.peer = Some(peer),
                Err(e) => {
                    self.waiting.clear();
                    eprintln!("failed to start a silent PulseAudio peer: {e:#}");
                }
            }
            return;
        };
        // Use only the port on our own live stream, including after registry ID reuse.
        let Some((output, port)) = self.port.filter(|(node, _)| *node == peer.stream.node_id()) else { return };
        for (node, input) in self.waiting.drain(..) {
            let made = core.create_object::<pw::link::Link>(
                "link-factory",
                &properties! {
                    "link.output.node" => output.to_string(),
                    "link.output.port" => port.to_string(),
                    "link.input.node" => node.to_string(),
                    "link.input.port" => input.to_string(),
                    "link.passive" => "true",
                },
            );
            match made {
                Ok(link) => self.links.push((node, now, link)),
                Err(e) => eprintln!("failed to introduce a program to the mic: {e}"),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use xdm100_core::mixer::{Echo, Reverb, Room};

    #[test]
    fn privacy_switches_and_full_queues_allocate_nothing_in_the_callbacks() {
        use crate::ring::Ring;
        let privacy = Privacy::default();
        let mut path = PublicVoice::new(privacy.current(), StudioChain::live());
        let mut ready = Ready::new(privacy.current());
        let mut ring = Ring::default();
        let sound = FilterSound {
            voice: Voice { echo: Some(Echo::default()), reverb: Some(Reverb::default()), ..Voice::default() },
            ..FilterSound::default()
        };
        let mut samples = [0.23; 997];
        // As in tests/realtime.rs, initialise the thread-local speech detector FFT.
        path.process(&mut samples, &sound, false);
        let calls = crate::allocations::counted(|| {
            for on in [true, false, true, false] {
                privacy.set(on);
                let epoch = privacy.current();
                ready.begin(epoch);
                ring.begin(epoch);
                for _ in 0..14 {
                    let discard = path.begin(epoch);
                    samples.fill(0.15);
                    path.process(&mut samples, &sound, discard);
                    ready.push(epoch, &samples);
                    ready.write(epoch, &mut [[0; 4]; 71]);
                    ring.push(samples.iter().map(|s| [*s; 2]));
                    ring.pull(&mut [[0.0; 2]; 129]);
                }
            }
        });
        assert_eq!(calls, 0);
    }

    #[test]
    fn privacy_excludes_the_input_before_the_studio_delay_and_the_pedals() {
        let privacy = Privacy::default();
        let mut path = PublicVoice::new(privacy.current(), StudioChain::live());
        // Simulate a missed settings lock. The cached sound still says public.
        let sound = FilterSound {
            voice: Voice {
                echo: Some(Echo { delay: 0.12, decay: 0.85, mix: 0.9, ..Echo::default() }),
                reverb: Some(Reverb { room: Room::LargeHall, ..Reverb::default() }),
                ..Voice::default()
            },
            ..FilterSound::default()
        };
        let sizes = [13, 480, 511, 1097, 82, 1, 256];
        privacy.set(true);
        for n in sizes.into_iter().cycle().take(50) {
            let mut samples: Vec<f32> = (0..n).map(|i| (i as f32 * 0.071).sin() * 0.5).collect();
            let discard = path.begin(privacy.current());
            path.process(&mut samples, &sound, discard);
            assert!(samples.iter().all(|s| *s == 0.0));
        }
        assert_eq!(path.chain.meters().peaks, [0.0; 2]);
        privacy.set(false);
        let discard = path.begin(privacy.current());
        assert!(discard);
        // The delivery being captured across Resume is still private.
        let mut crossing = [0.7; 509];
        path.process(&mut crossing, &sound, discard);
        assert_eq!(crossing, [0.0; 509]);
        for n in sizes.into_iter().cycle().take(150) {
            let mut quiet = vec![0.0; n];
            path.process(&mut quiet, &sound, false);
            assert!(quiet.iter().all(|s| *s == 0.0), "delayed voice after Resume");
        }
        let mut fresh: Vec<f32> = (0..MOST).map(|i| (i as f32 * 0.159).sin() * 0.2).collect();
        path.process(&mut fresh, &sound, false);
        assert!(fresh.iter().any(|s| s.abs() > 0.02));
        // With no listener, neither callback need run during a whole private interval.
        privacy.set(true);
        privacy.set(false);
        assert!(path.begin(privacy.current()));
        for _ in 0..3 {
            fresh.fill(0.0);
            path.process(&mut fresh, &sound, false);
            assert!(fresh.iter().all(|s| *s == 0.0));
        }
    }

    #[test]
    fn privacy_invalidates_queued_and_in_flight_filter_audio_on_both_edges() {
        let privacy = Privacy::default();
        let initial = privacy.current();
        let mut ready = Ready::new(initial);
        let capacity = ready.frames.capacity();
        ready.push(initial, &[0.25; MOST]);
        ready.push(initial, &[0.75; 517]);
        assert_eq!((ready.frames.len(), ready.frames.capacity()), (MOST, capacity));
        privacy.set(true);
        let private = privacy.current();
        let mut out = [[255; 4]; 137];
        ready.write(private, &mut out);
        assert_eq!(out, [[0; 4]; 137]);
        ready.begin(private);
        ready.push(initial, &[0.25; 101]);
        assert!(ready.frames.is_empty());
        // Even a corrupted producer cannot bypass the output guard.
        ready.push(private, &[0.5; 1033]);
        ready.write(private, &mut out);
        assert_eq!(out, [[0; 4]; 137]);
        privacy.set(false);
        let resumed = privacy.current();
        ready.write(resumed, &mut out);
        assert_eq!(out, [[0; 4]; 137]);
        ready.begin(resumed);
        ready.push(private, &[0.5; 912]);
        ready.push(resumed, &[-0.125; 74]);
        ready.write(resumed, &mut out);
        assert_eq!(out[..74], [(-0.125f32).to_le_bytes(); 74]);
        assert_eq!(out[74..], [[0; 4]; 63]);
        assert_eq!(ready.frames.capacity(), capacity);
    }

    #[test]
    fn privacy_pulse_introduction_overwrites_every_requested_sample_even_on_reconnect() {
        for requested in [0, 1, 7, 256, 997, 8192] {
            let mut bytes = [0xff; 4133];
            let frames = write_silence(&mut bytes, requested);
            assert_eq!(frames, if requested == 0 { BLOCK_FRAMES } else { requested.min(4133 / 4) });
            assert!(bytes[..frames * 4].iter().all(|b| *b == 0));
        }
        let mut meet = Introductions::default();
        for port in [12, 15] {
            meet.pulse_node(11);
            meet.linked(Linked { from: (7, 8), to: (11, port) }, Some(7));
            assert_eq!(meet.waiting, [(11, port)]);
            meet.gone(11);
            assert!(meet.waiting.is_empty());
        }
    }

    #[test]
    fn pulse_programs_on_the_filter_are_introduced_until_they_start() {
        let (mic, studio, teams, native) = (1, 2, 3, 4);
        let mut meet = Introductions::default();
        meet.pulse_node(teams);
        let mut link = |from, to| meet.linked(Linked { from, to }, Some(studio));
        link((studio, 20), (teams, 30));
        link((studio, 20), (teams, 30));
        link((studio, 20), (native, 40));
        link((mic, 10), (teams, 31));
        assert_eq!(meet.waiting, [(teams, 30)]);
        assert_eq!(meet.port, None);
        meet.started(teams);
        assert!(meet.waiting.is_empty());
        // WirePlumber links it again, for example after studio sound was off for a while.
        meet.linked(Linked { from: (studio, 20), to: (teams, 30) }, Some(studio));
        assert!(meet.waiting.is_empty());
        meet.output(5, 50);
        meet.gone(50);
        assert_eq!(meet.port, None);
    }
}
