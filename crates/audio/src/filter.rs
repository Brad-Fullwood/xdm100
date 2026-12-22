//! The studio sound that programs hear instead of the plain mic.
//!
//! WirePlumber puts this smart filter between the XDM-100 and every program that uses it, see
//! `docs/audio.md`. Both streams run in the same cycle of the mic, so it adds [`crate::studio::DELAY`]
//! and nothing else.
use crate::{dsp::SAMPLE_RATE, pipewire_backend::audio_format_pod, studio::StudioChain, voice_fx::VoiceFxProcessor};
use anyhow::{Context, Result};
use pipewire::{
    self as pw,
    properties::properties,
    spa::{pod::Pod, utils::Direction},
    stream::{StreamFlags, StreamListener, StreamRc},
};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};
use xdm100_core::{apps::STUDIO_NODE, mixer::Voice, studio::Studio};

/// Streams of this app that must hear the plain mic are in this group.
pub const LINK_GROUP: &str = "xdm100.unify";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct FilterSound {
    pub studio: Studio,
    pub voice: Voice,
}

impl FilterSound {
    /// Programs have to hear something else than the plain mic.
    pub fn is_active(&self) -> bool {
        self.studio.is_active() || self.voice.is_active()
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
    pub fn open(core: &pw::core::CoreRc, target: &str, sound: Arc<Mutex<FilterSound>>) -> Result<Self> {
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
            .process({
                let source = source.clone();
                let mut chain = StudioChain::default();
                let mut pedals = VoiceFxProcessor::new(SAMPLE_RATE);
                let mut now = FilterSound::default();
                let mut mono = Vec::with_capacity(MOST);
                let mut both = Vec::with_capacity(MOST);
                move |stream, _| {
                    // Never wait for the thread that changes it.
                    if let Ok(sound) = sound.try_lock()
                        && *sound != now
                    {
                        now.clone_from(&sound);
                    }
                    while let Some(mut buf) = stream.dequeue_buffer() {
                        let Some(data) = buf.datas_mut().first_mut() else { break };
                        let size = data.chunk().size() as usize;
                        let Some(slice) = data.data() else { break };
                        mono.clear();
                        let samples = slice[..size.min(slice.len())].as_chunks::<4>().0;
                        mono.extend(samples.iter().map(|b| f32::from_le_bytes(*b)));
                        chain.process(&mut mono, &now.studio);
                        if now.voice.is_active() {
                            both.clear();
                            both.extend(mono.iter().map(|s| [*s; 2]));
                            pedals.process(&mut both, &now.voice);
                            for (to, [l, r]) in mono.iter_mut().zip(&both) {
                                *to = ((l + r) / 2.0).clamp(-1.0, 1.0);
                            }
                        }
                        let mut ready = ready.lock().unwrap();
                        ready.extend(&mono);
                        let extra = ready.len().saturating_sub(MOST);
                        ready.drain(..extra);
                    }
                    let _ = source.trigger_process();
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
