//! The melody and the syllables of a voice.
use crate::dsp::{Biquad, SAMPLE_RATE};

/// The search runs at 8 kHz, which holds every harmonic that matters for the pitch.
const DOWN: usize = 6;
const RATE: f32 = SAMPLE_RATE / DOWN as f32;
/// Lags for 400 Hz and 60 Hz.
const SHORT: usize = (RATE / 400.0) as usize;
const LONG: usize = (RATE / 60.0) as usize;
const WINDOW: usize = (RATE * 0.045) as usize;
/// A pitch for each hundredth of a second.
pub const STEP: usize = SAMPLE_RATE as usize / 100;

struct Guess {
    /// 0 for no voice.
    hz: f32,
    strength: f32,
}

fn guesses(sound: &[f32]) -> Vec<Guess> {
    let mean = sound.iter().sum::<f32>() / sound.len() as f32;
    let sound: Vec<f32> = sound.iter().map(|s| s - mean).collect();
    let power = |part: &[f32]| part.iter().map(|s| s * s).sum::<f32>();
    let first = power(&sound[..WINDOW]);
    let mut second = power(&sound[SHORT - 1..SHORT - 1 + WINDOW]);
    let alike: Vec<f32> = (SHORT - 1..=LONG + 1)
        .map(|lag| {
            if lag >= SHORT {
                second += sound[lag + WINDOW - 1].powi(2) - sound[lag - 1].powi(2);
            }
            let both: f32 = sound[..WINDOW].iter().zip(&sound[lag..]).map(|(a, b)| a * b).sum();
            both / (first * second.max(0.0) + 1e-12).sqrt()
        })
        .collect();
    let mut found: Vec<Guess> = (1..alike.len() - 1)
        .filter(|&i| alike[i] > 0.3 && alike[i] >= alike[i - 1] && alike[i] > alike[i + 1])
        .map(|i| {
            let (a, b, c) = (alike[i - 1], alike[i], alike[i + 1]);
            let shift = 0.5 * (a - c) / (a - 2.0 * b + c).min(-1e-9);
            let lag = (i + SHORT - 1) as f32 + shift;
            // Every multiple of the true period fits as well, so shorter ones get a little more.
            Guess { hz: RATE / lag, strength: b - 0.02 * (lag / SHORT as f32).log2() }
        })
        .collect();
    found.sort_by(|a, b| b.strength.total_cmp(&a.strength));
    found.truncate(6);
    found
}

/// The pitch in Hz for each [`STEP`], or 0 where there is no voice.
pub fn melody(sound: &[f32]) -> Vec<f32> {
    let mut low = [Biquad::bypass(), Biquad::bypass()];
    low.iter_mut().for_each(|f| f.set_lowpass(1500.0, 0.7, SAMPLE_RATE));
    let small: Vec<f32> = sound
        .iter()
        .map(|s| low.iter_mut().fold(*s, |s, f| f.process(s)))
        .step_by(DOWN)
        .collect();
    let span = WINDOW + LONG + 2;
    let step = STEP / DOWN;
    let loudest = small.iter().fold(0.0f32, |top, s| top.max(s.abs()));
    // The best way through all guesses, by what each costs and what each jump costs.
    let mut ways: Vec<Vec<(Guess, usize)>> = vec![];
    let mut costs = vec![0.0f32];
    for i in 0..sound.len() / STEP {
        let middle = i * step + step / 2;
        let from = middle.saturating_sub(span / 2);
        let part = small.get(from..from + span);
        let peak = part.map_or(0.0, |p| p.iter().fold(0.0f32, |top, s| top.max(s.abs())));
        let mut now = match part {
            Some(part) if peak > 0.02 * loudest => guesses(part),
            _ => vec![],
        };
        now.push(Guess { hz: 0.0, strength: 0.52 });
        let last = ways.last();
        let mut next = Vec::with_capacity(now.len());
        let row = now
            .into_iter()
            .map(|guess| {
                let jump = |k: usize| {
                    let was = last.map_or(0.0, |row| row[k].0.hz);
                    match (was > 0.0, guess.hz > 0.0) {
                        (true, true) => (guess.hz / was).log2().abs() * 1.1,
                        (false, false) => 0.0,
                        _ => 0.12,
                    }
                };
                let (from, cost) = costs
                    .iter()
                    .enumerate()
                    .map(|(k, cost)| (k, cost + jump(k)))
                    .min_by(|a, b| a.1.total_cmp(&b.1))
                    .expect("no voice is always a guess");
                next.push(cost - guess.strength);
                (guess, from)
            })
            .collect();
        costs = next;
        ways.push(row);
    }
    let mut at = costs.iter().enumerate().min_by(|a, b| a.1.total_cmp(b.1)).map_or(0, |(k, _)| k);
    let mut melody: Vec<f32> = ways
        .iter()
        .rev()
        .map(|row| {
            let (guess, from) = &row[at];
            at = *from;
            guess.hz
        })
        .collect();
    melody.reverse();
    melody
}

/// Counts syllables: peaks in the loudness of the voice with a dip before them.
/// After de Jong and Wempe, "Praat script to detect syllable nuclei", 2009.
pub fn syllables(sound: &[f32], melody: &[f32]) -> usize {
    let mut band = [Biquad::bypass(), Biquad::bypass()];
    // Vowels are here, and hiss and hum are not.
    band[0].set_highpass(250.0, 0.7, SAMPLE_RATE);
    band[1].set_lowpass(3200.0, 0.7, SAMPLE_RATE);
    let power: Vec<f32> = sound
        .as_chunks::<STEP>()
        .0
        .iter()
        .map(|part| {
            let sum: f32 = part.iter().map(|s| band.iter_mut().fold(*s, |s, f| f.process(s)).powi(2)).sum();
            sum / STEP as f32
        })
        .collect();
    let level: Vec<f32> = (0..power.len())
        .map(|i| {
            let near = &power[i.saturating_sub(3)..(i + 4).min(power.len())];
            10.0 * (near.iter().sum::<f32>() / near.len() as f32 + 1e-12).log10()
        })
        .collect();
    let mut sorted = level.clone();
    sorted.sort_by(f32::total_cmp);
    let Some(top) = sorted.get(sorted.len() * 98 / 100) else { return 0 };
    let least = top - 25.0;
    let (mut count, mut dip, mut peak) = (0, f32::MIN, None::<(f32, bool)>);
    let mut low = f32::MAX;
    for (i, now) in level.iter().enumerate() {
        let voiced = melody.get(i).is_some_and(|hz| *hz > 0.0);
        match &mut peak {
            None => {
                low = low.min(*now);
                if *now > low + 2.0 && *now > least {
                    (peak, dip) = (Some((*now, voiced)), low);
                }
            }
            Some((top, sung)) => {
                if *now > *top {
                    *top = *now;
                }
                *sung |= voiced;
                if *now < *top - 2.0 {
                    count += usize::from(*sung && *top - dip >= 2.0);
                    (peak, low) = (None, *now);
                }
            }
        }
    }
    count + usize::from(peak.is_some_and(|(top, sung)| sung && top - dip >= 2.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A buzz with all harmonics, like a voice before the mouth shapes it.
    fn buzz(hz: impl Fn(f32) -> f32, seconds: f32) -> Vec<f32> {
        let mut turn = 0.0f32;
        (0..(seconds * SAMPLE_RATE) as usize)
            .map(|i| {
                turn += hz(i as f32 / SAMPLE_RATE) / SAMPLE_RATE;
                (1..20).map(|k| (std::f32::consts::TAU * turn * k as f32).sin() / k as f32).sum::<f32>() * 0.1
            })
            .collect()
    }

    #[test]
    fn it_follows_a_pitch_without_jumping_an_octave() {
        for (from, to) in [(75.0, 130.0), (110.0, 90.0), (180.0, 300.0)] {
            let at = |t: f32| from + (to - from) * t / 2.0;
            let heard = melody(&buzz(at, 2.0));
            for (i, hz) in heard.iter().enumerate().skip(8).take(180) {
                let real = at((i as f32 + 0.5) / 100.0);
                assert!((hz / real - 1.0).abs() < 0.03, "{hz} Hz instead of {real}");
            }
        }
    }

    #[test]
    fn hiss_and_silence_have_no_pitch() {
        let mut seed = 1u32;
        let hiss: Vec<f32> = (0..96_000)
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (seed as f32 / u32::MAX as f32 - 0.5) * 0.2
            })
            .collect();
        for sound in [hiss, vec![0.0; 96_000]] {
            let sung = melody(&sound).iter().filter(|hz| **hz > 0.0).count();
            assert!(sung < 10, "{sung}");
        }
    }

    #[test]
    fn it_counts_syllables() {
        // Four a second for five seconds.
        let sound: Vec<f32> = buzz(|_| 110.0, 5.0)
            .iter()
            .enumerate()
            .map(|(i, s)| s * (0.05 + (std::f32::consts::PI * 4.0 * i as f32 / SAMPLE_RATE).sin().powi(2)))
            .collect();
        let count = syllables(&sound, &melody(&sound));
        assert!((19..=21).contains(&count), "{count}");
    }
}
