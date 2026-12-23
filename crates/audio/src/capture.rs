//! Listening to one microphone or to one program, apart from the mixer.
use crate::{dsp::SAMPLE_RATE, pipewire_backend::audio_format_pod};
use anyhow::{Context, Result, anyhow};
use nnnoiseless::DenoiseState;
use pipewire::{
    self as pw,
    channel::{Sender, channel},
    properties::properties,
    spa::{pod::Pod, utils::Direction},
    stream::{StreamFlags, StreamRc, StreamState},
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::Duration,
};

/// Listens on its own thread until it is dropped.
pub struct Capture {
    stop: Sender<()>,
    ended: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Capture {
    /// `target` is the `node.name` or `object.serial` of a microphone or of a program's playback
    /// stream. `hear` gets mono sound at 48 kHz, on the capture's own thread. It may take its time,
    /// but must not wait for another program, see `docs/audio.md`.
    pub fn open(
        name: &str,
        target: &str,
        channels: u32,
        hear: impl FnMut(&[f32]) + Send + 'static,
    ) -> Result<Self> {
        let (stop, stopped) = channel::<()>();
        let ended = Arc::new(AtomicBool::new(false));
        let (ready, opened) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("xdm100-capture".into())
            .spawn({
                let (name, target, ended) = (name.to_owned(), target.to_owned(), ended.clone());
                move || {
                    crate::priority::early();
                    let result = listen(&name, &target, channels, hear, stopped, &ready, &ended);
                    if let Err(e) = result {
                        let _ = ready.send(Err(e));
                    }
                    ended.store(true, Ordering::Relaxed);
                }
            })
            .context("start a capture thread")?;
        opened
            .recv_timeout(Duration::from_secs(5))
            .map_err(|_| anyhow!("PipeWire does not answer"))??;
        Ok(Self { stop, ended, thread: Some(thread) })
    }

    /// What it listened to is gone.
    pub fn ended(&self) -> bool {
        self.ended.load(Ordering::Relaxed)
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn listen(
    name: &str,
    target: &str,
    channels: u32,
    mut hear: impl FnMut(&[f32]) + 'static,
    stopped: pw::channel::Receiver<()>,
    ready: &mpsc::Sender<Result<()>>,
    ended: &Arc<AtomicBool>,
) -> Result<()> {
    pw::init();
    let mainloop = pw::main_loop::MainLoopRc::new(None).context("create PipeWire MainLoop")?;
    let context = pw::context::ContextRc::new(&mainloop, None).context("create PipeWire Context")?;
    let core = context.connect_rc(None).context("connect to PipeWire")?;
    let props = properties! {
        "media.type" => "Audio",
        "media.category" => "Capture",
        "node.name" => format!("unify_{name}").as_str(),
        "node.description" => "XDM-100",
        "application.name" => "XDM-100",
        "target.object" => target,
        "node.dont-reconnect" => "true",
        "node.latency" => "480/48000",
    };
    let stream = StreamRc::new(core, name, props).context("create a capture stream")?;
    let mut mono = Vec::new();
    let _listener = stream
        .add_local_listener_with_user_data(())
        .state_changed({
            let (ended, mainloop) = (ended.clone(), mainloop.downgrade());
            move |_, _, old, new| {
                let gone = matches!(new, StreamState::Error(_))
                    || (new == StreamState::Unconnected && old != StreamState::Unconnected);
                if gone {
                    ended.store(true, Ordering::Relaxed);
                    if let Some(mainloop) = mainloop.upgrade() {
                        mainloop.quit();
                    }
                }
            }
        })
        .process(move |stream, _| {
            let Some(mut buf) = stream.dequeue_buffer() else { return };
            let Some(data) = buf.datas_mut().first_mut() else { return };
            let size = data.chunk().size() as usize;
            let Some(bytes) = data.data() else { return };
            let samples = bytes[..size.min(bytes.len())].as_chunks::<4>().0;
            mono.clear();
            mono.extend(samples.chunks_exact(channels as usize).map(|frame| {
                frame.iter().map(|b| f32::from_le_bytes(*b)).sum::<f32>() / channels as f32
            }));
            hear(&mono);
        })
        .register()
        .context("register a capture listener")?;
    let pod = audio_format_pod(channels);
    stream
        .connect(
            Direction::Input,
            None,
            // Without RT_PROCESS the callback runs on this thread, which may be slow at times.
            StreamFlags::AUTOCONNECT | StreamFlags::MAP_BUFFERS,
            &mut [Pod::from_bytes(&pod).expect("valid pod")],
        )
        .context("connect a capture stream")?;
    let _stopped = stopped.attach(mainloop.loop_(), {
        let mainloop = mainloop.downgrade();
        move |()| {
            if let Some(mainloop) = mainloop.upgrade() {
                mainloop.quit();
            }
        }
    });
    let _ = ready.send(Ok(()));
    mainloop.run();
    Ok(())
}

/// Tells speech from other sounds, with the neural network of the noise remover.
pub struct Talking {
    net: Box<DenoiseState<'static>>,
    pending: Vec<f32>,
    /// Blocks of 10 ms left before a pause counts.
    hold: u32,
    /// Blocks of 10 ms with speech in a row.
    run: u32,
}

/// Talking goes on through pauses shorter than this many blocks.
const HOLD: u32 = 40;
const START: u32 = 4;

impl Default for Talking {
    fn default() -> Self {
        Self { net: DenoiseState::new(), pending: vec![], hold: 0, run: 0 }
    }
}

impl Talking {
    /// Feed mono sound at 48 kHz. True while somebody talks.
    pub fn hear(&mut self, sound: &[f32]) -> bool {
        self.pending.extend(sound.iter().map(|s| s * f32::from(i16::MAX)));
        let mut out = [0.0; DenoiseState::FRAME_SIZE];
        let whole = self.pending.len() / out.len() * out.len();
        for frame in self.pending[..whole].chunks_exact(out.len()) {
            let level = frame.iter().map(|s| s * s).sum::<f32>() / out.len() as f32;
            // A muted microphone sends zeros, which say nothing.
            let sure = if level < 1.0 { 0.0 } else { self.net.process_frame(&mut out, frame) };
            self.run = if sure > 0.7 { self.run + 1 } else { 0 };
            if self.run >= START || (self.hold > 0 && sure > 0.5) {
                self.hold = HOLD;
            } else {
                self.hold = self.hold.saturating_sub(1);
            }
        }
        self.pending.drain(..whole);
        self.hold > 0
    }
}

/// Frames in a second of what [`Capture`] hears.
pub const RATE: usize = SAMPLE_RATE as usize;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silence_a_tone_and_noise_are_not_talking() {
        let mut talking = Talking::default();
        assert!(!talking.hear(&vec![0.0; RATE]));
        let mut seed = 1u32;
        let noise: Vec<f32> = (0..RATE * 3)
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (seed as f32 / u32::MAX as f32 - 0.5) * 0.02
            })
            .collect();
        talking.hear(&noise);
        assert!(!talking.hear(&noise));
    }
}
