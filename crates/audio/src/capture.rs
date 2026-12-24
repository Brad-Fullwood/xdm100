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
        mpsc::{self, SyncSender, sync_channel},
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
    /// stream. `hear` gets mono sound at 48 kHz, on a thread of its own, and may take its time.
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

/// Sound on its way from PipeWire's real-time thread to the thread that hears it.
struct Piece {
    sound: [f32; Piece::LONGEST],
    len: usize,
}

impl Piece {
    const LONGEST: usize = 512;
    /// How many wait at most, about two seconds. A busy computer can hold up an ordinary thread for a good part of one.
    const WAITING: usize = 2 * RATE / 480;
}

/// Passes sound on without memory or waiting, because PipeWire waits for the caller.
struct Outlet(SyncSender<Piece>);

impl Outlet {
    /// The other end calls `hear` until the outlet is dropped.
    fn new(mut hear: impl FnMut(&[f32]) + Send + 'static) -> Result<(Self, JoinHandle<()>)> {
        let (to, from) = sync_channel::<Piece>(Piece::WAITING);
        let thread = thread::Builder::new()
            .name("xdm100-hearing".into())
            .spawn(move || {
                crate::priority::early();
                from.iter().for_each(|piece| hear(&piece.sound[..piece.len]));
            })
            .context("start a hearing thread")?;
        Ok((Self(to), thread))
    }

    fn pass(&self, sound: impl Iterator<Item = f32>) {
        let mut piece = Piece { sound: [0.0; Piece::LONGEST], len: 0 };
        for sample in sound {
            piece.sound[piece.len] = sample;
            piece.len += 1;
            if piece.len == Piece::LONGEST {
                let full = std::mem::replace(&mut piece, Piece { sound: [0.0; Piece::LONGEST], len: 0 });
                // Full only when nobody has listened for two seconds.
                let _ = self.0.try_send(full);
            }
        }
        if piece.len > 0 {
            let _ = self.0.try_send(piece);
        }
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
    hear: impl FnMut(&[f32]) + Send + 'static,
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
    let (outlet, hearing) = Outlet::new(hear)?;
    let listener = stream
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
            outlet.pass(samples.chunks_exact(channels as usize).map(|frame| {
                frame.iter().map(|b| f32::from_le_bytes(*b)).sum::<f32>() / channels as f32
            }));
        })
        .register()
        .context("register a capture listener")?;
    let pod = audio_format_pod(channels);
    stream
        .connect(
            Direction::Input,
            None,
            // Without RT_PROCESS the whole node runs on this thread, and each time that wakes late on a busy computer
            // 10 ms of sound is lost.
            StreamFlags::AUTOCONNECT | StreamFlags::MAP_BUFFERS | StreamFlags::RT_PROCESS,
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
    // The real-time thread is done with the outlet once the stream is disconnected. Then the outlet goes, and the other
    // thread ends once it has heard what was on its way.
    let _ = stream.disconnect();
    drop(listener);
    let _ = hearing.join();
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
    fn a_thread_that_wakes_late_still_hears_everything_in_order() {
        let (to, from) = mpsc::channel();
        let mut late = true;
        let (outlet, hearing) = Outlet::new(move |sound| {
            if std::mem::take(&mut late) {
                thread::sleep(Duration::from_millis(300));
            }
            to.send(sound.to_vec()).unwrap();
        })
        .unwrap();
        let said: Vec<f32> = (0..RATE).map(|i| i as f32).collect();
        // Longer than a piece, as some programs deliver it.
        for part in said.chunks(1200) {
            outlet.pass(part.iter().copied());
        }
        drop(outlet);
        hearing.join().unwrap();
        assert!(from.iter().flatten().eq(said));
    }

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
