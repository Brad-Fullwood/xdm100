//! The studio sound that programs hear instead of the plain mic.
//!
//! WirePlumber puts this smart filter between the XDM-100 and every program that uses it, see
//! `docs/audio.md`. Both streams run in the same cycle of the mic, so it adds [`crate::studio::DELAY`]
//! and nothing else.
use crate::{dsp::SAMPLE_RATE, keeping::{Kept, Watch}, pipewire_backend::audio_format_pod, studio::StudioChain, voice_fx::VoiceFxProcessor};
use anyhow::{Context, Result};
use pipewire::{
    self as pw,
    properties::properties,
    spa::{pod::Pod, utils::Direction},
    stream::{StreamFlags, StreamListener, StreamRc},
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
    _capture: StreamRc,
    _speaks: StreamListener<()>,
    _source: StreamRc,
    /// `node.name` of the mic.
    pub target: String,
}

/// More than this can only pile up when the program side has stopped.
const MOST: usize = 8192;

impl StudioFilter {
    pub fn open(core: &pw::core::CoreRc, target: &str, sound: Arc<Mutex<FilterSound>>, kept: Arc<Kept>) -> Result<Self> {
        let ready = Arc::new(Mutex::new(VecDeque::<f32>::with_capacity(MOST)));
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
                move |stream, _| {
                    let Some(mut buf) = stream.dequeue_buffer() else { return };
                    let requested = buf.requested() as usize;
                    let Some(data) = buf.datas_mut().first_mut() else { return };
                    let mut ready = ready.lock().unwrap();
                    let count = if requested == 0 { ready.len() } else { requested };
                    let Some(slice) = data.data() else { return };
                    let samples = slice.as_chunks_mut::<4>().0;
                    let count = count.min(samples.len());
                    for to in &mut samples[..count] {
                        *to = ready.pop_front().unwrap_or_default().to_le_bytes();
                    }
                    let chunk = data.chunk_mut();
                    *chunk.offset_mut() = 0;
                    *chunk.stride_mut() = 4;
                    *chunk.size_mut() = (count * 4) as u32;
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
                "node.dont-reconnect" => "true",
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
                let mut chain = StudioChain::prepared();
                let mut pedals = VoiceFxProcessor::new(SAMPLE_RATE);
                let mut now = FilterSound::default();
                let mut watch = Watch::default();
                let mut mono = Vec::with_capacity(MOST);
                let mut both = Vec::with_capacity(MOST);
                move |stream, _| {
                    // Never wait for the thread that changes it.
                    if let Ok(sound) = sound.try_lock()
                        && *sound != now
                    {
                        now.clone_from(&sound);
                    }
                    let (late, mut heard) = (chain.late, 0);
                    while let Some(mut buf) = stream.dequeue_buffer() {
                        let Some(data) = buf.datas_mut().first_mut() else { break };
                        let size = data.chunk().size() as usize;
                        let Some(slice) = data.data() else { break };
                        mono.clear();
                        let samples = slice[..size.min(slice.len())].as_chunks::<4>().0;
                        mono.extend(samples.iter().map(|b| f32::from_le_bytes(*b)));
                        heard += mono.len() as u64;
                        chain.process(&mut mono, &now.studio);
                        if now.voice.is_active() {
                            both.clear();
                            both.extend(mono.iter().map(|s| [*s; 2]));
                            pedals.process(&mut both, &now.voice);
                            for (to, [l, r]) in mono.iter_mut().zip(&both) {
                                *to = ((l + r) / 2.0).clamp(-1.0, 1.0);
                            }
                        }
                        if now.silent {
                            mono.fill(0.0);
                        }
                        let mut ready = ready.lock().unwrap();
                        ready.extend(&mono);
                        let extra = ready.len().saturating_sub(MOST);
                        ready.drain(..extra);
                    }
                    let _ = source.trigger_process();
                    if paused.swap(false, Relaxed) {
                        watch.pause();
                    }
                    if let Ok(time) = stream.time() {
                        let rate = time.rate();
                        let clock = time.ticks() as u128 * SAMPLE_RATE as u128 * rate.num as u128 / rate.denom.max(1) as u128;
                        watch.cycle(clock as u64, heard, chain.late > late, Instant::now(), &kept);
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
            _capture: capture,
            _speaks: speaks,
            _source: source,
            target: target.to_owned(),
        })
    }
}

/// Lets programs that use the PulseAudio interface, such as Teams and browsers, start on the filter.
///
/// pipewire-pulse only tells such a program that its recording has started once it is linked to a
/// class it knows (`pw_manager_object_is_recordable`). It does not know `Audio/Source/Internal`, so
/// the program waits for five seconds and gives up. The classes it knows would put a second
/// microphone in every list of devices. So each of these programs is linked to the mic as well until
/// it has started, usually for a few hundredths of a second. That also makes the program see the mic
/// itself as its source.
#[derive(Default)]
pub struct Introductions {
    /// Recordings that pipewire-pulse made and that have not started yet.
    pulse: HashSet<u32>,
    /// The mic's node and port.
    mic: Option<(u32, u32)>,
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
        self.mic.take_if(|(node, _)| *node == id);
    }

    /// `mic` and `studio` are the ids of those nodes.
    pub fn linked(&mut self, link: Linked, mic: Option<u32>, studio: Option<u32>) {
        if Some(link.from.0) == mic {
            self.mic = Some(link.from);
        } else if Some(link.from.0) == studio && self.pulse.contains(&link.to.0) && !self.waiting.contains(&link.to) {
            self.waiting.push(link.to);
        }
    }

    pub fn tick(&mut self, core: &pw::core::CoreRc, now: Instant) {
        self.links.retain(|(_, since, _)| now.duration_since(*since) < LONGEST);
        let Some((mic, port)) = self.mic else { return };
        for (node, input) in self.waiting.drain(..) {
            let made = core.create_object::<pw::link::Link>(
                "link-factory",
                &properties! {
                    "link.output.node" => mic.to_string(),
                    "link.output.port" => port.to_string(),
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

    #[test]
    fn pulse_programs_on_the_filter_are_introduced_until_they_start() {
        let (mic, studio, teams, native) = (1, 2, 3, 4);
        let mut meet = Introductions::default();
        meet.pulse_node(teams);
        let mut link = |from, to| meet.linked(Linked { from, to }, Some(mic), Some(studio));
        link((studio, 20), (teams, 30));
        link((studio, 20), (teams, 30));
        link((studio, 20), (native, 40));
        link((mic, 10), (teams, 31));
        assert_eq!(meet.waiting, [(teams, 30)]);
        assert_eq!(meet.mic, Some((mic, 10)));
        meet.started(teams);
        assert!(meet.waiting.is_empty());
        // WirePlumber links it again, for example after studio sound was off for a while.
        meet.linked(Linked { from: (studio, 20), to: (teams, 30) }, Some(mic), Some(studio));
        assert!(meet.waiting.is_empty());
        meet.gone(mic);
        assert_eq!(meet.mic, None);
    }
}
