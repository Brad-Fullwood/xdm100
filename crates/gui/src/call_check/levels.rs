//! Timed peaks from the XDM-100's own meter. No audio, device writes or wall-clock timestamps.
use crate::{controls::decibels, header::GOOD};
use std::time::{Duration, Instant};

pub(super) const QUIET: Duration = Duration::from_secs(2);
pub(super) const TOTAL: Duration = Duration::from_secs(8);
const GAP: Duration = Duration::from_millis(500);
const BUCKET_MS: usize = 100;
pub(super) const ROOM: usize = QUIET.as_millis() as usize / BUCKET_MS;
const COUNT: usize = TOTAL.as_millis() as usize / BUCKET_MS;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Advice {
    NoSpeech,
    Background,
    Quiet,
    NearLimit,
    Loud,
    Good,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Report {
    pub room: f32,
    pub speech: f32,
    pub peak: f32,
    pub advice: Advice,
}

/// History::loudness follows a rolling window. Here the two prompts need distinct intervals
/// starting at the button press, and gaps in the stream must not count as silence.
pub(super) struct Run {
    start: Instant,
    last: Instant,
    peaks: [Option<f32>; COUNT],
    line: Vec<(Duration, f32)>,
}

impl Run {
    pub fn new(start: Instant) -> Self {
        Self {
            start,
            last: start,
            peaks: [None; COUNT],
            line: Vec::new(),
        }
    }

    pub fn elapsed(&self) -> Duration {
        self.last.duration_since(self.start)
    }

    pub fn peaks(&self) -> &[Option<f32>] {
        &self.peaks
    }

    pub fn stalled(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.last) > GAP
    }

    /// Each 100 ms interval counts once, even if the socket delivered several updates together.
    pub fn hear(&mut self, at: Instant, peak: f32) -> Result<Option<Report>, &'static str> {
        if at <= self.last {
            return Ok(None);
        }
        if self.stalled(at) || Instant::now().saturating_duration_since(at) > GAP || !(0.0..=1.0).contains(&peak) {
            return Err(INTERRUPTED);
        }
        self.last = at;
        if self.elapsed() >= TOTAL {
            return self.report().map(Some);
        }
        let elapsed = self.elapsed();
        let i = elapsed.as_millis() as usize / BUCKET_MS;
        let db = decibels(peak);
        self.peaks[i] = Some(self.peaks[i].map_or(db, |old| old.max(db)));
        // The meter normally arrives every 50 ms. Keep dips between the chart's
        // peaks, without counting a backlog delivered all at once as steady sound.
        if elapsed >= QUIET
            && self
                .line
                .last()
                .is_none_or(|(t, _)| elapsed - *t >= Duration::from_millis(25))
        {
            self.line.push((elapsed, db));
        }
        Ok(None)
    }

    fn report(&self) -> Result<Report, &'static str> {
        let sorted = |bins: &[Option<f32>]| {
            let mut values: Vec<_> = bins.iter().flatten().copied().collect();
            if values.len() * 5 < bins.len() * 4 {
                return Err(INTERRUPTED);
            }
            values.sort_by(f32::total_cmp);
            Ok(values)
        };
        let room = sorted(&self.peaks[..ROOM])?;
        let words = sorted(&self.peaks[ROOM..])?;
        // Ignore a click as the check starts. Use the louder fifth for words, as in History.
        let room = room[room.len() * 3 / 4];
        let speech = words[words.len() * 4 / 5];
        let peak = words[words.len() - 1];
        let quiet = words[words.len() / 10];
        // Quick key taps can fill every chart bar. A syllable usually stays
        // audible for several readings. A level meter cannot identify voices.
        let audible = (room + 6.0).max(speech - 12.0);
        let sustained = self
            .line
            .windows(3)
            .filter(|run| run[2].0 - run[0].0 <= Duration::from_millis(250) && run.iter().all(|&(_, db)| db > audible))
            .count();
        let advice = if speech < -50.0 {
            Advice::NoSpeech
        } else if speech - room < 12.0 {
            Advice::Background
        } else if speech - quiet < 4.0 || sustained < 8 {
            Advice::NoSpeech
        } else if peak >= -1.0 {
            Advice::NearLimit
        } else if peak > GOOD[1] {
            Advice::Loud
        } else if peak - speech < 0.5 {
            // A steady machine can pause and resume, but its peaks scarcely vary.
            // Always warn about excessive levels first, even on a heavily limited mic.
            Advice::NoSpeech
        } else if speech < GOOD[0] {
            Advice::Quiet
        } else {
            Advice::Good
        };
        Ok(Report {
            room,
            speech,
            peak,
            advice,
        })
    }
}

pub(super) const INTERRUPTED: &str = "The mic meter stopped updating. Check the USB connection and try again.";

#[cfg(test)]
mod tests {
    use super::*;

    fn measure(db: impl Fn(usize) -> f32) -> Report {
        let start = Instant::now();
        let mut run = Run::new(start);
        for i in 1..160 {
            assert_eq!(
                run.hear(start + Duration::from_millis(i * 50), 10f32.powf(db(i as usize) / 20.0)),
                Ok(None)
            );
        }
        run.hear(start + TOTAL, 1.0).unwrap().unwrap()
    }

    fn phrase(i: usize, high: f32) -> f32 {
        match i / 4 % 8 {
            0 | 4 => high - 23.0,
            1 => high + 2.0,
            _ => high,
        }
        .min(0.)
    }

    #[test]
    fn only_the_requested_intervals_count() {
        let report = measure(|i| match i {
            1 => 0.0, // The click.
            2..40 => -53.0,
            40 => -8.0, // First speaking interval.
            _ => phrase(i, -16.0),
        });
        assert_eq!(report.advice, Advice::Good);
        for (got, want) in [(report.room, -53.), (report.speech, -16.), (report.peak, -8.)] {
            assert!((got - want).abs() < 0.01);
        }
    }

    #[test]
    fn silence_clicks_and_steady_noise_never_pass_as_a_voice() {
        assert_eq!(measure(|_| -120.0).advice, Advice::NoSpeech);
        assert_eq!(
            measure(|i| if i == 115 { -8.0 } else { -72.0 }).advice,
            Advice::NoSpeech
        );
        assert_eq!(measure(|i| if i < 40 { -65.0 } else { -18.0 }).advice, Advice::NoSpeech);
        assert_eq!(measure(|_| -26.0).advice, Advice::Background);
        for interval in [3, 7, 20] {
            let typing = measure(|i| if i >= 40 && i % interval == 0 { -12.0 } else { -62.0 });
            assert_eq!(typing.advice, Advice::NoSpeech);
        }
        let rattle = measure(|i| match i {
            0..50 => -62.,
            _ => [-16., -18., -14., -20., -44.][i % 5],
        });
        assert_eq!(rattle.advice, Advice::NoSpeech);
    }

    #[test]
    fn a_compressed_voice_can_leave_little_peak_variation() {
        let speech = measure(|i| if i < 40 { -65.0 } else { phrase(i, -10.7).min(-10.0) });
        assert_eq!(speech.advice, Advice::Good);
    }

    #[test]
    fn uneven_key_taps_can_fill_every_bar_without_sustaining_a_sound() {
        let hits = [-12., -17., -19., -20., -9., -16., -14., -23.];
        for gap in [2, 3, 4] {
            let taps = measure(|i| {
                if i >= 50 && i % gap == 0 {
                    hits[i / gap % hits.len()]
                } else {
                    -62.0
                }
            });
            assert_eq!(taps.advice, Advice::NoSpeech);
        }
    }

    #[test]
    fn advice_distinguishes_noise_distance_and_peaks() {
        for (room, voice, expected) in [
            (-29., -19., Advice::Background),
            (-63., -35., Advice::Quiet),
            (-67., -13., Advice::Good),
            (-60., -4., Advice::Loud),
            (-23., -0.5, Advice::NearLimit),
        ] {
            let report = measure(|i| if i < 40 { room } else { phrase(i, voice) });
            assert_eq!(report.advice, expected);
        }
        let report = measure(|i| match i {
            0..40 => -57.,
            55 => 0.,
            _ => phrase(i, -12.),
        });
        assert_eq!(report.advice, Advice::NearLimit);
    }

    #[test]
    fn a_pause_or_too_few_distinct_readings_is_not_a_measurement() {
        let start = Instant::now();
        let mut run = Run::new(start);
        assert_eq!(run.hear(start - Duration::from_millis(5), 1.), Ok(None));
        assert_eq!(run.elapsed(), Duration::ZERO);
        assert!(run.stalled(start + Duration::from_secs(1)));
        assert_eq!(run.hear(start + Duration::from_secs(1), 0.), Err(INTERRUPTED));
        let old = start - Duration::from_secs(2);
        assert_eq!(
            Run::new(old).hear(old + Duration::from_millis(50), 0.1),
            Err(INTERRUPTED)
        );
        for peak in [-0.1, 1.01, f32::NAN, f32::INFINITY] {
            assert!(Run::new(start).hear(start + Duration::from_millis(50), peak).is_err());
        }
        let mut sparse = Run::new(start);
        for i in 1..20 {
            assert_eq!(sparse.hear(start + Duration::from_millis(i * 400), 0.2), Ok(None));
        }
        assert_eq!(sparse.hear(start + TOTAL, 0.2), Err(INTERRUPTED));
    }
}
