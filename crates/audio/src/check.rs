//! Mic check: say something, stop, and hear it back. Then it listens again, so both hands stay
//! free for the dials.
//!
//! The take is kept as it came from the mic. Studio sound and the voice pedals are applied while it
//! plays, so a change during playback is heard at once. What runs inside the mic is already in the
//! take and needs new words.
use crate::{
    call_codec::CallCodec,
    dsp::{Biquad, SAMPLE_RATE, db_to_lin},
    studio::StudioChain,
    voice_fx::VoiceFxProcessor,
};
use std::collections::VecDeque;
use xdm100_core::{
    ipc::{CheckPhase, CheckState},
    mixer::Voice,
    studio::Studio,
};

type Frame = [f32; 2];

const RATE: usize = SAMPLE_RATE as usize;
/// Kept from before the first word, so that its start is not cut off.
const PRE_ROLL: usize = RATE / 4;
/// This much sound counts as speech. A mouse click is shorter.
const SPEECH: usize = RATE * 12 / 100;
/// With less than this in it, the take was a noise: a door, a knock on the desk.
const WORDS: usize = RATE * 4 / 10;
/// Speaking has ended after this much quiet.
const PAUSE: usize = RATE * 11 / 10;
const TAIL: usize = RATE * 3 / 10;
const MAX: usize = RATE * 20;
/// After playing, wait until the sound has left the speakers and the room.
const SETTLE: usize = RATE / 2;
/// Quieter than any room: the mic is muted or its gate is closed.
const SILENT_DB: f32 = -85.0;
/// Takes are played at this average level, so that a quiet mic can be judged by its sound.
const PLAY_DB: f32 = -20.0;
/// Slices of the take in its picture.
const SLICES: usize = 160;

pub struct MicCheck {
    phase: CheckPhase,
    take: VecDeque<Frame>,
    pos: usize,
    settle: usize,
    /// Level of the room, in dB.
    floor: f32,
    voiced: usize,
    quiet: usize,
    /// Sum of squares and count of the frames with speech, for the level of the take.
    power: (f64, usize),
    peak: f32,
    level_db: Option<f32>,
    gain_db: f32,
    /// The picture of a finished take, and its length in tenths of a second.
    peaks: Vec<u8>,
    tenths: u32,
    studio: StudioChain,
    voice: VoiceFxProcessor,
    /// Set while the take is played as a call sends it.
    call: Option<CallCodec>,
    /// Set while only a part of the pitches is played.
    solo: Option<[Biquad; 4]>,
}

impl Default for MicCheck {
    fn default() -> Self {
        Self {
            phase: CheckPhase::Waiting,
            take: VecDeque::new(),
            pos: 0,
            settle: 0,
            floor: -60.0,
            voiced: 0,
            quiet: 0,
            power: (0.0, 0),
            peak: 0.0,
            level_db: None,
            gain_db: 0.0,
            peaks: vec![],
            tenths: 0,
            studio: StudioChain::live(),
            voice: VoiceFxProcessor::new(SAMPLE_RATE),
            call: None,
            solo: None,
        }
    }
}

impl MicCheck {
    pub fn state(&self) -> CheckState {
        CheckState {
            phase: self.phase,
            level_db: self.level_db.map(|db| db.round() as i32),
            raised_db: self.level_db.map(|_| self.gain_db.round() as i32),
            as_call: self.call.is_some(),
            peaks: if self.level_db.is_some() { self.peaks.clone() } else { vec![] },
            tenths: if self.level_db.is_some() { self.tenths } else { 0 },
        }
    }

    /// How far it has played, from 0 to 1.
    pub fn played(&self) -> Option<f32> {
        (self.phase == CheckPhase::Playing).then(|| self.pos as f32 / self.take.len().max(1) as f32)
    }

    /// Play as a call sends it, or as it is. A take that plays goes on, so the two can be compared.
    pub fn as_call(&mut self, on: bool) -> Result<(), String> {
        self.call = match on {
            true => Some(CallCodec::new().map_err(|e| format!("The call sound does not work: {e}"))?),
            false => None,
        };
        Ok(())
    }

    /// Play only from one pitch to another, so that one point of the equaliser can be heard.
    pub fn solo(&mut self, part: Option<[f64; 2]>) {
        self.solo = part.map(|[from, to]| {
            // Two filters with these widths fall by 24 dB an octave with a flat top.
            let mut filters = [(); 4].map(|()| Biquad::bypass());
            for (i, q) in [0.54, 1.31].into_iter().enumerate() {
                filters[i].set_highpass(from.clamp(20.0, 20_000.0) as f32, q, SAMPLE_RATE);
                filters[i + 2].set_lowpass(to.clamp(20.0, 20_000.0) as f32, q, SAMPLE_RATE);
            }
            filters
        });
    }

    /// Play the last take again, with the pedals as they are now.
    pub fn replay(&mut self) {
        if self.level_db.is_some() && self.phase != CheckPhase::Speaking {
            self.pos = 0;
            self.phase = CheckPhase::Playing;
        }
    }

    /// One block from the mic, before the voice pedals.
    pub fn hear(&mut self, block: &[Frame]) {
        if self.phase == CheckPhase::Playing {
            return;
        }
        if self.settle > 0 {
            self.settle = self.settle.saturating_sub(block.len());
            return;
        }
        let power: f64 = block.iter().map(|f| f64::from(f[0]).powi(2) + f64::from(f[1]).powi(2)).sum::<f64>() / 2.0;
        let level = 10.0 * (power / block.len() as f64 + 1e-12).log10() as f32;
        let speaking = self.phase == CheckPhase::Speaking;
        // Words get quieter towards their end, so less is enough to go on than to start.
        let (over, least) = if speaking { (6.0, -56.0) } else { (10.0, -52.0) };
        let voiced = level > (self.floor + over).max(least);
        if !speaking && level > SILENT_DB {
            let rise = 3.0 * block.len() as f32 / SAMPLE_RATE;
            self.floor = level.min(self.floor + rise);
        }

        if !speaking && self.voiced == 0 && self.take.len() > PRE_ROLL {
            // A finished take stays for `replay` until somebody speaks again.
            if self.level_db.is_none() {
                self.take.drain(..self.take.len() - PRE_ROLL);
            }
        }
        if voiced && self.voiced == 0 && self.level_db.is_some() {
            self.take.clear();
        }
        if self.level_db.is_none() || voiced || self.voiced > 0 {
            self.take.extend(block);
        }
        if voiced {
            self.voiced += block.len();
            self.quiet = 0;
            self.power.0 += power;
            self.power.1 += block.len();
            self.peak = block.iter().flatten().fold(self.peak, |max, s| max.max(s.abs()));
        } else {
            self.quiet += block.len();
        }

        if speaking {
            if self.quiet >= PAUSE || self.take.len() >= MAX {
                self.finish();
            }
        } else if self.voiced >= SPEECH {
            self.phase = CheckPhase::Speaking;
            self.level_db = None;
        } else if self.quiet > RATE / 10 {
            self.reset_counts();
        }
    }

    fn finish(&mut self) {
        if self.power.1 < WORDS {
            self.take.clear();
            self.phase = CheckPhase::Waiting;
            return self.reset_counts();
        }
        self.take.truncate(self.take.len() - self.quiet.saturating_sub(TAIL));
        let level = 10.0 * (self.power.0 / self.power.1.max(1) as f64 + 1e-12).log10() as f32;
        let headroom = -1.0 - 20.0 * self.peak.max(1e-6).log10();
        self.gain_db = (PLAY_DB - level).clamp(-12.0, 36.0).min(headroom);
        let loud = db_to_lin(self.gain_db) * 255.0;
        let slice = self.take.len().div_ceil(SLICES).max(1);
        self.peaks = self
            .take
            .make_contiguous()
            .chunks(slice)
            .map(|part| (part.iter().flatten().fold(0.0f32, |top, s| top.max(s.abs())) * loud) as u8)
            .collect();
        self.tenths = (self.take.len() * 10 / RATE) as u32;
        self.level_db = Some(level);
        self.pos = 0;
        self.phase = CheckPhase::Playing;
        self.reset_counts();
    }

    fn reset_counts(&mut self) {
        self.voiced = 0;
        self.quiet = 0;
        self.power = (0.0, 0);
        self.peak = 0.0;
    }

    /// Add the take to what the speakers play.
    pub fn play(&mut self, out: &mut [Frame], studio: &Studio, pedals: &Voice) {
        if self.phase != CheckPhase::Playing {
            return;
        }
        let gain = db_to_lin(self.gain_db);
        let mut mono = vec![0.0; out.len()];
        for (to, from) in mono.iter_mut().zip(self.take.iter().skip(self.pos)) {
            *to = (from[0] + from[1]) / 2.0 * gain;
        }
        self.studio.process(&mut mono, studio);
        let mut block: Vec<Frame> = mono.iter().map(|s| [*s; 2]).collect();
        if pedals.is_active() {
            self.voice.process(&mut block, pedals);
        }
        if let Some(call) = &mut self.call {
            if self.pos == 0 {
                call.reset();
            }
            // A call has one channel.
            for (to, from) in mono.iter_mut().zip(&block) {
                *to = (from[0] + from[1]) / 2.0;
            }
            call.process(&mut mono);
            block.iter_mut().zip(&mono).for_each(|(to, s)| *to = [*s; 2]);
        }
        if let Some(filters) = &mut self.solo {
            for frame in &mut block {
                *frame = [filters.iter_mut().fold((frame[0] + frame[1]) / 2.0, |s, f| f.process(s)); 2];
            }
        }
        for (to, from) in out.iter_mut().zip(&block) {
            for c in 0..2 {
                to[c] = (to[c] + from[c]).clamp(-1.0, 1.0);
            }
        }
        self.pos += out.len();
        if self.pos >= self.take.len() {
            self.phase = CheckPhase::Waiting;
            self.settle = SETTLE;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_part_of_the_pitches_is_played_alone() {
        let level = |part| {
            let mut check = MicCheck::default();
            check.solo(part);
            feed(&mut check, 1.0, 0.0005);
            feed(&mut check, 2.0, 0.02);
            peak(&feed(&mut check, 3.0, 0.0005))
        };
        let whole = level(None);
        assert!(whole > 0.05 && level(Some([20.0, 20_000.0])) > whole * 0.7);
        assert!(level(Some([9000.0, 14_000.0])) < whole * 0.1);
    }

    const BLOCK: usize = 256;

    /// Feed `seconds` of a tone at `amplitude` and return what is played meanwhile.
    fn feed(check: &mut MicCheck, seconds: f32, amplitude: f32) -> Vec<Frame> {
        let mut played = vec![];
        for b in 0..(seconds * SAMPLE_RATE) as usize / BLOCK {
            let block: [Frame; BLOCK] = std::array::from_fn(|i| {
                [((b * BLOCK + i) as f32 * 0.05).sin() * amplitude; 2]
            });
            check.hear(&block);
            let mut out = [[0.0; 2]; BLOCK];
            check.play(&mut out, &Studio::default(), &Voice::default());
            played.extend(out);
        }
        played
    }

    fn peak(frames: &[Frame]) -> f32 {
        frames.iter().flatten().fold(0.0, |m, s| m.max(s.abs()))
    }

    #[test]
    fn plays_back_what_was_said_and_listens_again() {
        let mut check = MicCheck::default();
        for _ in 0..2 {
            assert_eq!(peak(&feed(&mut check, 1.0, 0.0005)), 0.0);
            assert_eq!(peak(&feed(&mut check, 2.0, 0.02)), 0.0);
            assert_eq!(check.state().phase, CheckPhase::Speaking);
            // It starts after the pause, louder than it was said.
            let played = feed(&mut check, 4.0, 0.0005);
            assert!((0.1..0.2).contains(&peak(&played)), "{}", peak(&played));
            let sounding = played.iter().filter(|f| f[0].abs() > 0.005).count() as f32 / SAMPLE_RATE;
            assert!((1.8..2.2).contains(&sounding), "{sounding} s");
            assert_eq!(check.state().phase, CheckPhase::Waiting);
        }
        assert_eq!(check.state().level_db, Some(-37));
        let state = check.state();
        assert_eq!(state.raised_db, Some(17));
        assert!((20..28).contains(&state.tenths), "{}", state.tenths);
        assert!(state.peaks.len() > 100 && state.peaks[state.peaks.len() / 2] > 25);
        assert_eq!(check.played(), None);
    }

    #[test]
    fn the_last_take_can_be_played_again() {
        let mut check = MicCheck::default();
        feed(&mut check, 1.0, 0.0005);
        feed(&mut check, 1.0, 0.02);
        feed(&mut check, 6.0, 0.0005);
        assert_eq!(check.state().phase, CheckPhase::Waiting);
        check.replay();
        assert!(peak(&feed(&mut check, 1.0, 0.0005)) > 0.1);
        assert!(check.played().is_some_and(|part| (0.3..0.9).contains(&part)));
    }

    #[test]
    fn a_take_can_be_heard_as_a_call_sends_it() {
        let mut check = MicCheck::default();
        check.as_call(true).unwrap();
        feed(&mut check, 1.0, 0.0005);
        feed(&mut check, 2.0, 0.02);
        let played = feed(&mut check, 4.0, 0.0005);
        assert!((0.08..0.25).contains(&peak(&played)), "{}", peak(&played));
        assert!(check.state().as_call);
        check.as_call(false).unwrap();
        assert!(!check.state().as_call);
    }

    #[test]
    fn noises_and_a_muted_mic_play_nothing() {
        let mut check = MicCheck::default();
        for _ in 0..5 {
            assert_eq!(peak(&feed(&mut check, 2.0, 0.0005)), 0.0);
            feed(&mut check, 0.03, 0.3);
            feed(&mut check, 1.0, 0.0005);
            feed(&mut check, 0.3, 0.3);
        }
        assert_eq!(peak(&feed(&mut check, 3.0, 0.0005)), 0.0);
        assert_eq!(peak(&feed(&mut check, 3.0, 0.0)), 0.0);
        assert_eq!(check.state(), CheckState::default());
        check.replay();
        assert_eq!(check.state().phase, CheckPhase::Waiting);
    }
}
