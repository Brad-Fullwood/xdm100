//! Compare positions using the voice at each position. A quieter keyboard
//! alone tells us little if moving the boom also made the voice quieter.
use super::levels::{Advice, INTERRUPTED, NEAR_LIMIT, Report, Run, Trace, bins, sorted};
use crate::history::FLOOR;
use std::time::{Duration, Instant};
use xdm100_core::ipc::Meters;

pub(super) const LENGTH: Duration = Duration::from_secs(5);
const SECOND: usize = bins(Duration::from_secs(1));
pub(super) type Sample = Trace<{ bins(LENGTH) }>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Source {
    Typing,
    Speakers,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Problem {
    Faint,
    Brief,
    Frozen,
    Overload,
}

#[derive(Clone, Copy, Debug)]
struct Pickup {
    mic: f32,
    studio: Option<f32>,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Reading {
    pub sound: f32,
    pub voice: f32,
}

impl Reading {
    /// Below the display floor we can only give a lower bound on the gap.
    pub fn gap(self) -> f32 {
        self.voice - self.sound.max(FLOOR)
    }
}

#[derive(Clone, Copy)]
pub(super) struct Position {
    pub report: Report,
    sounds: [Option<Pickup>; 2],
}

impl Position {
    fn new(report: Report) -> Self {
        Self {
            report,
            sounds: [None; 2],
        }
    }

    pub fn has(&self, source: Source) -> bool {
        self.sounds[source as usize].is_some()
    }

    pub fn mic(&self, source: Source) -> Option<Reading> {
        let pickup = self.sounds[source as usize]?;
        Some(Reading {
            voice: self.report.mic.speech,
            sound: pickup.mic,
        })
    }

    pub fn studio(&self, source: Source) -> Option<Reading> {
        let [input, output] = self.report.studio?;
        if self.report.advice.studio_warning() || input.peak >= NEAR_LIMIT {
            return None;
        }
        let pickup = self.sounds[source as usize]?;
        Some(Reading {
            voice: output.speech,
            sound: pickup.studio?,
        })
    }
}

pub(super) enum Stage {
    Ready(Option<Advice>),
    Stopped(&'static str),
    Voice(Box<Run>),
    Board(Position, Option<Problem>),
    Noise(Position, Box<Sample>),
}

pub(super) struct Desk {
    pub first: Option<Position>,
    pub source: Source,
    pub stage: Stage,
}

#[derive(Clone, Copy)]
pub(super) enum Action {
    Read,
    Select(Source),
    Measure,
    Cancel,
    Move,
    Back,
}

pub(super) fn usable(report: Report) -> bool {
    // Studio can lift a quiet input into range or push a good one too high.
    // Either way we still have a clear line to compare at the mic.
    report.mic_in_range || matches!(report.advice, Advice::StudioGood | Advice::QuietEnding { .. })
}

impl Desk {
    pub fn new(report: Option<Report>) -> Self {
        let stage = match report.filter(|&r| usable(r)) {
            Some(r) => Stage::Board(Position::new(r), None),
            None => Stage::Ready(None),
        };
        Self {
            first: None,
            source: Source::Typing,
            stage,
        }
    }

    pub fn running(&self) -> bool {
        matches!(self.stage, Stage::Voice(_) | Stage::Noise(..))
    }

    pub fn interrupt(&mut self, why: &'static str) {
        if self.first.is_some() || !matches!(self.stage, Stage::Ready(None) | Stage::Stopped(_)) {
            self.first = None;
            self.stage = Stage::Stopped(why);
        }
    }

    pub fn stalled(&self, now: Instant) -> bool {
        match &self.stage {
            Stage::Voice(run) => run.stalled(now),
            Stage::Noise(_, sample) => sample.stalled(now),
            _ => false,
        }
    }

    pub fn act(&mut self, action: Action, now: Instant, studio: bool) {
        use Action::*;
        use Stage::*;
        self.stage = match (&self.stage, action) {
            (Ready(_) | Stopped(_), Read) => Voice(Box::new(Run::new(now, studio))),
            (Voice(_), Cancel) => Ready(None),
            (Board(pos, _), Select(source)) if self.first.is_none_or(|a| a.has(source)) => {
                self.source = source;
                Board(*pos, None)
            }
            (Board(pos, _), Measure) => Noise(*pos, Box::new(Sample::new(now, studio))),
            (Noise(pos, _), Cancel) => Board(*pos, None),
            (Board(pos, _), Move) if pos.has(self.source) => {
                // Repeating B must never silently promote it to the reference.
                self.first.get_or_insert(*pos);
                Ready(None)
            }
            (Ready(_) | Board(..), Back) => match self.first.take() {
                Some(first) => Board(first, None),
                None => return,
            },
            _ => return,
        };
    }

    pub fn hear(&mut self, at: Instant, meters: &Meters) -> Result<(), &'static str> {
        match &mut self.stage {
            Stage::Voice(run) => {
                if let Some(report) = run.hear(at, meters)? {
                    self.stage = if usable(report) {
                        Stage::Board(Position::new(report), None)
                    } else {
                        Stage::Ready(Some(report.advice))
                    };
                }
            }
            Stage::Noise(pos, sample) => {
                if sample.finished(at, meters)? {
                    // Ignore the first second while the hand leaves the mouse.
                    let values = sorted(&sample.peaks[SECOND..]).ok_or(INTERRUPTED)?;
                    let problem = match pickup(self.source, pos.report.mic.room, sample, &values) {
                        Ok(result) => {
                            pos.sounds[self.source as usize] = Some(result);
                            None
                        }
                        Err(problem) => Some(problem),
                    };
                    self.stage = Stage::Board(*pos, problem);
                }
            }
            _ => {}
        }
        Ok(())
    }
}

fn typical(source: Source, peaks: &[Option<f32>], values: &[f32]) -> f32 {
    // Compare speech from speakers with the same statistic as the spoken line.
    if source == Source::Speakers {
        return values[values.len() * 4 / 5];
    }
    // A tap can straddle two bins or two seconds. Find the highest level
    // reached on three separate occasions, at least half a second apart.
    // Taking the earliest qualifying tap leaves the most room for the rest.
    let reached_three_times = |&level: &f32| {
        let mut next = 0;
        let mut count = 0;
        for (i, reading) in peaks.iter().enumerate() {
            if i >= next && reading.is_some_and(|v| v >= level) {
                count += 1;
                if count == 3 {
                    return true;
                }
                next = i + bins(Duration::from_millis(500));
            }
        }
        false
    };
    let end = values.partition_point(reached_three_times);
    values[end.saturating_sub(1)]
}

fn pickup(source: Source, room: f32, sample: &Sample, values: &[f32]) -> Result<Pickup, Problem> {
    let peaks = &sample.peaks[SECOND..];
    let mic = typical(source, peaks, values);
    let audible = room.max(FLOOR) + 4.;
    let peak = values[values.len() - 1];
    if peak >= NEAR_LIMIT {
        return Err(Problem::Overload);
    }
    if mic < audible && values[values.len() * 4 / 5] < audible {
        return Err(Problem::Faint);
    }
    // A knock on an otherwise steady fan mustn't turn it into typing.
    if mic >= audible && mic - values[values.len() / 10] < 0.5 {
        return Err(Problem::Frozen);
    }
    let active = peaks
        .chunks(SECOND)
        .filter(|second| second.iter().flatten().any(|&v| v >= audible))
        .count();
    if mic < audible || active < 3 {
        return Err(Problem::Brief);
    }
    let studio = sample.studio.as_ref().and_then(|[input, output]| {
        let before = sorted(&input[SECOND..])?;
        let after = sorted(&output[SECOND..])?;
        // A gate may silence a real input. Missing, stuck or overloaded
        // meters cannot establish how much sound got through.
        let sound = typical(source, &output[SECOND..], &after);
        if typical(source, &input[SECOND..], &before) < FLOOR
            || *before.last()? >= NEAR_LIMIT
            || *after.last()? >= NEAR_LIMIT
            || before.first() == before.last()
            || (sound >= FLOOR && after.first() == after.last())
        {
            return None;
        }
        Some(sound)
    });
    Ok(Pickup { mic, studio })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meter(db: f32) -> Meters {
        Meters {
            output: 10f32.powf(db / 20.),
            ..Meters::default()
        }
    }

    fn read(desk: &mut Desk, db: f32, studio: bool) {
        let now = Instant::now();
        desk.act(Action::Read, now, studio);
        for i in 1u64..=160 {
            let mut m = meter(if i < 40 {
                -58.
            } else if i % 12 < 4 {
                -42.
            } else if i.is_multiple_of(22) {
                db + 4.
            } else {
                db
            });
            if studio {
                m.studio.peaks = [m.output, m.output * 1.2];
            }
            desk.hear(now + Duration::from_millis(i * 50), &m).unwrap();
        }
    }

    fn measure(desk: &mut Desk, make: impl Fn(u64) -> Meters) -> (Position, Option<Problem>) {
        let now = Instant::now();
        desk.act(Action::Measure, now, true);
        for i in 1..=100 {
            desk.hear(now + Duration::from_millis(i * 50), &make(i)).unwrap();
        }
        let Stage::Board(pos, problem) = desk.stage else {
            panic!("no board")
        };
        (pos, problem)
    }

    fn taps(i: u64) -> Meters {
        meter(if i.is_multiple_of(5) { -33. } else { -58. })
    }

    #[test]
    fn a_slow_typist_gets_the_same_result_either_side_of_a_bin_boundary() {
        let mut desk = Desk::new(None);
        read(&mut desk, -16., true);
        for offset in 0..20 {
            let (pos, problem) = measure(&mut desk, |i| {
                let mut m = meter(match (i + offset) % 20 {
                    0 | 1 => -33.,
                    2 => -51.,
                    _ => -58.,
                });
                m.studio.peaks = [m.output, m.output * 0.1];
                m
            });
            assert_eq!(problem, None);
            assert_eq!(pos.mic(Source::Typing).unwrap().sound.round(), -33.);
            assert_eq!(pos.studio(Source::Typing).unwrap().sound.round(), -53.);
        }
        let (pos, problem) = measure(&mut desk, |i| meter(-34. + (i % 5) as f32 / 10.));
        assert_eq!(problem, Some(Problem::Frozen));
        assert_eq!(pos.mic(Source::Typing).unwrap().sound.round(), -33.);
    }

    #[test]
    fn two_knocks_across_second_boundaries_are_neither_typing_nor_a_change_in_pickup() {
        let mut desk = Desk::new(None);
        read(&mut desk, -16., false);
        let knock = |i, otherwise| match i {
            39..=41 | 59..=61 => meter(-8.),
            _ => otherwise,
        };
        let (pos, why) = measure(&mut desk, |i| knock(i, taps(i)));
        assert_eq!(why, None);
        assert_eq!(pos.mic(Source::Typing).unwrap().sound.round(), -33.);
        assert_eq!(measure(&mut desk, |i| knock(i, meter(-58.))).1, Some(Problem::Faint));
        assert_eq!(measure(&mut desk, |i| knock(i, meter(-29.))).1, Some(Problem::Frozen));
    }

    #[test]
    fn a_hand_moving_to_the_keyboard_and_the_last_sample_are_outside_the_test() {
        let mut desk = Desk::new(None);
        read(&mut desk, -16., false);
        let (pos, problem) = measure(&mut desk, |i| if i < 20 || i == 100 { meter(0.) } else { taps(i) });
        assert_eq!(problem, None);
        let keys = pos.mic(Source::Typing).unwrap();
        assert_eq!(keys.gap().round(), 17.);
        assert!(pos.studio(Source::Typing).is_none());
        assert!(!pos.has(Source::Speakers));
    }

    #[test]
    fn a_retry_cannot_replace_a_reading_with_a_click_silence_or_a_stuck_meter() {
        let mut desk = Desk::new(None);
        read(&mut desk, -16., false);
        assert_eq!(measure(&mut desk, taps).1, None);
        for problem in [Problem::Faint, Problem::Frozen, Problem::Brief, Problem::Overload] {
            let (pos, why) = measure(&mut desk, |i| match problem {
                Problem::Faint => meter(if i == 71 { -10. } else { -56. }),
                Problem::Frozen => meter(-25.),
                Problem::Brief => meter(if (40..55).contains(&i) { -29. } else { -58. }),
                Problem::Overload => meter(if i == 50 { -0.5 } else { -39. }),
            });
            assert_eq!(why, Some(problem));
            assert_eq!(pos.mic(Source::Typing).unwrap().gap().round(), 17.);
        }
    }

    #[test]
    fn studio_silence_is_a_bound_and_missing_or_frozen_studio_is_unknown() {
        let mut desk = Desk::new(None);
        read(&mut desk, -16., true);
        for output in [None, Some(0.06), Some(0.)] {
            let (pos, _) = measure(&mut desk, |i| {
                let mut m = taps(i);
                if let Some(peak) = output {
                    m.studio.peaks = [m.output, peak];
                }
                m
            });
            let studio = pos.studio(Source::Typing);
            if output == Some(0.) {
                let row = studio.unwrap();
                assert!(row.sound < FLOOR);
                assert_eq!(row.gap(), row.voice - FLOOR);
            } else {
                assert!(studio.is_none());
            }
            assert!(pos.has(Source::Typing));
        }
    }

    #[test]
    fn a_peak_at_the_limit_on_either_studio_meter_only_removes_that_comparison() {
        let mut desk = Desk::new(None);
        read(&mut desk, -16., true);
        for point in 0..2 {
            let (pos, why) = measure(&mut desk, |i| {
                let mut m = taps(i);
                m.studio.peaks = [m.output, m.output * 0.1];
                if i == 50 {
                    m.studio.peaks[point] = 0.999;
                }
                m
            });
            assert_eq!(why, None);
            assert_eq!(pos.mic(Source::Typing).unwrap().gap().round(), 17.);
            assert!(pos.studio(Source::Typing).is_none());
        }
    }

    #[test]
    fn moving_both_voice_and_typing_down_by_six_db_gains_nothing() {
        let mut desk = Desk::new(None);
        read(&mut desk, -16., false);
        let (a, _) = measure(&mut desk, taps);
        desk.act(Action::Move, Instant::now(), false);
        read(&mut desk, -22., false);
        let (b, _) = measure(&mut desk, |i| meter(if i.is_multiple_of(5) { -39. } else { -58. }));
        let gap = |pos: Position| pos.mic(Source::Typing).unwrap().gap();
        assert!((gap(a) - gap(b)).abs() < 0.01);
    }

    #[test]
    fn compare_like_with_like_and_never_reuse_the_first_voice_for_the_new_position() {
        let mut desk = Desk::new(None);
        let act = |desk: &mut Desk, action| desk.act(action, Instant::now(), false);
        read(&mut desk, -16., false);
        measure(&mut desk, taps);
        act(&mut desk, Action::Select(Source::Speakers));
        let (a, _) = measure(&mut desk, |i| meter(-25. + (i % 4) as f32));
        assert_eq!(a.mic(Source::Speakers).unwrap().gap().round(), 6.);
        act(&mut desk, Action::Move);
        read(&mut desk, -22., false);
        act(&mut desk, Action::Select(Source::Typing));
        let (b, _) = measure(&mut desk, taps);
        assert_eq!(b.mic(Source::Typing).unwrap().gap().round(), 11.);
        assert!(!b.has(Source::Speakers));
        act(&mut desk, Action::Move);
        assert_eq!(desk.first.unwrap().mic(Source::Typing).unwrap().gap().round(), 17.);
        read(&mut desk, -60., false);
        assert!(matches!(desk.stage, Stage::Ready(Some(Advice::NoSpeech))));
        act(&mut desk, Action::Back);
        let Stage::Board(pos, _) = desk.stage else { panic!() };
        assert!(pos.has(Source::Speakers) && pos.has(Source::Typing));
        assert!(desk.first.is_none());
    }

    #[test]
    fn expired_invalid_and_sparse_streams_cannot_finish_a_desk_test() {
        for case in 0..3 {
            let mut desk = Desk::new(None);
            read(&mut desk, -16., false);
            let start = Instant::now();
            desk.act(Action::Measure, start, false);
            let sample = |t| start + Duration::from_millis(t);
            assert!(desk.stalled(sample(501)));
            let result = match case {
                0 => desk.hear(sample(501), &taps(1)),
                1 => desk.hear(sample(50), &meter(f32::NAN)),
                _ => (1..=25).try_for_each(|i| desk.hear(sample(i * 200), &taps(i))),
            };
            assert_eq!(result, Err(INTERRUPTED));
            desk.act(Action::Cancel, start, false);
            assert!(matches!(desk.stage, Stage::Board(pos, None) if !pos.has(Source::Typing)));
        }
    }
}
