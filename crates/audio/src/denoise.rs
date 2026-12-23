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

fn network() -> anyhow::Result<DfTract> {
    // With the usual thresholds it skips parts of the network for sound that it takes for noise, and that
    // takes 6 dB off soft words. These let every block through all of it, and then it is 0.6 dB.
    DfTract::new(DfParams::default(), &RuntimeParams::default().with_thresholds(-60.0, 60.0, 60.0))
}

fn clean(network: &mut DfTract, block: &Block) -> anyhow::Result<Block> {
    let noisy = ArrayView2::from_shape((1, BLOCK), block)?;
    let mut out = Array2::zeros((1, BLOCK));
    network.process(noisy, out.view_mut())?;
    let mut answer = [0.0; BLOCK];
    answer.iter_mut().zip(&out).for_each(|(to, s)| *to = *s);
    Ok(answer)
}

/// Sound that is there already is cut into this many parts, each with a network of its own, as somebody waits for it.
const PARTS: usize = 4;
/// Blocks that a network hears before its part, to know the voice and the noise.
const BEFORE: usize = 150;

/// The answer to each block of `sound`.
fn answers(sound: &[f32]) -> anyhow::Result<Vec<Block>> {
    let blocks = sound.as_chunks::<BLOCK>().0;
    let part = blocks.len().div_ceil(PARTS).max(2 * BEFORE);
    thread::scope(|scope| {
        let work: Vec<_> = (0..blocks.len())
            .step_by(part)
            .map(|start| {
                scope.spawn(move || {
                    let mut network = network()?;
                    for block in &blocks[start.saturating_sub(BEFORE)..start] {
                        clean(&mut network, block)?;
                    }
                    blocks[start..(start + part).min(blocks.len())].iter().map(|b| clean(&mut network, b)).collect()
                })
            })
            .collect();
        let mut all = vec![];
        for part in work {
            let part: anyhow::Result<Vec<Block>> = part.join().expect("the noise remover");
            all.extend(part?);
        }
        Ok(all)
    })
}

pub struct Denoiser {
    /// The answers, for sound that was there already.
    ready: Vec<Block>,
    to: SyncSender<Numbered>,
    from: Receiver<Numbered>,
    /// An answer that came early.
    early: Option<Numbered>,
    sent: usize,
    /// The thread has ended, or never got the network.
    gone: bool,
}

impl Denoiser {
    /// For all of `sound`, which then has to be processed from its start.
    pub fn of(sound: &[f32]) -> Self {
        let ready = answers(sound).unwrap_or_else(|e| {
            eprintln!("no noise removal: {e:#}");
            vec![]
        });
        let ((to, _), (_, from)) = (sync_channel(0), sync_channel(0));
        Self { gone: ready.is_empty(), ready, to, from, early: None, sent: 0 }
    }

    /// For live sound. A block that is late is left out, because the sound cannot wait for it.
    pub fn live() -> Self {
        let (to, input) = sync_channel::<Numbered>(WAITING);
        let (output, from) = sync_channel::<Numbered>(WAITING);
        let work = move || {
            priority::first();
            let mut network = match network() {
                Ok(network) => network,
                Err(e) => return eprintln!("no noise removal: {e:#}"),
            };
            while let Ok((number, block)) = input.recv() {
                match clean(&mut network, &block) {
                    Ok(answer) if output.send((number, answer)).is_ok() => {}
                    Ok(_) => return,
                    Err(e) => return eprintln!("noise removal stopped: {e:#}"),
                }
            }
        };
        let gone = thread::Builder::new().name("xdm100-denoise".into()).spawn(work).is_err();
        Self { ready: vec![], to, from, early: None, sent: 0, gone }
    }

    /// What was heard [`DELAY`] ago without its noise, or nothing when it is not there in time.
    pub fn process(&mut self, block: &Block) -> Option<Block> {
        if self.gone {
            return None;
        }
        self.sent += 1;
        if !self.ready.is_empty() {
            return self.ready.get(self.sent.checked_sub(LATE + 1)?).copied();
        }
        self.gone = matches!(self.to.try_send((self.sent, *block)), Err(TrySendError::Disconnected(_)));
        let wanted = self.sent.checked_sub(LATE).filter(|n| *n > 0)?;
        loop {
            let next = match self.early.take() {
                Some(early) => Ok(early),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "needs a recording"]
    fn parts_on_a_recording() {
        let bytes = std::fs::read(std::env::var("TAKE").unwrap()).unwrap();
        let sound: Vec<f32> = bytes.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).take(48_000 * 16).collect();
        let start = std::time::Instant::now();
        let mut one = network().unwrap();
        println!("network {:?}", start.elapsed());
        let start = std::time::Instant::now();
        let parts = answers(&sound).unwrap();
        println!("parts {:?}", start.elapsed());
        let start = std::time::Instant::now();
        let whole: Vec<Block> = sound.as_chunks::<BLOCK>().0.iter().map(|b| clean(&mut one, b).unwrap()).collect();
        println!("whole {:?}", start.elapsed());
        let db = |x: f32| 10.0 * (x + 1e-12).log10();
        for (n, (a, b)) in whole.chunks(50).zip(parts.chunks(50)).enumerate() {
            let (a, b) = (a.concat(), b.concat());
            let p = |x: &[f32]| x.iter().map(|s| s * s).sum::<f32>() / x.len() as f32;
            let d: Vec<f32> = a.iter().zip(&b).map(|(a, b)| a - b).collect();
            // The difference was 45 dB below the voice or better on 23 December 2026.
            println!("{:4.1} s whole {:5.0} parts {:5.0} difference {:5.0}", n as f32 / 2.0, db(p(&a)), db(p(&b)), db(p(&d)));
        }
    }

    #[test]
    fn sound_in_parts_has_an_answer_to_every_block() {
        let mut seed = 1u32;
        let hiss: Vec<f32> = (0..BLOCK * 900)
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (seed as f32 / u32::MAX as f32 - 0.5) * 0.02
            })
            .collect();
        let parts = answers(&hiss).unwrap();
        assert_eq!(parts.len(), 900);
        // The first part is the same, and the others know what noise is when they start.
        let mut one = network().unwrap();
        for (block, answer) in hiss.as_chunks::<BLOCK>().0.iter().zip(&parts).take(200) {
            assert_eq!(clean(&mut one, block).unwrap(), *answer);
        }
        let power = |s: &[f32]| s.iter().map(|s| s * s).sum::<f32>();
        assert!(power(parts[300..].as_flattened()) < power(&hiss[300 * BLOCK..]) / 100.0);
    }
}
