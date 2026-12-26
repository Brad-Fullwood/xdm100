//! Studio sound: noise removal, de-esser, equaliser, steady level and a limiter, for one voice.
//!
//! It works in blocks of 10 ms, because the networks do, and delays the sound by [`DELAY`]
//! whichever modules are on. So a module can be switched while somebody listens.
use crate::{
    denoise::{self, Denoiser},
    dsp::{Biquad, SAMPLE_RATE, db_to_lin, lin_to_db},
};
use nnnoiseless::DenoiseState;
use realfft::{RealFftPlanner, RealToComplex, num_complex::Complex32};
use std::{collections::VecDeque, sync::Arc};
use xdm100_core::studio::{Amount, Band, SPECTRUM, Shape, Studio, StudioMeters, spectrum_freq};

const BLOCK: usize = denoise::BLOCK;
const _: () = assert!(BLOCK == DenoiseState::FRAME_SIZE);
/// Filters follow their dials in steps of this many frames.
const STEP: usize = 48;
/// One block is collected, the noise remover is late, and the limiter looks ahead.
pub const DELAY: usize = BLOCK + denoise::DELAY + AHEAD;
/// Blocks that wait for the noise remover.
const PAST: usize = denoise::DELAY / BLOCK;
/// Blocks that the noise remover hears before it is heard itself. It takes everything for noise at first.
const WARM: usize = 40;
/// RNNoise counts in the range of 16-bit sound.
const INT16: f32 = 32_768.0;

pub struct StudioChain {
    input: Vec<f32>,
    output: VecDeque<f32>,
    /// The last blocks, each with how much it is a voice, and which of them is the oldest.
    past: [([f32; BLOCK], f32); PAST],
    oldest: usize,
    /// RNNoise, for its knowledge of what is a voice.
    ear: Box<DenoiseState<'static>>,
    denoiser: Option<Denoiser>,
    /// Blocks that it has heard since it was switched on.
    warm: usize,
    /// It has answered since it was switched on, so from now on a missing answer is a late one.
    answered: bool,
    /// Blocks that it was too late with.
    pub late: u64,
    /// What it left of the last block, for a block that it is too late with.
    kept: f32,
    /// Part of the untouched sound in the result, from 0 to 1.
    dry_part: f32,
    deesser: Deesser,
    bands: [(Band, Biquad); 5],
    steady: Steady,
    limiter: Limiter,
    meters: StudioMeters,
    /// Work out the spectra too. Only a window that shows them needs them.
    pub watched: bool,
    before: Spectrum,
    after: Spectrum,
}

impl StudioChain {
    /// For all of this sound, from its start, with settings that stay. Nothing in it is late.
    pub fn of(sound: &[f32], studio: &Studio) -> Self {
        let denoiser = (studio.on && studio.clean.on).then(|| Denoiser::of(sound));
        Self { denoiser, ..Self::live() }
    }

    /// [`StudioChain::live`] for PipeWire's real-time thread, where the noise remover cannot be started later.
    pub fn prepared() -> Self {
        Self { denoiser: Some(Denoiser::live()), ..Self::live() }
    }

    /// The control loop can prepare a dormant mixer path before switching to it.
    pub(crate) fn prepare_cleaning(&mut self) {
        self.denoiser.get_or_insert_with(Denoiser::live);
    }

    /// For sound that is heard at this moment.
    pub fn live() -> Self {
        Self {
            input: Vec::with_capacity(BLOCK * 2),
            output: roomy(&[0.0; BLOCK], BLOCK * 4),
            past: [([0.0; BLOCK], 0.0); PAST],
            oldest: 0,
            ear: DenoiseState::new(),
            denoiser: None,
            warm: 0,
            answered: false,
            late: 0,
            kept: 1.0,
            dry_part: 1.0,
            deesser: Deesser::default(),
            bands: Studio::default().eq.bands.map(|band| (Band { gain: 0.0, ..band }, Biquad::bypass())),
            steady: Steady::default(),
            limiter: Limiter::default(),
            meters: StudioMeters::default(),
            watched: false,
            before: Spectrum::default(),
            after: Spectrum::default(),
        }
    }

    pub fn meters(&self) -> StudioMeters {
        let mut meters = self.meters.clone();
        if self.watched {
            meters.before = self.before.levels.clone();
            meters.after = self.after.levels.clone();
        }
        meters
    }

    /// Drop partial frames, look-ahead and filter tails without constructing a new
    /// network or allocating on the audio thread. Each privacy domain owns a separate
    /// network. Its old answers age out while the new input is still completely dry.
    pub(crate) fn discard_audio(&mut self) {
        self.input.clear();
        self.output.clear();
        self.output.resize(BLOCK, 0.0);
        self.past.fill(([0.0; BLOCK], 0.0));
        self.oldest = 0;
        self.warm = 0;
        self.answered = false;
        self.kept = 1.0;
        self.dry_part = 1.0;
        self.deesser = Deesser::default();
        for (_, filter) in &mut self.bands {
            filter.reset();
        }
        self.steady = Steady::default();
        self.limiter.ahead.iter_mut().for_each(|s| *s = 0.0);
        self.limiter.hold = 0;
        self.limiter.gain = 1.0;
        self.limiter.want = 1.0;
    }

    /// Mono sound at 48 kHz, changed in place.
    pub fn process(&mut self, sound: &mut [f32], studio: &Studio) {
        for part in sound.chunks_mut(BLOCK) {
            self.input.extend_from_slice(part);
            if self.input.len() >= BLOCK {
                let mut block: [f32; BLOCK] = self.input[..BLOCK].try_into().unwrap();
                self.input.drain(..BLOCK);
                self.block(&mut block, studio);
                self.output.extend(block);
            }
            for to in part {
                *to = self.output.pop_front().unwrap_or_default();
            }
        }
    }

    fn block(&mut self, sound: &mut [f32; BLOCK], studio: &Studio) {
        let amount = |module: Amount| if studio.on && module.on { module.amount as f32 / 100.0 } else { 0.0 };
        let heard = self.ear.process_frame(&mut [0.0; BLOCK], &sound.map(|s| s * INT16));
        let (input, voice) = std::mem::replace(&mut self.past[self.oldest], (*sound, heard));
        self.oldest = (self.oldest + 1) % PAST;
        let clean = amount(studio.clean);
        // It works only when it is needed, and until it has faded out.
        let wet = if clean > 0.0 || self.dry_part < 1.0 {
            self.warm += 1;
            self.denoiser.get_or_insert_with(Denoiser::live).process(sound)
        } else {
            (self.warm, self.answered) = (0, false);
            None
        };
        let to = if clean > 0.0 && self.warm > WARM { db_to_lin(-40.0 * clean) } else { 1.0 };
        self.answered |= wet.is_some();
        self.late += u64::from(self.answered && wet.is_none());
        let from = std::mem::replace(&mut self.dry_part, to);
        let (mut power, mut kept) = (1e-12, 1e-12);
        for (i, (s, dry)) in sound.iter_mut().zip(input).enumerate() {
            let part = from + (to - from) * i as f32 / BLOCK as f32;
            let wet = wet.map_or(dry * self.kept, |wet| wet[i]);
            *s = wet + (dry - wet) * part;
            power += dry * dry;
            kept += *s * *s;
        }
        if wet.is_some() {
            self.kept = (kept / power).sqrt().min(1.0);
        }
        // Silence from a muted mic says nothing about noise.
        self.meters.clean = if power > 1e-9 { (10.0 * (power / kept).log10()).clamp(0.0, 40.0) } else { 0.0 };
        self.meters.voice = voice;

        self.meters.deess = self.deesser.process(sound, amount(studio.deess));
        self.equalise(sound, studio);
        self.meters.steady = self.steady.process(sound, amount(studio.steady), voice);
        self.limiter.process(sound);
        for (peak, sound) in self.meters.peaks.iter_mut().zip([&input, &*sound]) {
            // A reader looks every 50 ms, and must not miss a peak between two looks.
            *peak = sound.iter().fold(*peak * 0.80, |top, s| top.max(s.abs()));
        }
        if self.watched {
            self.before.hear(&input);
            self.after.hear(sound);
        }
    }

    fn equalise(&mut self, sound: &mut [f32], studio: &Studio) {
        for ((now, filter), want) in self.bands.iter_mut().zip(studio.eq.bands) {
            let gain = if studio.on && studio.eq.on && want.on { want.gain } else { 0.0 };
            if now.gain.abs() < 0.01 {
                if gain == 0.0 {
                    filter.reset();
                    continue;
                }
                *now = Band { gain: now.gain, ..want };
            }
            for part in sound.chunks_mut(STEP) {
                let step = |now: f64, to: f64| now + (to - now) * 0.1;
                *now = Band {
                    shape: want.shape,
                    freq: now.freq * (want.freq / now.freq).powf(0.1),
                    gain: step(now.gain, gain),
                    q: step(now.q, want.q),
                    on: true,
                };
                filter.set_coefficients(now.coefficients(SAMPLE_RATE as f64));
                part.iter_mut().for_each(|s| *s = filter.process(*s));
            }
        }
    }
}

/// How much closer a value gets to its goal per step, to be mostly there after `seconds`.
fn towards(seconds: f32, step: usize) -> f32 {
    1.0 - (-(step as f32) / (seconds * SAMPLE_RATE)).exp()
}

/// Turns the highs down while they are most of the sound, which is what an S is.
struct Deesser {
    highs: Biquad,
    shelf: Biquad,
    /// Mean squares of the highs, of everything, and of everything over a longer time.
    high: f32,
    all: f32,
    usual: f32,
    cut: f32,
}

impl Default for Deesser {
    fn default() -> Self {
        let mut highs = Biquad::bypass();
        highs.set_highpass(5000.0, std::f32::consts::FRAC_1_SQRT_2, SAMPLE_RATE);
        Self { highs, shelf: Biquad::bypass(), high: 0.0, all: 0.0, usual: 0.0, cut: 0.0 }
    }
}

impl Deesser {
    /// Returns the largest cut in dB.
    fn process(&mut self, sound: &mut [f32], amount: f32) -> f32 {
        let mut most = 0.0f32;
        for part in sound.chunks_mut(STEP) {
            let square = |sum: f32| sum / STEP as f32;
            let high = square(part.iter().map(|s| self.highs.process(*s).powi(2)).sum());
            let all = square(part.iter().map(|s| s * s).sum());
            self.high += (high - self.high) * towards(0.002, STEP);
            self.all += (all - self.all) * towards(0.002, STEP);
            self.usual += (all - self.usual) * towards(if all > self.usual { 0.1 } else { 1.5 }, STEP);
            let db = |ratio: f32| 10.0 * (ratio + 1e-9).log10();
            let part_of_all = db(self.high / (self.all + 1e-12));
            let loudness = db(self.high / (self.usual + 1e-12));
            let is_s = ((part_of_all + 8.0) / 5.0).clamp(0.0, 1.0) * ((loudness + 16.0) / 8.0).clamp(0.0, 1.0);
            let cut = if self.all > 1e-8 { is_s * amount * 14.0 } else { 0.0 };
            self.cut += (cut - self.cut) * towards(if cut > self.cut { 0.001 } else { 0.04 }, STEP);
            if self.cut < 0.05 {
                self.shelf.reset();
                continue;
            }
            let shelf = Band { shape: Shape::HighShelf, freq: 5500.0, gain: -f64::from(self.cut), q: 0.8, on: true };
            self.shelf.set_coefficients(shelf.coefficients(SAMPLE_RATE as f64));
            part.iter_mut().for_each(|s| *s = self.shelf.process(*s));
            most = most.max(self.cut);
        }
        most
    }
}

/// The average level of speech after steady level, in dB below full scale. Calls and streams expect
/// about this.
pub const SPEECH_DB: f32 = -21.0;

#[derive(Default)]
struct Steady {
    /// Mean square of the speech so far.
    level: Option<f32>,
    gain: f32,
}

impl Steady {
    /// Returns the gain in dB.
    fn process(&mut self, sound: &mut [f32], amount: f32, voice: f32) -> f32 {
        let power = sound.iter().map(|s| s * s).sum::<f32>() / sound.len() as f32;
        // Only speech counts, so that a pause does not bring the noise up.
        if voice > 0.8 && power > 1e-8 {
            let level = self.level.get_or_insert(power);
            *level += (power - *level) * towards(1.5, BLOCK);
        }
        let want = self
            .level
            .map_or(0.0, |level| (SPEECH_DB - 10.0 * level.log10()).clamp(-12.0, 18.0) * amount);
        let from = self.gain;
        let most = 8.0 * BLOCK as f32 / SAMPLE_RATE;
        self.gain += (want - from).clamp(-2.0 * most, most);
        if from == 0.0 && self.gain == 0.0 {
            return 0.0;
        }
        for (i, s) in sound.iter_mut().enumerate() {
            *s *= db_to_lin(from + (self.gain - from) * i as f32 / BLOCK as f32);
        }
        self.gain
    }
}

/// A queue with this in it and room for more. One made from an array is exactly full, so the first sample that is
/// added before one is taken makes it ask for memory, and that would happen in PipeWire's real-time thread.
fn roomy(filled: &[f32], room: usize) -> VecDeque<f32> {
    let mut queue = VecDeque::with_capacity(room.max(filled.len()));
    queue.extend(filled);
    queue
}

/// Frames the limiter looks ahead, 2 ms.
const AHEAD: usize = 96;
const CEILING: f32 = 0.85;

/// Keeps peaks under [`CEILING`], so that nothing after it clips.
struct Limiter {
    ahead: VecDeque<f32>,
    /// The gain that the loudest peak on its way needs, and for how long.
    want: f32,
    hold: usize,
    gain: f32,
}

impl Default for Limiter {
    fn default() -> Self {
        Self { ahead: roomy(&[0.0; AHEAD], AHEAD * 2), want: 1.0, hold: 0, gain: 1.0 }
    }
}

impl Limiter {
    fn process(&mut self, sound: &mut [f32]) {
        let (fall, rise) = (4.0 / AHEAD as f32, towards(0.08, 1));
        for s in sound {
            let need = (CEILING / s.abs().max(CEILING)).min(1.0);
            if need <= self.want {
                (self.want, self.hold) = (need, AHEAD);
            } else if self.hold > 0 {
                self.hold -= 1;
            } else {
                self.want += (need - self.want) * rise;
            }
            self.gain += (self.want - self.gain) * fall;
            self.ahead.push_back(*s);
            let out = self.ahead.pop_front().unwrap_or_default() * self.gain;
            *s = out.clamp(-1.0, 1.0);
        }
    }
}

const FFT: usize = 2048;

pub const QUIET_DB: f32 = -100.0;

/// Levels over frequency of 43 ms of sound.
pub(crate) struct Look {
    fft: Arc<dyn RealToComplex<f32>>,
    window: Vec<f32>,
}

impl Default for Look {
    fn default() -> Self {
        let turn = |i: usize| std::f32::consts::TAU * i as f32 / FFT as f32;
        Self {
            fft: RealFftPlanner::new().plan_fft_forward(FFT),
            window: (0..FFT).map(|i| 0.5 - 0.5 * turn(i).cos()).collect(),
        }
    }
}

impl Look {
    pub const LENGTH: usize = FFT;

    /// [`SPECTRUM`] levels in dB for [`Self::LENGTH`] frames.
    pub fn levels(&mut self, sound: &[f32]) -> Vec<f32> {
        let mut block: Vec<f32> = sound.iter().zip(&self.window).map(|(s, w)| s * w).collect();
        let mut bins = vec![Complex32::default(); FFT / 2 + 1];
        if self.fft.process(&mut block, &mut bins).is_err() {
            return vec![QUIET_DB; SPECTRUM];
        }
        let half_step = (spectrum_freq(1) / spectrum_freq(0)).sqrt();
        let bin = |freq: f64| freq * FFT as f64 / f64::from(SAMPLE_RATE);
        let size = |i: usize| bins.get(i).map_or(0.0, |c| c.norm()) * 4.0 / FFT as f32;
        (0..SPECTRUM)
            .map(|point| {
                let at = spectrum_freq(point);
                let (low, high) = (bin(at / half_step), bin(at * half_step));
                // Low notes are finer than the bins, so read between two of them.
                let now = if high - low < 1.0 {
                    let left = bin(at) as usize;
                    let part = (bin(at) - left as f64) as f32;
                    size(left) * (1.0 - part) + size(left + 1) * part
                } else {
                    (low.round() as usize..=high.round() as usize).map(size).fold(0.0, f32::max)
                };
                lin_to_db(now).clamp(QUIET_DB, 0.0)
            })
            .collect()
    }
}

/// The last levels, falling slowly enough to look at.
struct Spectrum {
    look: Look,
    heard: VecDeque<f32>,
    levels: Vec<f32>,
    blocks: u32,
}

impl Default for Spectrum {
    fn default() -> Self {
        Self { look: Look::default(), heard: roomy(&vec![0.0; FFT], FFT * 2), levels: vec![QUIET_DB; SPECTRUM], blocks: 0 }
    }
}

impl Spectrum {
    fn hear(&mut self, sound: &[f32]) {
        self.heard.extend(sound);
        self.heard.drain(..self.heard.len() - FFT);
        self.blocks += 1;
        if !self.blocks.is_multiple_of(3) {
            return;
        }
        for (level, now) in self.levels.iter_mut().zip(self.look.levels(self.heard.make_contiguous())) {
            *level = now.max(*level + (now - *level) * 0.18);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use xdm100_core::studio::Eq;

    const RATE: usize = SAMPLE_RATE as usize;

    fn tone(freq: f32, amplitude: f32, seconds: f32) -> Vec<f32> {
        (0..(seconds * SAMPLE_RATE) as usize)
            .map(|i| (std::f32::consts::TAU * freq * i as f32 / SAMPLE_RATE).sin() * amplitude)
            .collect()
    }

    fn noise(amplitude: f32, seconds: f32) -> Vec<f32> {
        let mut seed = 1u32;
        (0..(seconds * SAMPLE_RATE) as usize)
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (seed as f32 / u32::MAX as f32 * 2.0 - 1.0) * amplitude
            })
            .collect()
    }

    fn db(sound: &[f32]) -> f32 {
        10.0 * (sound.iter().map(|s| s * s).sum::<f32>() / sound.len() as f32 + 1e-12).log10()
    }

    fn run(chain: &mut StudioChain, sound: &[f32], studio: &Studio, block: usize) -> Vec<f32> {
        let mut out = sound.to_vec();
        out.chunks_mut(block).for_each(|part| chain.process(part, studio));
        out
    }

    fn on(change: impl FnOnce(&mut Studio)) -> Studio {
        let mut studio = Studio { on: true, ..Studio::default() };
        change(&mut studio);
        studio
    }

    const FULL: Amount = Amount { on: true, amount: 100.0 };

    #[test]
    fn with_everything_off_the_sound_is_only_later() {
        let sound = tone(440.0, 0.3, 1.0);
        for block in [64, 256, 480, 1000, 1024] {
            for studio in [Studio::default(), on(|_| {})] {
                let out = run(&mut StudioChain::of(&sound, &studio), &sound, &studio, block);
                let worst = out[DELAY..].iter().zip(&sound).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
                assert!(worst < 1e-4, "{block} frames: {worst}");
            }
        }
    }

    #[test]
    fn noise_is_removed_as_far_as_asked() {
        // Like a fan. Of a hiss alone it takes off little until it has heard a voice.
        let mut low = 0.0;
        let sound: Vec<f32> = noise(0.05, 4.0)
            .iter()
            .map(|s| {
                low += (s - low) * 0.05;
                low
            })
            .collect();
        for (amount, least, most) in [(100.0, 25.0, 90.0), (50.0, 15.0, 22.0)] {
            let studio = on(|s| s.clean = Amount { on: true, amount });
            let out = run(&mut StudioChain::of(&sound, &studio), &sound, &studio, 256);
            let less = db(&sound) - db(&out[RATE * 2..]);
            assert!((least..most).contains(&less), "{amount} %: {less} dB");
        }
    }

    #[test]
    fn keys_are_removed() {
        // Short knocks of noise over a quiet room, six in a second.
        let mut sound = noise(0.0005, 4.0);
        for knock in sound.chunks_mut(RATE / 6) {
            let hit = noise(0.1, 0.02);
            knock.iter_mut().zip(&hit).enumerate().for_each(|(i, (s, h))| *s += h * (-(i as f32) / 200.0).exp());
        }
        let studio = on(|s| s.clean = FULL);
        let out = run(&mut StudioChain::of(&sound, &studio), &sound, &studio, 256);
        let less = db(&sound[RATE * 2..]) - db(&out[RATE * 2..]);
        assert!(less > 20.0, "{less} dB");
    }

    #[test]
    fn live_sound_goes_on_when_the_noise_remover_is_late() {
        // Faster than any computer can clean it, so most blocks are late.
        let sound = tone(300.0, 0.2, 3.0);
        let studio = on(|s| s.clean = Amount { on: true, amount: 50.0 });
        let out = run(&mut StudioChain::live(), &sound, &studio, 256);
        assert_eq!(out.len(), sound.len());
        let jump = out[DELAY + 1..].windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
        assert!(jump < 0.1, "{jump}");
    }

    #[test]
    fn the_equaliser_lifts_its_band_only() {
        let studio = on(|s| {
            s.eq = Eq { on: true, ..Eq::default() };
            s.eq.bands[3].gain = 6.0;
        });
        for (freq, gain) in [(3500.0, 6.0), (100.0, 0.0)] {
            let sound = tone(freq, 0.1, 1.0);
            let out = run(&mut StudioChain::of(&sound, &studio), &sound, &studio, 256);
            let change = db(&out[RATE / 2..]) - db(&sound[RATE / 2..]);
            assert!((change - gain).abs() < 0.3, "{freq} Hz: {change} dB");
        }
    }

    #[test]
    fn sharp_sounds_are_softened_and_others_are_not() {
        let mut deesser = Deesser::default();
        let mut vowel = tone(300.0, 0.2, 0.5);
        assert!(vowel.chunks_mut(BLOCK).all(|part| deesser.process(part, 1.0) < 0.1));
        let mut hiss = tone(7500.0, 0.12, 0.15);
        let before = db(&hiss[RATE / 20..]);
        hiss.chunks_mut(BLOCK).for_each(|part| { deesser.process(part, 1.0); });
        let cut = before - db(&hiss[RATE / 20..]);
        assert!((6.0..14.0).contains(&cut), "{cut} dB");
    }

    #[test]
    fn a_quiet_voice_is_brought_to_the_usual_level_and_noise_is_not() {
        for level in [0.02, 0.4] {
            let mut steady = Steady::default();
            let mut voice = tone(300.0, level, 6.0);
            voice.chunks_mut(BLOCK).for_each(|part| { steady.process(part, 1.0, 0.95); });
            let end = db(&voice[RATE * 5..]);
            assert!((end - SPEECH_DB).abs() < 1.0, "{level}: {end} dB");
            let gain = steady.gain;
            noise(0.001, 3.0).chunks_mut(BLOCK).for_each(|part| { steady.process(part, 1.0, 0.1); });
            assert_eq!(steady.gain, gain);
        }
    }

    #[test]
    fn peaks_stay_under_the_ceiling() {
        let mut limiter = Limiter::default();
        let mut sound = tone(200.0, 0.1, 0.2);
        sound.extend(tone(1000.0, 3.0, 0.2));
        limiter.process(&mut sound);
        let peak = sound.iter().fold(0.0f32, |max, s| max.max(s.abs()));
        assert!(peak < 0.9, "{peak}");
        let quiet = db(&sound[1000..RATE / 5]) - db(&tone(200.0, 0.1, 0.2));
        assert!(quiet.abs() < 0.1, "{quiet}");
    }

    #[test]
    fn the_spectrum_shows_a_tone_where_it_is() {
        let mut chain = StudioChain { watched: true, ..StudioChain::live() };
        run(&mut chain, &tone(1000.0, 0.1, 0.5), &Studio::default(), 256);
        let meters = chain.meters();
        let top = (0..SPECTRUM).max_by(|a, b| meters.before[*a].total_cmp(&meters.before[*b])).unwrap();
        assert!((950.0..1060.0).contains(&spectrum_freq(top)), "{} Hz", spectrum_freq(top));
        assert!((meters.before[top] + 20.0).abs() < 2.0, "{} dB", meters.before[top]);
        assert!((meters.after[top] + 20.0).abs() < 2.0);
        assert!(meters.before[5] < -60.0);
    }

    #[test]
    fn a_module_can_be_switched_without_a_click() {
        let sound = tone(200.0, 0.2, 4.0);
        let everything = on(|s| {
            (s.clean, s.deess, s.steady) = (FULL, FULL, Amount::default());
            s.eq.on = true;
            s.eq.bands[0].gain = 6.0;
        });
        let mut chain = StudioChain::of(&sound, &everything);
        let mut out = vec![];
        for (i, part) in sound.chunks(RATE * 7 / 10).enumerate() {
            let studio = if i % 2 == 0 { Studio::default() } else { everything.clone() };
            out.extend(run(&mut chain, part, &studio, 256));
        }
        let jump = out[DELAY..].windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
        // The tone itself moves by 0.0052 per frame, twice that when it is lifted by 6 dB.
        assert!(jump < 0.012, "{jump}");
    }
}
