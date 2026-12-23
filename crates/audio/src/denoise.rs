//! Takes fans, keys and the street out of a voice with DeepFilterNet 3.
//!
//! RNNoise was used first. It leaves 15 dB more of a keyboard between words, and it cuts more of soft speech. It is
//! still what tells speech from other sounds, see `studio.rs`.
//!
//! The network needs 2 ms for each 10 ms of sound, up to 10 ms on a very busy laptop, and allocates while it works.
//! That is too much for PipeWire's real-time thread, so it runs on one of its own that may be two blocks late.
use crate::{dsp::SAMPLE_RATE, priority};
use df::tract::{DfParams, DfTract, RuntimeParams};
use ndarray::{Array2, ArrayView2};
use std::{
    sync::mpsc::{Receiver, SyncSender, TryRecvError, TrySendError, sync_channel},
    thread,
};

pub const BLOCK: usize = SAMPLE_RATE as usize / 100;
/// How many blocks later an answer is used than it is asked for.
const LATE: usize = 2;
/// The network looks 20 ms ahead and works on windows of 20 ms.
pub const DELAY: usize = (3 + LATE) * BLOCK;
/// Blocks on their way in one direction.
const WAITING: usize = 8;

type Block = [f32; BLOCK];
/// With its number, because a block that has to be left out must not move the ones after it.
type Numbered = (usize, Block);

pub struct Denoiser {
    to: SyncSender<Numbered>,
    from: Receiver<Numbered>,
    /// An answer that came early.
    early: Option<Numbered>,
    /// Wait for each answer, for sound that is not live.
    waits: bool,
    sent: usize,
    /// The thread has ended, or never got the network.
    gone: bool,
}

impl Denoiser {
    /// `live`: a late block is left out, because the sound cannot wait for it.
    pub fn new(live: bool) -> Self {
        let (to, input) = sync_channel::<Numbered>(WAITING);
        let (output, from) = sync_channel::<Numbered>(WAITING);
        let work = move || {
            if live {
                priority::first();
            }
            // With the usual thresholds it skips parts of the network for sound that it takes for noise, and that
            // takes 6 dB off soft words. These let every block through all of it, and then it is 0.6 dB.
            let always = RuntimeParams::default().with_thresholds(-60.0, 60.0, 60.0);
            let mut network = match DfTract::new(DfParams::default(), &always) {
                Ok(network) => network,
                Err(e) => return eprintln!("no noise removal: {e:#}"),
            };
            let mut clean = Array2::zeros((1, BLOCK));
            while let Ok((number, block)) = input.recv() {
                let noisy = ArrayView2::from_shape((1, BLOCK), &block).expect("one block");
                if let Err(e) = network.process(noisy, clean.view_mut()) {
                    return eprintln!("noise removal stopped: {e:#}");
                }
                let mut answer = [0.0; BLOCK];
                answer.iter_mut().zip(&clean).for_each(|(to, s)| *to = *s);
                if output.send((number, answer)).is_err() {
                    return;
                }
            }
        };
        let gone = thread::Builder::new().name("xdm100-denoise".into()).spawn(work).is_err();
        Self { to, from, early: None, waits: !live, sent: 0, gone }
    }

    /// What was heard [`DELAY`] ago without its noise, or nothing when it is not there in time.
    pub fn process(&mut self, block: &Block) -> Option<Block> {
        if self.gone {
            return None;
        }
        self.sent += 1;
        let asked = (self.sent, *block);
        self.gone = if self.waits {
            self.to.send(asked).is_err()
        } else {
            matches!(self.to.try_send(asked), Err(TrySendError::Disconnected(_)))
        };
        let wanted = self.sent.checked_sub(LATE).filter(|n| *n > 0)?;
        loop {
            let next = match self.early.take() {
                Some(early) => Ok(early),
                None if self.waits => self.from.recv().map_err(|_| TryRecvError::Disconnected),
                None => self.from.try_recv(),
            };
            match next {
                Ok((number, _)) if number < wanted => {}
                Ok((number, block)) if number == wanted => return Some(block),
                Ok(early) => {
                    self.early = Some(early);
                    return None;
                }
                Err(problem) => {
                    self.gone |= problem == TryRecvError::Disconnected;
                    return None;
                }
            }
        }
    }
}
