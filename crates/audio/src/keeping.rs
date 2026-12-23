//! Whether this computer keeps up with the sound that programs hear.
//!
//! PipeWire counts missed deadlines per node, but only shows them to its profiler, for the whole
//! graph. So this compares the clock of the stream with the sound that arrived.
use std::{
    sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use xdm100_core::ipc::KeepingUp;

use crate::dsp::SAMPLE_RATE;

/// Written by PipeWire's real-time thread, so without a lock.
#[derive(Default)]
pub struct Kept {
    frames: AtomicU64,
    breaks: AtomicU32,
    noisy: AtomicU32,
    last: AtomicU64,
}

impl Kept {
    pub fn read(&self) -> KeepingUp {
        KeepingUp {
            minutes: (self.frames.load(Relaxed) / (SAMPLE_RATE as u64 * 60)) as u32,
            breaks: self.breaks.load(Relaxed),
            noisy: self.noisy.load(Relaxed),
            last: Some(self.last.load(Relaxed)).filter(|at| *at > 0),
        }
    }
}

/// What is wrong within this time after something else belongs to the same moment.
const MOMENT: Duration = Duration::from_secs(1);
/// Frames that rounding between two sample rates can add.
const ROUNDING: u64 = 4;

#[derive(Default)]
pub struct Watch {
    /// Where the clock was in the last cycle, and the frames that came with it.
    before: Option<(u64, u64)>,
    broke: Option<Instant>,
    was_noisy: Option<Instant>,
}

impl Watch {
    /// The stream stopped, so the next sound does not follow the last.
    pub fn pause(&mut self) {
        self.before = None;
    }

    /// `clock` is the start of this sound in frames, `noisy` that the noise remover was late.
    pub fn cycle(&mut self, clock: u64, frames: u64, noisy: bool, now: Instant, kept: &Kept) {
        if frames == 0 {
            return;
        }
        kept.frames.fetch_add(frames, Relaxed);
        // The clock counts the length of the last cycle or of this one, by the driver.
        let missing = self.before.is_some_and(|(before, had)| {
            let step = clock.saturating_sub(before);
            step > had.max(frames) + ROUNDING && step < SAMPLE_RATE as u64
        });
        self.before = Some((clock, frames));
        for (wrong, last, count) in [(missing, &mut self.broke, &kept.breaks), (noisy, &mut self.was_noisy, &kept.noisy)] {
            if !wrong {
                continue;
            }
            if last.replace(now).is_none_or(|last| now.duration_since(last) > MOMENT) {
                count.fetch_add(1, Relaxed);
                kept.last.store(SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs(), Relaxed);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_sound_that_never_came_is_a_break() {
        let (kept, mut watch, start) = (Kept::default(), Watch::default(), Instant::now());
        let mut at = |ms, clock, frames, noisy| {
            watch.cycle(clock, frames, noisy, start + Duration::from_millis(ms), &kept);
            (kept.breaks.load(Relaxed), kept.noisy.load(Relaxed))
        };
        assert_eq!(at(0, 1000, 256, false), (0, 0));
        assert_eq!(at(5, 1256, 256, false), (0, 0));
        // Cycles become longer and shorter again.
        assert_eq!(at(10, 1512, 1024, false), (0, 0));
        assert_eq!(at(31, 2536, 256, false), (0, 0));
        // Nothing to read once, and twice as much after it.
        assert_eq!(at(36, 2792, 0, false), (0, 0));
        assert_eq!(at(41, 3048, 512, false), (0, 0));
        // A cycle is missing, and soon after it another.
        assert_eq!(at(60, 4072, 256, false), (1, 0));
        assert_eq!(at(70, 4584, 256, false), (1, 0));
        assert_eq!(at(1500, 5096, 256, false), (2, 0));
        assert_eq!(at(1505, 5352, 256, true), (2, 1));
        // It slept.
        assert_eq!(at(9000, 400_000, 256, false), (2, 1));
        // Another clock.
        assert_eq!(at(9005, 10, 256, false), (2, 1));
        assert!(kept.read().last.is_some());
    }
}
