//! Plays a part of a recording over and over, as recorded or with the studio sound. Both run all the
//! time, so that a change in the middle of a word is heard in the same word.
use crate::{
    call_codec::CallCodec,
    dsp::{Biquad, SAMPLE_RATE},
    studio::{DELAY, StudioChain},
    study::Part,
};
use std::collections::VecDeque;
use xdm100_core::study::{Taste, Through};

/// Quiet between the end and the start.
pub(crate) const GAP: usize = SAMPLE_RATE as usize * 45 / 100;
/// Long enough to not click.
pub(crate) const FADE: usize = SAMPLE_RATE as usize / 100;

pub struct Taster {
    part: Part,
    taste: Taste,
    /// Frames into the part and its gap.
    pos: usize,
    chain: StudioChain,
    dry: VecDeque<f32>,
    /// Part of the studio sound in what is heard.
    wet: f32,
    speaker: Speaker,
    /// Falls to 0 before the speaker changes.
    open: f32,
}

impl Taster {
    pub fn new(part: Part, taste: Taste) -> Self {
        Self {
            part,
            pos: 0,
            chain: StudioChain::default(),
            dry: vec![0.0; DELAY].into(),
            wet: if taste.processed { 1.0 } else { 0.0 },
            speaker: Speaker::new(taste.through),
            open: 0.0,
            taste,
        }
    }

    pub fn set(&mut self, taste: Taste) {
        self.taste = taste;
    }

    /// Another part, or the same one with other gains. The same one plays on.
    pub fn set_part(&mut self, part: Part) {
        if part.sound != self.part.sound {
            (self.pos, self.open) = (0, 0.0);
        }
        self.part = part;
    }

    pub fn seek(&mut self, seconds: f64) {
        let frame = (seconds.max(0.0) * f64::from(SAMPLE_RATE)) as usize;
        self.pos = frame.min(self.part.sound.len());
        self.open = 0.0;
    }

    /// Seconds into the part that are heard now.
    pub fn position(&self) -> f32 {
        let late = DELAY + self.speaker.delay();
        let length = self.part.sound.len();
        // Right after the start, the end of the last round is still on its way out.
        (self.pos.saturating_sub(late).min(length)) as f32 / SAMPLE_RATE
    }

    pub fn play(&mut self, out: &mut [[f32; 2]]) {
        let length = self.part.sound.len();
        let sound: Vec<f32> = (0..out.len())
            .map(|_| {
                let edge = self.pos.min(length.saturating_sub(self.pos));
                let s = self.part.sound.get(self.pos).map_or(0.0, |s| s * (edge as f32 / FADE as f32).min(1.0));
                self.pos = (self.pos + 1) % (length + GAP);
                s
            })
            .collect();
        let mut wet = sound.clone();
        self.chain.process(&mut wet, &self.taste.studio);
        self.dry.extend(&sound);
        let to = if self.taste.processed { 1.0 } else { 0.0 };
        let step = 1.0 / FADE as f32;
        for s in &mut wet {
            self.wet += (to - self.wet).clamp(-step, step);
            let dry = self.dry.pop_front().unwrap_or_default();
            *s = *s * self.part.gains[1] * self.wet + dry * self.part.gains[0] * (1.0 - self.wet);
        }
        if self.speaker.through != self.taste.through && self.open == 0.0 {
            self.speaker = Speaker::new(self.taste.through);
        }
        let same = self.speaker.through == self.taste.through;
        self.speaker.process(&mut wet);
        for (to, s) in out.iter_mut().zip(wet) {
            self.open = (self.open + if same { step } else { -step }).clamp(0.0, 1.0);
            to.iter_mut().for_each(|c| *c = (*c + s * self.open).clamp(-1.0, 1.0));
        }
    }
}

/// How the other side hears it.
pub(crate) struct Speaker {
    pub through: Through,
    call: Option<CallCodec>,
    filters: Vec<Biquad>,
    gain: f32,
}

impl Speaker {
    pub fn new(through: Through) -> Self {
        let high = |freq, q| {
            let mut filter = Biquad::bypass();
            filter.set_highpass(freq, q, SAMPLE_RATE);
            filter
        };
        let low = |freq, q| {
            let mut filter = Biquad::bypass();
            filter.set_lowpass(freq, q, SAMPLE_RATE);
            filter
        };
        // Two filters with these widths fall by 24 dB an octave with a flat top.
        let (filters, gain) = match through {
            Through::Plain | Through::Call => (vec![], 1.0),
            // Speakers of 2 cm move too little air for low notes.
            Through::Laptop => (vec![high(320.0, 0.54), high(320.0, 1.31), low(13_000.0, 0.7)], 1.4),
            // The band of a phone line, 300 to 3400 Hz.
            Through::Phone => {
                (vec![high(300.0, 0.54), high(300.0, 1.31), low(3400.0, 0.54), low(3400.0, 1.31)], 1.5)
            }
        };
        let call = match through {
            Through::Plain => None,
            Through::Phone => CallCodec::phone().ok(),
            Through::Call | Through::Laptop => CallCodec::new().ok(),
        };
        Self { through, call, filters, gain }
    }

    pub fn delay(&self) -> usize {
        if self.call.is_some() { CallCodec::DELAY } else { 0 }
    }

    pub fn process(&mut self, sound: &mut [f32]) {
        if let Some(call) = &mut self.call {
            call.process(sound);
        }
        for s in sound {
            *s = self.filters.iter_mut().fold(*s * self.gain, |s, f| f.process(s));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use xdm100_core::studio::{Amount, Studio};

    fn tone(hz: f32, seconds: f32) -> Vec<f32> {
        (0..(seconds * SAMPLE_RATE) as usize)
            .map(|i| (std::f32::consts::TAU * hz * i as f32 / SAMPLE_RATE).sin() * 0.2)
            .collect()
    }

    fn heard(taster: &mut Taster, seconds: f32) -> Vec<f32> {
        let mut out = vec![];
        for _ in 0..(seconds * SAMPLE_RATE) as usize / 256 {
            let mut block = [[0.0; 2]; 256];
            taster.play(&mut block);
            out.extend(block.map(|f| f[0]));
        }
        out
    }

    fn rms(sound: &[f32]) -> f32 {
        (sound.iter().map(|s| s * s).sum::<f32>() / sound.len() as f32).sqrt()
    }

    fn taste(processed: bool, through: Through) -> Taste {
        Taste { processed, through, studio: Studio::default() }
    }

    #[test]
    fn it_goes_round_and_says_where_it_is() {
        let part = Part { sound: tone(500.0, 1.0).into(), gains: [1.0; 2] };
        let mut taster = Taster::new(part, taste(false, Through::Plain));
        let sound = heard(&mut taster, 0.5);
        assert!((taster.position() - 0.48).abs() < 0.03, "{}", taster.position());
        assert!((rms(&sound[12_000..]) - 0.141).abs() < 0.01);
        // The gap, and then the start again.
        let sound = heard(&mut taster, 0.95);
        assert!(rms(&sound[30_000..40_000]) < 0.001);
        assert!(heard(&mut taster, 0.5).iter().any(|s| s.abs() > 0.19));
    }

    #[test]
    fn a_switch_is_in_step_and_does_not_click() {
        let part = Part { sound: tone(500.0, 3.0).into(), gains: [1.0; 2] };
        let mut taster = Taster::new(part, taste(false, Through::Plain));
        let mut sound = heard(&mut taster, 0.5);
        // With every module off both are the same sound, so the switch must not be heard at all.
        taster.set(taste(true, Through::Plain));
        sound.extend(heard(&mut taster, 0.5));
        let most = std::f32::consts::TAU * 500.0 / SAMPLE_RATE * 0.2 * 1.05;
        let jump = sound[4000..].windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
        assert!(jump < most, "{jump} against {most}");
        assert!((rms(&sound[30_000..]) - 0.141).abs() < 0.01);
    }

    #[test]
    fn small_speakers_have_no_low_notes_and_a_phone_no_high_ones() {
        let level = |through, hz| {
            let part = Part { sound: tone(hz, 2.0).into(), gains: [1.0; 2] };
            rms(&heard(&mut Taster::new(part, taste(false, through)), 1.5)[24_000..])
        };
        assert!(level(Through::Call, 100.0) > 0.1);
        assert!(level(Through::Laptop, 100.0) < 0.01);
        assert!(level(Through::Laptop, 6000.0) > 0.05);
        assert!(level(Through::Phone, 6000.0) < 0.02);
        assert!(level(Through::Phone, 1000.0) > 0.1);
    }

    #[test]
    fn the_studio_sound_follows_its_dials_while_it_plays() {
        let part = Part { sound: tone(1000.0, 4.0).into(), gains: [1.0; 2] };
        let mut taster = Taster::new(part, taste(true, Through::Plain));
        let before = rms(&heard(&mut taster, 1.0)[24_000..]);
        let mut studio = Studio { on: true, clean: Amount { on: false, amount: 0.0 }, ..Studio::default() };
        studio.deess.on = false;
        studio.steady.on = false;
        studio.eq.on = true;
        studio.eq.bands[2].freq = 1000.0;
        studio.eq.bands[2].gain = -12.0;
        taster.set(Taste { processed: true, through: Through::Plain, studio });
        let after = rms(&heard(&mut taster, 1.0)[24_000..]);
        assert!((after / before).log10() * 20.0 < -10.0, "{before} {after}");
    }
}
