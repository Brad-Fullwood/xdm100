//! Timed peaks from the XDM-100 and Studio. No audio, device writes or wall-clock timestamps.
use crate::{controls::decibels, header::GOOD, history};
use std::time::{Duration, Instant};
use xdm100_core::ipc::Meters;

pub(super) const QUIET: Duration = Duration::from_secs(2);
pub(super) const TOTAL: Duration = Duration::from_secs(8);
pub(super) const NEAR_LIMIT: f32 = -1.;
const GAP: Duration = Duration::from_millis(500);
const BUCKET_MS: usize = 100;
pub(super) const fn bins(time: Duration) -> usize {
    time.as_millis() as usize / BUCKET_MS
}
pub(super) const ROOM: usize = bins(QUIET);
const COUNT: usize = bins(TOTAL);
type Peaks = [Option<f32>; COUNT];

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Advice {
    NoSpeech,
    Background,
    Quiet,
    NearLimit,
    Loud,
    Good,
    StudioMissing,
    StudioQuiet,
    StudioLoud,
    StudioBackground,
    StudioGood,
    QuietEnding {
        bins: [usize; 2],
        levels: [f32; 2],
        drop_db: Option<i32>,
        check_studio: bool,
    },
}

impl Advice {
    pub fn studio_warning(self) -> bool {
        matches!(self, Self::StudioQuiet | Self::StudioLoud | Self::StudioBackground)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Levels {
    pub room: f32,
    pub speech: f32,
    pub peak: f32,
    quiet: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Report {
    pub mic: Levels,
    pub mic_in_range: bool,
    pub studio: Option<[Levels; 2]>,
    pub advice: Advice,
}

fn add(bin: &mut Option<f32>, db: f32) {
    *bin = Some(bin.map_or(db, |old| old.max(db)));
}

pub(super) fn sorted(bins: &[Option<f32>]) -> Option<Vec<f32>> {
    let mut values: Vec<_> = bins.iter().flatten().copied().collect();
    if values.len() * 5 < bins.len() * 4 {
        return None;
    }
    values.sort_by(f32::total_cmp);
    Some(values)
}

fn levels(peaks: &Peaks) -> Option<Levels> {
    let room = sorted(&peaks[..ROOM])?;
    let words = sorted(&peaks[ROOM..])?;
    // Ignore a click as the check starts. Use the louder fifth for words, as in History.
    Some(Levels {
        room: room[room.len() * 3 / 4],
        speech: words[words.len() * 4 / 5],
        peak: words[words.len() - 1],
        quiet: words[words.len() / 10],
    })
}

/// History::loudness follows a rolling window. Each prompt needs a fixed interval
/// starting at the button press, and gaps in the stream must not count as silence.
pub(super) struct Trace<const N: usize> {
    start: Instant,
    last: Instant,
    pub peaks: [Option<f32>; N],
    pub studio: Option<[[Option<f32>; N]; 2]>,
}

impl<const N: usize> Trace<N> {
    pub fn new(start: Instant, studio: bool) -> Self {
        Self {
            start,
            last: start,
            peaks: [None; N],
            studio: studio.then_some([[None; N]; 2]),
        }
    }

    pub fn elapsed(&self) -> Duration {
        self.last.duration_since(self.start)
    }

    pub fn stalled(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.last) > GAP
    }

    /// Each 100 ms interval counts once. The first reading past the end
    /// finishes the trace without contributing to it.
    pub fn finished(&mut self, at: Instant, meters: &Meters) -> Result<bool, &'static str> {
        if at <= self.last {
            return Ok(false);
        }
        if self.stalled(at)
            || Instant::now().saturating_duration_since(at) > GAP
            || !(0.0..=1.0).contains(&meters.output)
        {
            return Err(INTERRUPTED);
        }
        self.last = at;
        let i = bins(self.elapsed());
        if i >= N {
            return Ok(true);
        }
        add(&mut self.peaks[i], decibels(meters.output));
        // The USB meter has its own timing and may precede a software gate. Only
        // Studio's own pair measures both ends of the same processing pass.
        let pair = meters.studio.peaks;
        if let Some(tracks) = &mut self.studio
            && (pair != [0.; 2] || !meters.studio.before.is_empty())
            && pair.iter().all(|v| (0.0..=1.0).contains(v))
        {
            for (track, peak) in tracks.iter_mut().zip(pair) {
                add(&mut track[i], decibels(peak));
            }
        }
        Ok(false)
    }
}

pub(super) struct Run {
    pub trace: Trace<COUNT>,
    line: Vec<(Duration, f32)>,
}

impl Run {
    pub fn new(start: Instant, studio: bool) -> Self {
        Self {
            trace: Trace::new(start, studio),
            line: Vec::new(),
        }
    }

    pub fn elapsed(&self) -> Duration {
        self.trace.elapsed()
    }

    pub fn stalled(&self, now: Instant) -> bool {
        self.trace.stalled(now)
    }

    pub fn hear(&mut self, at: Instant, meters: &Meters) -> Result<Option<Report>, &'static str> {
        if self.trace.finished(at, meters)? {
            return self.report().map(Some);
        }
        let elapsed = self.elapsed();
        // The meter normally arrives every 50 ms. Keep dips between the chart's
        // peaks, without counting a backlog delivered all at once as steady sound.
        if elapsed >= QUIET
            && self
                .line
                .last()
                .is_none_or(|(t, _)| elapsed - *t >= Duration::from_millis(25))
        {
            self.line.push((elapsed, decibels(meters.output)));
        }
        Ok(None)
    }

    fn report(&self) -> Result<Report, &'static str> {
        let mic = levels(&self.trace.peaks).ok_or(INTERRUPTED)?;
        let studio = self.trace.studio.as_ref().and_then(|[before, after]| {
            let before = levels(before)?;
            let after = levels(after)?;
            // A positive reading stuck on either side is inconclusive. A silent
            // output with a moving input is useful evidence of a lost line.
            if before.speech < history::FLOOR
                || before.peak == before.quiet
                || (after.peak >= history::FLOOR && after.peak == after.quiet)
            {
                return None;
            }
            Some([before, after])
        });
        let mic_advice = self.mic_advice(mic);
        let advice = match (mic_advice, studio) {
            // Processing can bring a quiet mic into range. It cannot undo clipping
            // or turn a reading without a clear line into a useful voice test.
            (Advice::Good | Advice::Quiet, Some([_, after])) => {
                if after.peak > GOOD[1] {
                    Advice::StudioLoud
                } else if after.speech < GOOD[0] {
                    Advice::StudioQuiet
                } else if after.speech - after.room < 12.0 {
                    Advice::StudioBackground
                } else {
                    Advice::StudioGood
                }
            }
            (Advice::Good, None) if self.trace.studio.is_some() => Advice::StudioMissing,
            (advice, _) => advice,
        };
        // A good overall level can hide a soft ending. Keep any stronger warning.
        let ending = match (advice, studio, &self.trace.studio) {
            (Advice::Good, _, _) => quiet_ending(&self.trace.peaks, &self.trace.peaks, mic),
            (Advice::StudioGood, Some([input, _]), Some([before, after])) => quiet_ending(before, after, input),
            _ => None,
        };
        Ok(Report {
            mic,
            mic_in_range: mic_advice == Advice::Good,
            studio,
            advice: ending.unwrap_or(advice),
        })
    }

    fn mic_advice(
        &self,
        Levels {
            room,
            speech,
            peak,
            quiet,
        }: Levels,
    ) -> Advice {
        // Quick key taps can fill every chart bar. A syllable usually stays
        // audible for several readings. A level meter cannot identify voices.
        let audible = (room + 6.0).max(speech - 12.0);
        let sustained = self
            .line
            .windows(3)
            .filter(|run| run[2].0 - run[0].0 <= Duration::from_millis(250) && run.iter().all(|&(_, db)| db > audible))
            .count();
        if speech < -50.0 {
            Advice::NoSpeech
        } else if speech - room < 12.0 {
            Advice::Background
        } else if speech - quiet < 4.0 || sustained < 8 {
            Advice::NoSpeech
        } else if peak >= NEAR_LIMIT {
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
        }
    }
}

/// Compare the first and last thirds of sustained sound. The fixed six-second
/// prompt usually has silence left over, so the last second alone is misleading.
fn quiet_ending(before: &Peaks, after: &Peaks, input: Levels) -> Option<Advice> {
    // Select intervals from the input even if processing removes the ending.
    // An isolated bar (for example a key press after speaking) doesn't count.
    let threshold = (input.room + 10.).max(input.speech - 20.);
    let audible = |i: usize| (ROOM..COUNT).contains(&i) && before[i].is_some_and(|db| db >= threshold);
    let active: Vec<_> = (ROOM..COUNT)
        .filter(|&i| audible(i) && (audible(i - 1) || audible(i + 1)))
        .filter_map(|i| Some((i, [before[i]?, after[i]?])))
        .collect();
    let n = (active.len() / 3).min(12);
    if n < 6 {
        return None;
    }
    let first = &active[..n];
    let last = &active[active.len() - n..];
    // Require at least 600 ms at each end, without stitching together widely
    // separated bursts. The pause between sentences can be longer.
    if [first, last].iter().any(|part| part[n - 1].0 - part[0].0 >= 2 * n) {
        return None;
    }
    let louder = |part: &[(usize, [f32; 2])], channel: usize| {
        let mut values: Vec<_> = part.iter().map(|(_, pair)| pair[channel]).collect();
        values.sort_by(f32::total_cmp);
        values[values.len() * 2 / 3]
    };
    let start = louder(first, 1);
    let end = louder(last, 1);
    let drop = start - end;
    if start < history::FLOOR || drop < 6. {
        return None;
    }
    let input_end = louder(last, 0);
    let input_drop = louder(first, 0) - input_end;
    Some(Advice::QuietEnding {
        bins: [last[0].0, last[n - 1].0 + 1],
        levels: [input_end, end],
        drop_db: (end >= history::FLOOR).then(|| drop.round() as i32),
        check_studio: drop - input_drop >= 3.,
    })
}

pub(super) const INTERRUPTED: &str = "The mic meter stopped updating. Check the USB connection and try again.";

#[cfg(test)]
mod tests {
    use super::*;

    fn reading(output: f32) -> Meters {
        Meters {
            output,
            ..Meters::default()
        }
    }

    fn measure(db: impl Fn(usize) -> f32) -> Report {
        let start = Instant::now();
        let mut run = Run::new(start, false);
        for i in 1..160 {
            assert_eq!(
                run.hear(
                    start + Duration::from_millis(i * 50),
                    &reading(10f32.powf(db(i as usize) / 20.0))
                ),
                Ok(None)
            );
        }
        run.hear(start + TOTAL, &reading(1.0)).unwrap().unwrap()
    }

    fn phrase(i: usize, high: f32) -> f32 {
        match i / 4 % 8 {
            0 | 4 => high - 23.0,
            1 => high + 2.0,
            _ => high,
        }
        .min(0.)
    }

    fn studio_run(voice: f32, pair: impl Fn(usize, f32) -> [f32; 2]) -> Report {
        let start = Instant::now();
        let mut run = Run::new(start, true);
        for i in 1..160 {
            let db = if i < 40 { -55. } else { phrase(i, voice) };
            let mut meters = reading(10f32.powf(db / 20.));
            meters.studio.peaks = pair(i, meters.output);
            let at = start + Duration::from_millis(i as u64 * 50);
            assert_eq!(run.hear(at, &meters), Ok(None));
        }
        run.hear(start + TOTAL, &reading(1.)).unwrap().unwrap()
    }

    #[test]
    fn finds_a_sustained_drop_even_when_the_speaker_finishes_early() {
        let line = |end| {
            measure(|i| match i {
                50..90 => phrase(i, -14.),
                90..116 => phrase(i, end),
                150 => -10., // one key tap after the line
                _ => -58.,
            })
        };
        assert_eq!(line(-14.).advice, Advice::Good);
        assert_eq!(line(-17.).advice, Advice::Good);
        let Advice::QuietEnding {
            bins,
            levels,
            drop_db,
            check_studio,
        } = line(-24.).advice
        else {
            panic!("missed the quiet ending");
        };
        assert_eq!(drop_db, Some(10));
        assert_eq!(levels.map(f32::round), [-24.; 2]);
        assert!(!check_studio);
        assert!(bins[0] >= 45 && bins[1] <= 58);
    }

    #[test]
    fn a_pause_one_soft_syllable_or_a_short_line_is_not_a_fade() {
        for (start, end) in [(52, 84), (52, 132), (52, 160)] {
            let report = measure(|i| {
                if !(start..end).contains(&i) || (88..106).contains(&i) {
                    -57.
                } else {
                    phrase(i, if i >= end - 4 { -27. } else { -14. })
                }
            });
            assert!(!matches!(report.advice, Advice::QuietEnding { .. }));
        }
    }

    #[test]
    fn only_warn_for_the_ending_that_leaves_studio_and_keep_stronger_advice() {
        let compare =
            |input, output| studio_run(-14., |i, v| if i < 118 { [v, v] } else { [v * input, v * output] }).advice;
        assert_eq!(compare(0.25, 1.), Advice::StudioGood);
        assert!(matches!(
            compare(0.25, 0.25),
            Advice::QuietEnding {
                check_studio: false,
                ..
            }
        ));
        assert!(matches!(
            compare(1., 0.25),
            Advice::QuietEnding {
                drop_db: Some(12),
                check_studio: true,
                ..
            }
        ));
        assert!(matches!(
            compare(1., 0.),
            Advice::QuietEnding {
                drop_db: None,
                check_studio: true,
                ..
            }
        ));
        let loud = studio_run(-7., |i, v| [v, if i < 118 { v } else { v * 0.1 }]);
        assert_eq!(loud.advice, Advice::Loud);
    }

    #[test]
    fn compare_the_same_studio_frames_even_when_the_usb_meter_differs() {
        // A different input level, then stronger noise removal during the quiet part.
        let report = studio_run(-13., |i, peak| [peak * 0.5, peak * if i < 40 { 0.05 } else { 0.4 }]);
        let [before, after] = report.studio.unwrap();
        assert_eq!(report.advice, Advice::StudioGood);
        assert_eq!(report.mic.speech.round(), -13.);
        assert_eq!(before.speech.round(), -19.);
        assert_eq!(after.speech.round(), -21.);
        assert_eq!((after.room - before.room).round(), -20.);
        assert_eq!((after.peak - before.peak).round(), -2.);
    }

    #[test]
    fn judge_the_processed_line_but_keep_mic_warnings() {
        for (voice, factor, expected) in [
            (-13., 0.1, Advice::StudioQuiet),
            (-13., 0., Advice::StudioQuiet),
            (-13., 2.5, Advice::StudioLoud),
            (-32., 4., Advice::StudioGood),
            (-32., 1., Advice::StudioQuiet),
            (-6., 0.2, Advice::Loud),
            (-1., 0.2, Advice::NearLimit),
            (-60., 100., Advice::NoSpeech),
        ] {
            let report = studio_run(voice, |_, v| [v, v * factor]);
            assert_eq!(report.advice, expected, "{voice}, {factor}");
            assert_eq!(report.mic_in_range, voice == -13.);
        }
        let noisy = studio_run(-16., |i, v| [v, if i < 40 { 0.1 } else { v }]);
        assert_eq!(noisy.advice, Advice::StudioBackground);
        assert!(noisy.mic_in_range);
    }

    #[test]
    fn reject_frozen_missing_and_unpaired_studio_readings_without_losing_the_mic() {
        for missing in [
            [0., 0.],
            [0.2, 0.2],
            [0.1, f32::NAN],
            [f32::INFINITY, 0.],
            [0., -1.],
            [1.1, 0.],
        ] {
            let report = studio_run(-15., |_, _| missing);
            assert!(report.studio.is_none());
            assert_eq!(report.advice, Advice::StudioMissing);
            assert_eq!(report.mic.speech.round(), -15.);
        }
        // Losing ten of the forty room updates removes five distinct bins.
        for (range, enough) in [(2..10, true), (2..12, false), (40..64, true), (40..66, false)] {
            let report = studio_run(-14., |i, v| if range.contains(&i) { [v, f32::NAN] } else { [v, v] });
            assert_eq!(report.studio.is_some(), enough, "{range:?}");
        }
        assert_eq!(studio_run(-1., |_, _| [0., 0.]).advice, Advice::NearLimit);
    }

    #[test]
    fn a_stuck_output_during_the_line_cannot_earn_a_green_result() {
        let report = studio_run(-15., |i, v| [v, if i < 40 { v } else { 0.1 }]);
        assert_eq!(report.advice, Advice::StudioMissing);
        assert!(report.studio.is_none());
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
        let mic = report.mic;
        for (got, want) in [(mic.room, -53.), (mic.speech, -16.), (mic.peak, -8.)] {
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
        let mut run = Run::new(start, false);
        assert_eq!(run.hear(start - Duration::from_millis(5), &reading(1.)), Ok(None));
        assert_eq!(run.elapsed(), Duration::ZERO);
        assert!(run.stalled(start + Duration::from_secs(1)));
        assert_eq!(run.hear(start + Duration::from_secs(1), &reading(0.)), Err(INTERRUPTED));
        let old = start - Duration::from_secs(2);
        assert_eq!(
            Run::new(old, false).hear(old + Duration::from_millis(50), &reading(0.1)),
            Err(INTERRUPTED)
        );
        for peak in [-0.1, 1.01, f32::NAN, f32::INFINITY] {
            assert!(
                Run::new(start, false)
                    .hear(start + Duration::from_millis(50), &reading(peak))
                    .is_err()
            );
        }
        let mut sparse = Run::new(start, false);
        for i in 1..20 {
            assert_eq!(
                sparse.hear(start + Duration::from_millis(i * 400), &reading(0.2)),
                Ok(None)
            );
        }
        assert_eq!(sparse.hear(start + TOTAL, &reading(0.2)), Err(INTERRUPTED));
    }
}
