//! The buffer between a PipeWire stream and the mixing timer.
//!
//! The two run on different clocks, a sound card's and the computer's, so one is slightly faster.
//! Each second the ring looks at how full it ran and makes the blocks of the next second one frame
//! longer or shorter, which keeps it from running empty or growing.
use std::collections::VecDeque;

pub type Frame = [f32; 2];

/// Frames kept at most, 85 ms.
const MAX: usize = 4096;
/// Frames to collect before reading starts, so that the first uneven deliveries do not make gaps.
const PRIME: usize = 768;
/// The emptiest moment of a second should be between these. The lower one is more than a mixing
/// block, because clocks that drift past each other make a delivery miss its block now and then.
const LOW: usize = 320;
const HIGH: usize = 900;
/// Mixing blocks in a second.
const WINDOW: u32 = 188;

#[derive(Default)]
pub struct Ring {
    frames: VecDeque<Frame>,
    primed: bool,
    /// The fewest frames left after a read in this window.
    low: Option<usize>,
    blocks: u32,
    /// Frames to add to or take from each mixing block.
    trim: isize,
}

impl Ring {
    /// Store frames as they are. When the ring is full the oldest go.
    pub fn push(&mut self, frames: impl IntoIterator<Item = Frame>) {
        self.frames.extend(frames);
        let extra = self.frames.len().saturating_sub(MAX);
        self.frames.drain(..extra);
    }

    /// Fill `out` as it is, with silence for what is missing.
    pub fn pull(&mut self, out: &mut [Frame]) {
        if !self.primed && self.frames.len() < PRIME.max(out.len()) {
            out.fill([0.0; 2]);
            return;
        }
        self.primed = self.frames.len() >= out.len();
        let have = out.len().min(self.frames.len());
        for (to, from) in out.iter_mut().zip(self.frames.drain(..have)) {
            *to = from;
        }
        out[have..].fill([0.0; 2]);
        self.note();
    }

    /// The mixer reads one block of a recording stream.
    pub fn pull_block(&mut self, out: &mut [Frame]) {
        self.next_block();
        let want = out.len().saturating_add_signed(self.trim);
        if want == out.len() || self.frames.len() < want || !self.primed {
            return self.pull(out);
        }
        let block: Vec<Frame> = self.frames.drain(..want).collect();
        stretch(&block, out);
        self.note();
    }

    /// The mixer writes one block of a playback stream.
    pub fn push_block(&mut self, block: &[Frame]) {
        self.next_block();
        if self.trim == 0 {
            return self.push(block.iter().copied());
        }
        // A ring that runs too full gets shorter blocks, so the sign is the other way round.
        let mut out = vec![[0.0; 2]; block.len().saturating_add_signed(-self.trim)];
        stretch(block, &mut out);
        self.push(out);
    }

    fn note(&mut self) {
        let left = self.frames.len();
        self.low = Some(self.low.map_or(left, |low| low.min(left)));
    }

    fn next_block(&mut self) {
        self.blocks += 1;
        if self.blocks < WINDOW {
            return;
        }
        self.blocks = 0;
        self.trim = match self.low.take() {
            Some(low) if low < LOW => -1,
            Some(low) if low > HIGH => 1,
            _ => 0,
        };
    }
}

/// Fit `from` into `to` by reading between the samples. The first and last frames stay the same.
fn stretch(from: &[Frame], to: &mut [Frame]) {
    let step = (from.len() - 1) as f32 / (to.len() - 1).max(1) as f32;
    for (i, out) in to.iter_mut().enumerate() {
        let at = i as f32 * step;
        let left = (at as usize).min(from.len() - 1);
        let right = (left + 1).min(from.len() - 1);
        let part = at - left as f32;
        *out = std::array::from_fn(|c| from[left][c] * (1.0 - part) + from[right][c] * part);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BLOCK: usize = 256;

    /// Run for `seconds` with the sound card `ppm` faster than the mixer, delivering or taking
    /// `quantum` frames at a time. Returns what came out.
    fn run(seconds: usize, ppm: f64, quantum: usize, record: bool) -> Vec<Frame> {
        let mut ring = Ring::default();
        let tone = |i: usize| {
            let s = ((i as f64 * 0.05).sin() * 0.5 + 0.6) as f32;
            [s, s]
        };
        let (mut card, mut made, mut out) = (0.0, 0usize, Vec::new());
        for _ in 0..seconds * 48_000 / BLOCK {
            card += BLOCK as f64 * (1.0 + ppm / 1e6);
            let mut block = [[0.0; 2]; BLOCK];
            if !record {
                ring.push_block(&std::array::from_fn::<Frame, BLOCK, _>(|i| tone(made + i)));
                made += BLOCK;
            }
            while card >= quantum as f64 {
                card -= quantum as f64;
                if record {
                    ring.push((0..quantum).map(|i| tone(made + i)));
                    made += quantum;
                } else {
                    let mut taken = vec![[0.0; 2]; quantum];
                    ring.pull(&mut taken);
                    out.extend(taken);
                }
            }
            if record {
                ring.pull_block(&mut block);
                out.extend(block);
            }
        }
        assert!(ring.frames.len() < 2048, "{} frames behind", ring.frames.len());
        out
    }

    #[test]
    fn clocks_that_differ_leave_no_gaps_or_jumps() {
        for record in [true, false] {
            for ppm in [-300.0, -50.0, 0.0, 50.0, 300.0] {
                for quantum in [256, 480, 1024] {
                    let out = run(120, ppm, quantum, record);
                    // The first seconds may find the right amount to hold.
                    let settled = &out[5 * 48_000..];
                    let jump = settled
                        .windows(2)
                        .map(|w| (w[1][0] - w[0][0]).abs())
                        .fold(0.0, f32::max);
                    assert!(jump < 0.03, "record {record}, {ppm} ppm, {quantum} frames: {jump}");
                }
            }
        }
    }

    #[test]
    fn stretching_keeps_the_ends() {
        let from: Vec<Frame> = (0..257).map(|i| [i as f32, -(i as f32)]).collect();
        let mut to = vec![[0.0; 2]; 256];
        stretch(&from, &mut to);
        assert_eq!((to[0], to[255]), ([0.0, -0.0], [256.0, -256.0]));
    }
}
