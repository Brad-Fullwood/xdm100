//! Hears who talks, in slots of a tenth of a second.
use anyhow::Result;
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};
use xdm100_audio::capture::{Capture, RATE, Talking};
use xdm100_core::calls::SLOT;

/// Frames in a slot.
pub const FRAMES: usize = (RATE as f64 * SLOT) as usize;

/// What was heard in one slot.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Slot {
    pub talking: bool,
    /// dB below full scale.
    pub level: f32,
    pub peak: f32,
}

pub const SILENCE: Slot = Slot { talking: false, level: -120.0, peak: 0.0 };

impl Slot {
    /// Two sounds of the same person or side.
    pub fn with(self, other: Self) -> Self {
        Self {
            talking: self.talking || other.talking,
            level: self.level.max(other.level),
            peak: self.peak.max(other.peak),
        }
    }
}

struct Heard {
    talking: bool,
    square: f32,
    count: usize,
    peak: f32,
    at: Instant,
    /// The sound itself, while notes are taken.
    kept: Option<Queue>,
}

/// Listens to one microphone or program.
pub struct Ear {
    pub target: String,
    capture: Capture,
    heard: Arc<Mutex<Heard>>,
}

impl Ear {
    /// `target` is the serial of a node.
    pub fn open(target: &str, channels: u32) -> Result<Self> {
        let heard = Arc::new(Mutex::new(Heard {
            talking: false,
            square: 0.0,
            count: 0,
            peak: 0.0,
            at: Instant::now(),
            kept: None,
        }));
        let mut talking = Talking::default();
        let capture = Capture::open("call", target, channels, {
            let heard = heard.clone();
            move |sound| {
                let talks = talking.hear(sound);
                let mut heard = heard.lock().unwrap_or_else(PoisonError::into_inner);
                heard.talking = talks;
                heard.square += sound.iter().map(|s| s * s).sum::<f32>();
                heard.count += sound.len();
                heard.peak = sound.iter().fold(heard.peak, |peak, s| peak.max(s.abs()));
                heard.at = Instant::now();
                if let Some(kept) = &mut heard.kept {
                    kept.push(sound);
                }
            }
        })?;
        Ok(Self { target: target.into(), capture, heard })
    }

    pub fn ended(&self) -> bool {
        self.capture.ended()
    }

    /// What came in since the last time, and its sound when `keep` was on then too.
    pub fn slot(&self, keep: bool) -> (Slot, Vec<f32>) {
        let mut heard = self.heard.lock().unwrap_or_else(PoisonError::into_inner);
        let quiet = heard.at.elapsed() > Duration::from_millis(200);
        let slot = Slot {
            // A program that pauses sends nothing at all.
            talking: heard.talking && !quiet,
            level: 10.0 * (heard.square / heard.count.max(1) as f32).max(1e-12).log10(),
            peak: heard.peak,
        };
        (heard.square, heard.count, heard.peak) = (0.0, 0, 0.0);
        let sound = match (&mut heard.kept, keep) {
            (Some(kept), true) => kept.pull(FRAMES, quiet),
            (kept, _) => {
                *kept = keep.then(Queue::default);
                vec![]
            }
        };
        (slot, sound)
    }
}

/// Evens out sound that arrives in its own time. The clocks of two devices differ a little, so it
/// waits for some sound to build up, and drops some when there is too much.
#[derive(Default)]
struct Queue {
    sound: VecDeque<f32>,
    flowing: bool,
}

impl Queue {
    const CUSHION: usize = 2 * FRAMES;
    const MOST: usize = 5 * FRAMES;

    fn push(&mut self, sound: &[f32]) {
        self.sound.extend(sound);
        if self.sound.len() > Self::MOST {
            self.sound.drain(..self.sound.len() - Self::CUSHION);
        }
    }

    /// Only samples received. The caller pads both sides to a full slot, so it
    /// can tell an absent source from a source that recorded silence.
    fn pull(&mut self, count: usize, last: bool) -> Vec<f32> {
        self.flowing |= last || self.sound.len() >= Self::CUSHION;
        let mut out = Vec::with_capacity(count);
        if self.flowing {
            out.extend(self.sound.drain(..count.min(self.sound.len())));
            self.flowing = out.len() == count;
        }
        out
    }
}

/// [`Talking`] goes on for 0.4 seconds after the last word. This takes most of it off again, by
/// being half a second late. The rest makes up for the soft start and end that it does not notice.
#[derive(Default)]
pub struct Unhold {
    slots: VecDeque<Slot>,
}

impl Unhold {
    const LATE: usize = 4;
    const CUT: usize = 2;

    pub fn add(&mut self, slot: Slot) -> Option<Slot> {
        if !slot.talking && self.slots.back().is_some_and(|s| s.talking) {
            self.slots.iter_mut().rev().take(Self::CUT).for_each(|s| s.talking = false);
        }
        self.slots.push_back(slot);
        (self.slots.len() > Self::LATE).then(|| self.slots.pop_front()).flatten()
    }
}

/// Tells you from their voices coming out of your loudspeakers.
pub struct Echo {
    /// How loud you are when you talk, in dB. `None` until you have talked while they did not.
    pub usual: Option<f32>,
    /// Slots since they last talked.
    their_pause: u32,
    recent: VecDeque<f32>,
}

impl Echo {
    pub fn new(usual: Option<f32>) -> Self {
        Self { usual, their_pause: u32::MAX, recent: VecDeque::new() }
    }

    /// Whether it is you who talks into the microphone.
    pub fn is_you(&mut self, mic: Slot, them: bool) -> bool {
        self.their_pause = if them { 0 } else { self.their_pause.saturating_add(1) };
        self.recent.push_back(mic.level);
        if self.recent.len() > 5 {
            self.recent.pop_front();
        }
        if !mic.talking {
            return false;
        }
        // A room goes on sounding for a moment.
        if self.their_pause > 5 {
            if self.their_pause > 10 {
                self.usual = Some(follow(self.usual, mic.level));
            }
            return true;
        }
        let loudest = self.recent.iter().copied().fold(f32::MIN, f32::max);
        self.usual.is_some_and(|usual| loudest > usual - 8.0)
    }
}

/// The usual level of a voice: near its loud parts, whatever the gaps between words.
pub fn follow(usual: Option<f32>, level: f32) -> f32 {
    let usual = usual.unwrap_or(level);
    usual + (level - usual) * if level > usual { 0.2 } else { 0.01 }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slot(talking: bool, level: f32) -> Slot {
        Slot { talking, level, peak: 0.0 }
    }

    #[test]
    fn the_time_added_to_each_word_is_taken_off() {
        let mut unhold = Unhold::default();
        // A second of speech with 0.4 added, then a pause and another word.
        let heard = [(14, true), (10, false), (9, true), (20, false)];
        let out: Vec<bool> = heard
            .iter()
            .flat_map(|(n, talking)| vec![*talking; *n])
            .filter_map(|talking| unhold.add(slot(talking, 0.0)))
            .map(|s| s.talking)
            .collect();
        assert_eq!(out.iter().filter(|t| **t).count(), 12 + 7);
        assert!(out[..12].iter().all(|t| *t) && !out[12]);
    }

    #[test]
    fn their_voice_from_your_loudspeakers_is_not_you() {
        let mut echo = Echo::new(None);
        // Nothing is known about you yet.
        assert!(!echo.is_you(slot(true, -40.0), true));
        (0..20).for_each(|_| { let _ = echo.is_you(slot(false, -70.0), false); });
        // You talk at -30 dB, with softer parts.
        for i in 0..50 {
            assert!(echo.is_you(slot(true, if i % 3 == 0 { -45.0 } else { -30.0 }), false));
        }
        assert!((echo.usual.unwrap() + 31.0).abs() < 2.0, "{:?}", echo.usual);
        // They talk, and your mic hears them at -45 dB.
        (0..6).for_each(|_| { let _ = echo.is_you(slot(false, -60.0), true); });
        assert!((0..50).all(|_| !echo.is_you(slot(true, -45.0), true)));
        // The room is still sounding just after.
        assert!((0..5).all(|_| !echo.is_you(slot(true, -45.0), false)));
        // You talk at the same time.
        assert!(echo.is_you(slot(true, -31.0), true));
        assert!((echo.usual.unwrap() + 31.0).abs() < 2.0);
    }

    #[test]
    fn kept_sound_loses_nothing_when_it_comes_unevenly() {
        let mut queue = Queue::default();
        let mut out = vec![];
        let ramp: Vec<f32> = (0..FRAMES * 10).map(|n| (n + 1) as f32).collect();
        for (i, part) in ramp.chunks(FRAMES).enumerate() {
            // Every second part comes late.
            if i % 2 == 0 {
                queue.push(part);
                out.extend(queue.pull(FRAMES, false));
            } else {
                out.extend(queue.pull(FRAMES, false));
                queue.push(part);
            }
        }
        (0..4).for_each(|_| out.extend(queue.pull(FRAMES, true)));
        assert_eq!(out, ramp);
        assert!(queue.pull(FRAMES, true).is_empty());
        queue.push(&[0.0; 12]);
        assert_eq!(queue.pull(FRAMES, true), [0.0; 12]);
    }

    #[test]
    fn a_fast_clock_does_not_fill_the_memory() {
        let mut queue = Queue::default();
        for _ in 0..1000 {
            queue.push(&[1.0; FRAMES + 100]);
            queue.pull(FRAMES, false);
        }
        assert!(queue.sound.len() <= Queue::MOST);
    }
}
