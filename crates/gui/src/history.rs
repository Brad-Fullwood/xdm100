//! What the meters said over the last seconds, and the pictures drawn from it: levels that scroll by,
//! and the curve of a module that turns the voice down.
use crate::{controls::decibels, theme};
use gpui::{Bounds, Hsla, PathBuilder, Pixels, Point, Window, fill, point, px, size};
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};
use xdm100_core::{ipc::Meters, studio::spectrum_freq};

/// Seconds on screen.
pub const SPAN: f32 = 8.0;
/// Readings come every 50 ms. The newest is shown this much late, so that it slides in.
const LATE: f32 = 0.1;
/// The lowest level on screen, in dB. The top is 0.
pub const FLOOR: f32 = -66.0;

/// Levels in dB, before and after each stage.
#[derive(Clone, Copy)]
pub struct Reading {
    at: Instant,
    pub input: f32,
    pub gate: Option<[f32; 2]>,
    pub compressor: Option<[f32; 2]>,
    /// What the compressor took off, in dB. Its second level has the make-up in it, measured on the real mic.
    pub squeezed: f32,
    pub studio: [f32; 2],
    /// The loudest part of the notes that an S is made of.
    pub sharp: f32,
    pub clean: f32,
    pub deess: f32,
    pub steady: f32,
}

impl Reading {
    /// The plain mic and what apps get, at the same moment of the voice. The mic's own level is ahead of what the
    /// computer has done, so it stands in only while the computer does nothing.
    pub fn ends(&self) -> [f32; 2] {
        if self.studio[0] > -99.0 { self.studio } else { [self.input; 2] }
    }
}

#[derive(Default)]
pub struct History {
    readings: VecDeque<Reading>,
    minute: Minute,
    /// What the compressor adds back, in dB, while it is on.
    pub make_up: f32,
}

/// The loudest level in dB of each half second of the last minute, with when it began.
#[derive(Default)]
pub struct Minute(VecDeque<(Instant, f32)>);

impl Minute {
    pub fn hear(&mut self, level: f32, now: Instant) {
        match self.0.back_mut() {
            Some((began, loudest)) if now.saturating_duration_since(*began) < Duration::from_millis(500) => *loudest = loudest.max(level),
            _ => self.0.push_back((now, level)),
        }
        if self.0.len() > HALVES {
            self.0.pop_front();
        }
    }

    /// The newest last.
    pub fn levels(&self) -> Vec<f32> {
        self.0.iter().map(|(_, level)| *level).collect()
    }
}

/// How many half seconds are kept.
pub const HALVES: usize = 120;

/// What a step took off between two levels, in dB. Nothing is taken off silence.
pub fn taken([before, after]: [f32; 2]) -> f32 {
    if before < FLOOR { 0.0 } else { (before - after).max(0.0) }
}

impl History {
    pub fn clear(&mut self) {
        self.readings.clear();
        self.minute.0.clear();
    }

    /// Takes the meters that came at `now`.
    pub fn hear(&mut self, meters: &Meters, now: Instant) {
        // Readings are 50 ms apart, but a busy computer hands over several at once.
        let at = self.readings.back().map_or(now, |last| {
            let next = last.at + Duration::from_millis(50);
            if next > now + Duration::from_millis(250) {
                last.at + Duration::from_millis(10)
            } else if next > now {
                next - (next - now) / 10
            } else if now - next < Duration::from_millis(250) {
                next + (now - next) / 10
            } else {
                now
            }
        });
        let studio = &meters.studio;
        self.readings.push_back(Reading {
            at,
            input: decibels(meters.output),
            gate: meters.gate.map(|p| p.map(decibels)),
            compressor: meters.compressor.map(|p| p.map(decibels)),
            squeezed: meters.compressor.map_or(0.0, |p| {
                let [before, after] = p.map(decibels);
                taken([before, after - self.make_up])
            }),
            studio: studio.peaks.map(decibels),
            sharp: studio
                .before
                .iter()
                .enumerate()
                .filter(|(i, _)| (4500.0..11_000.0).contains(&spectrum_freq(*i)))
                .fold(-100.0, |top, (_, db)| top.max(*db)),
            clean: studio.clean,
            deess: studio.deess,
            steady: studio.steady,
        });
        self.minute.hear(decibels(meters.output), now);
        while self.readings.front().is_some_and(|r| now.saturating_duration_since(r.at) > Duration::from_secs_f32(SPAN + 1.0)) {
            self.readings.pop_front();
        }
    }

    /// The last `count` input levels as parts of full scale, newest last.
    pub fn latest(&self, count: usize) -> Vec<f32> {
        let from = self.readings.len().saturating_sub(count);
        self.readings.iter().skip(from).map(|r| 10f32.powf(r.input / 20.0)).collect()
    }

    /// The loudest level of each half second of the last minute, the newest last.
    pub fn minute(&self) -> Vec<f32> {
        self.minute.levels()
    }

    /// The most that a step did in the last moment. It stands long enough to be read, and agrees with the picture.
    pub fn most(&self, secs: f32, of: impl Fn(&Reading) -> f32) -> f32 {
        let since = Duration::from_secs_f32(secs);
        let recent = self.readings.iter().rev().take_while(|r| r.at.elapsed() < since);
        recent.map(of).fold(0.0, |most, now| if now.abs() > most.abs() { now } else { most })
    }

    /// The level that `part` of the readings on screen stay under, in dB. `None` without sound.
    pub fn under(&self, part: f32, of: impl Fn(&Reading) -> f32) -> Option<f32> {
        let mut levels: Vec<f32> = self.readings.iter().filter(|r| r.input > -90.0).map(of).collect();
        levels.sort_by(f32::total_cmp);
        levels.get((levels.len() as f32 * part) as usize).copied()
    }

    /// The level that most words have, in dB. The pauses between them do not count.
    pub fn words(&self, of: impl Fn(&Reading) -> f32) -> Option<f32> {
        let [loud, _] = self.loudness(SPAN)?;
        let mut words: Vec<f32> = self.readings.iter().filter(|r| r.input > loud - 24.0).map(of).collect();
        words.sort_by(f32::total_cmp);
        words.get(words.len() / 2).copied()
    }

    /// How far apart loud and soft words are, in dB, with the loudest and the softest tenth left out.
    pub fn spread(&self, of: impl Fn(&Reading) -> f32) -> Option<f32> {
        let [loud, _] = self.loudness(SPAN)?;
        let mut words: Vec<f32> = self.readings.iter().filter(|r| r.input > loud - 24.0).map(of).collect();
        words.sort_by(f32::total_cmp);
        let at = |part: usize| words.get(words.len() * part / 10).copied();
        Some(at(9)? - at(1)?)
    }

    /// How much of the time on screen every level had, in steps of 2 dB from the floor up, the most common one as 1.
    pub fn shares(&self, of: impl Fn(&Reading) -> f32) -> Vec<f32> {
        let mut counts = vec![0.0f32; (-FLOOR / 2.0) as usize];
        let top = counts.len() - 1;
        for r in &self.readings {
            counts[(((of(r) - FLOOR) / 2.0).max(0.0) as usize).min(top)] += 1.0;
        }
        // A lone reading beside an empty step would look like a comb.
        let soft: Vec<f32> = (0..=top).map(|i| counts[i.saturating_sub(1)] + 2.0 * counts[i] + counts[(i + 1).min(top)]).collect();
        let most = soft.iter().copied().fold(1.0, f32::max);
        soft.into_iter().map(|c| c / most).collect()
    }

    /// How many times a step went over 1.5 dB in the seconds on screen, as many as there are dots in the picture.
    pub fn catches(&self, of: impl Fn(&Reading) -> f32) -> usize {
        let shown: Vec<&Reading> = self.readings.iter().filter(|r| r.at.elapsed().as_secs_f32() < SPAN + LATE).collect();
        caught(&shown, of).len()
    }

    /// The deepest that a step went in all the seconds on screen, in dB.
    pub fn deepest(&self, of: impl Fn(&Reading) -> f32) -> f32 {
        self.readings.iter().map(|r| of(r).abs()).fold(0.0, f32::max)
    }

    /// The loudest moment of the last `secs` seconds, in dB, and the level most of the talking has.
    /// `None` when nobody talked.
    pub fn loudness(&self, secs: f32) -> Option<[f32; 2]> {
        let since = Duration::from_secs_f32(secs);
        let mut levels: Vec<f32> =
            self.readings.iter().filter(|r| r.at.elapsed() < since).map(|r| r.input).collect();
        levels.sort_by(f32::total_cmp);
        let quiet = *levels.get(levels.len() / 10)?;
        let loud = *levels.last()?;
        // Speech stands out of the noise between words.
        (loud > -50.0 && loud - quiet > 12.0).then(|| [loud, levels[levels.len() * 4 / 5]])
    }
}

/// One way to look at the history: the level before and after a step, in dB.
#[derive(Clone)]
pub struct View {
    pub levels: fn(&Reading) -> [f32; 2],
    pub colour: Hsla,
    /// A step that is off has no second level.
    pub on: bool,
}

/// What a step adds or takes off, in dB, on a scale of its own.
pub struct Change {
    pub of: Box<dyn Fn(&Reading) -> f32>,
    /// The ends of the scale.
    pub top: f32,
    pub bottom: f32,
    pub colour: Hsla,
    /// A mark over each moment that is caught.
    pub marks: bool,
}

pub fn level_height(db: f32) -> f32 {
    ((db - FLOOR) / -FLOOR).clamp(0.0, 1.0)
}

fn ribbon(top: &[Point<Pixels>], bottom: impl DoubleEndedIterator<Item = Point<Pixels>>, colour: Hsla, window: &mut Window) {
    let mut path = PathBuilder::fill();
    path.move_to(top[0]);
    top[1..].iter().for_each(|p| path.line_to(*p));
    bottom.rev().for_each(|p| path.line_to(p));
    path.close();
    if let Ok(path) = path.build() {
        window.paint_path(path, colour);
    }
}

pub fn stroke(points: &[Point<Pixels>], width: f32, colour: Hsla, window: &mut Window) {
    // Nothing was heard yet, so there is no line.
    let [first, rest @ ..] = points else { return };
    let mut path = PathBuilder::stroke(px(width));
    path.move_to(*first);
    rest.iter().for_each(|p| path.line_to(*p));
    if let Ok(path) = path.build() {
        window.paint_path(path, colour);
    }
}

fn rule(area: Bounds<Pixels>, up: f32, colour: Hsla, window: &mut Window) {
    let y = area.bottom() - area.size.height * up;
    window.paint_quad(fill(Bounds::new(point(area.left(), y), size(area.size.width, px(1.))), colour));
}

fn across(area: Bounds<Pixels>, secs: f32) -> Pixels {
    area.right() - area.size.width * ((secs - LATE) / SPAN)
}

/// Whether nothing is missing between two readings. On a busy computer one comes late, and holds the loudest moment
/// since the last. After a longer time there was no mic.
fn together(a: &&Reading, b: &&Reading) -> bool {
    b.at.saturating_duration_since(a.at) < Duration::from_millis(2500)
}

/// The parts of a line that lie under a height, each cut where the line crosses it.
fn below(line: &[Point<Pixels>], height: Pixels) -> Vec<Vec<Point<Pixels>>> {
    let mut parts: Vec<Vec<Point<Pixels>>> = vec![];
    let mut part = vec![];
    for (i, now) in line.iter().enumerate() {
        if let Some(last) = i.checked_sub(1).map(|i| line[i])
            && (last.y > height) != (now.y > height)
        {
            part.push(point(last.x + (now.x - last.x) * ((height - last.y) / (now.y - last.y)), height));
        }
        if now.y > height {
            part.push(*now);
        } else if !part.is_empty() {
            parts.push(std::mem::take(&mut part));
        }
    }
    parts.extend((!part.is_empty()).then_some(part));
    parts.retain(|part| part.len() > 1);
    parts
}

/// Where the line through some readings goes. A late one stands for all the time since the one before it, and the newest
/// stands until the next comes, so that neither makes a slope that nobody said.
fn outline(area: Bounds<Pixels>, readings: &[&Reading], height: impl Fn(&Reading) -> Pixels) -> Vec<Point<Pixels>> {
    let mut points: Vec<Point<Pixels>> = Vec::with_capacity(readings.len() + 1);
    for (i, r) in readings.iter().enumerate() {
        let here = point(across(area, r.at.elapsed().as_secs_f32()), height(r));
        if i > 0 && r.at.saturating_duration_since(readings[i - 1].at) > Duration::from_millis(250) {
            points.push(point(points[points.len() - 1].x, here.y));
        }
        points.push(here);
    }
    if let (Some(last), Some(end)) = (readings.last(), points.last().copied())
        && end.x < area.right()
        && last.at.elapsed() < Duration::from_millis(2500)
    {
        points.push(point(area.right(), end.y));
    }
    points
}

/// The deepest reading of each moment in which a step did more than 1.5 dB.
fn caught(readings: &[&Reading], of: impl Fn(&Reading) -> f32) -> Vec<usize> {
    let mut found: Vec<usize> = vec![];
    let mut inside = false;
    for (i, much) in readings.iter().map(|r| of(r).abs()).enumerate() {
        match found.last_mut() {
            _ if much <= 1.5 => inside = false,
            Some(top) if inside => {
                if much > of(readings[*top]).abs() {
                    *top = i;
                }
            }
            _ => {
                inside = true;
                found.push(i);
            }
        }
    }
    found
}

fn seconds(area: Bounds<Pixels>, window: &mut Window) {
    for second in 1..SPAN as usize {
        let line = Bounds::new(point(across(area, second as f32 + LATE), area.top()), size(px(1.), area.size.height));
        window.paint_quad(fill(line, theme::line().opacity(0.25)));
    }
}

/// The levels as they scroll by: before in grey, after in the colour of the step. What the step takes out is the grey
/// that stays between the two.
pub fn paint(area: Bounds<Pixels>, history: &History, view: &View, window: &mut Window) {
    for db in [-12.0, -24.0, -36.0, -48.0, -60.0] {
        rule(area, level_height(db), theme::line().opacity(0.45), window);
    }
    seconds(area, window);
    paint_lines(area, area, history, view, window);
}

/// The levels with a colour for each part of the scale: from and to, in dB.
pub fn paint_zones(area: Bounds<Pixels>, history: &History, zones: [([f32; 2], Hsla); 3], window: &mut Window) {
    seconds(area, window);
    for ([from, to], colour) in zones {
        let top = area.bottom() - area.size.height * level_height(to);
        let part = Bounds::new(point(area.left(), top), size(area.size.width, area.size.height * (level_height(to) - level_height(from))));
        paint_lines(area, part, history, &View { levels: |r| [r.input; 2], colour, on: true }, window);
    }
}

/// Only the moments that are quieter than this, and not what lies under a loud one.
pub fn paint_under(area: Bounds<Pixels>, history: &History, under: f32, colour: Hsla, window: &mut Window) {
    let readings: Vec<&Reading> = history.readings.iter().collect();
    let height = |db: f32| area.bottom() - area.size.height * level_height(db);
    window.with_content_mask(Some(gpui::ContentMask { bounds: area }), |window| {
        for heard in readings.chunk_by(together) {
            for line in below(&outline(area, heard, |r| height(r.input)), height(under)) {
                let ground: Vec<Point<Pixels>> = line.iter().map(|p| point(p.x, area.bottom())).collect();
                ribbon(&line, ground.into_iter(), colour.opacity(0.36), window);
                stroke(&line, 2.0, colour, window);
            }
        }
    });
}

fn paint_lines(area: Bounds<Pixels>, seen: Bounds<Pixels>, history: &History, view: &View, window: &mut Window) {
    let readings: Vec<&Reading> = history.readings.iter().collect();
    if readings.len() < 2 {
        return;
    }
    window.with_content_mask(Some(gpui::ContentMask { bounds: seen }), |window| {
        // Where nothing was measured nothing is drawn, instead of a straight line over it.
        for readings in readings.chunk_by(together).filter(|part| part.len() > 1) {
            let line = |which: usize| outline(area, readings, |r| area.bottom() - area.size.height * level_height((view.levels)(r)[which]));
        let before = line(0);
        let ground: Vec<Point<Pixels>> = before.iter().map(|p| point(p.x, area.bottom())).collect();
        let ground = ground.into_iter();
        ribbon(&before, ground.clone(), theme::text().opacity(if view.on { 0.30 } else { 0.10 }), window);
        stroke(&before, 1.6, theme::text().opacity(if view.on { 0.92 } else { 0.5 }), window);
        if view.on {
            let after = line(1);
            ribbon(&after, ground.clone(), theme::well().opacity(0.55), window);
            ribbon(&after, ground, view.colour.opacity(0.36), window);
            stroke(&after, 5.0, view.colour.opacity(0.18), window);
            stroke(&after, 2.0, view.colour, window);
        }
        }
    });
}

/// What the step does, second by second, under the levels.
pub fn paint_change(area: Bounds<Pixels>, history: &History, change: &Change, window: &mut Window) {
    seconds(area, window);
    let place = |db: f32| {
        let part = (change.top - db) / (change.top - change.bottom);
        area.top() + px(4.) + (area.size.height - px(8.)) * part.clamp(0.0, 1.0)
    };
    let line = Bounds::new(point(area.left(), place(0.0)), size(area.size.width, px(1.)));
    window.paint_quad(fill(line, theme::text().opacity(0.35)));
    let readings: Vec<&Reading> = history.readings.iter().collect();
    if readings.len() < 2 {
        return;
    }
    window.with_content_mask(Some(gpui::ContentMask { bounds: area }), |window| {
        for readings in readings.chunk_by(together).filter(|part| part.len() > 1) {
        let points: Vec<_> = readings
            .iter()
            .map(|r| point(across(area, r.at.elapsed().as_secs_f32()), place((change.of)(r))))
            .collect();
        ribbon(&points, points.iter().map(|p| point(p.x, place(0.0))).collect::<Vec<_>>().into_iter(), change.colour.opacity(0.42), window);
        stroke(&points, 2.0, change.colour, window);
        if change.marks {
            for i in caught(readings, &change.of) {
                let dot = Bounds::centered_at(points[i], size(px(9.), px(9.)));
                window.paint_quad(fill(dot, theme::text()).corner_radii(px(4.5)));
            }
        }
        }
    });
}

/// Loud in, quieter out: the rule a module follows, with a ball where the voice is now.
pub fn paint_rule(area: Bounds<Pixels>, out: impl Fn(f32) -> f32, now: Option<[f32; 2]>, colour: Hsla, window: &mut Window) {
    let place = |level: f32, to: f32| {
        point(area.left() + area.size.width * level_height(level), area.bottom() - area.size.height * level_height(to))
    };
    for db in [-12.0, -24.0, -36.0, -48.0, -60.0] {
        rule(area, level_height(db), theme::line().opacity(0.45), window);
        let x = area.left() + area.size.width * level_height(db);
        window.paint_quad(fill(Bounds::new(point(x, area.top()), size(px(1.), area.size.height)), theme::line().opacity(0.45)));
    }
    stroke(&[place(FLOOR, FLOOR), place(0.0, 0.0)], 1.2, theme::text().opacity(0.35), window);
    let points: Vec<_> = (0..=66).map(|i| FLOOR + i as f32).map(|db| place(db, out(db))).collect();
    ribbon(&points, (0..=66).map(|i| point(place(FLOOR + i as f32, 0.0).x, area.bottom())), colour.opacity(0.14), window);
    stroke(&points, 6.0, colour.opacity(0.18), window);
    stroke(&points, 2.4, colour, window);
    if let Some([level, _]) = now.filter(|[level, _]| *level > FLOOR) {
        let at = place(level, out(level));
        for (across, light) in [(26.0, 0.14), (17.0, 0.30), (10.0, 1.0)] {
            let ball = Bounds::centered_at(at, size(px(across), px(across)));
            window.paint_quad(fill(ball, theme::glow().opacity(light)).corner_radii(px(across / 2.)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quiet_part_ends_where_the_voice_comes_back() {
        let line = [(0., 10.), (10., 30.), (20., 10.), (30., 10.), (40., 30.), (50., 30.)].map(|(x, y)| point(px(x), px(y)));
        let parts = below(&line, px(20.));
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0].iter().map(|p| f32::from(p.x)).collect::<Vec<_>>(), [5., 10., 15.]);
        assert_eq!(parts[1].iter().map(|p| f32::from(p.x)).collect::<Vec<_>>(), [35., 40., 50.]);
    }

    #[test]
    fn what_the_compressor_adds_back_does_not_hide_its_cut() {
        let level = |db: f32| 10f32.powf(db / 20.0);
        let mut history = History { make_up: 6.0, ..History::default() };
        history.hear(&Meters { compressor: Some([level(-10.0), level(-9.0)]), ..Meters::default() }, Instant::now());
        assert!((history.readings[0].squeezed - 5.0).abs() < 0.01);
    }

    fn heard(levels: impl Iterator<Item = f32>) -> History {
        let mut history = History::default();
        for level in levels {
            history.hear(&Meters { output: 10f32.powf(level / 20.0), ..Meters::default() }, Instant::now());
        }
        history
    }

    #[test]
    fn what_goes_in_stands_in_for_what_comes_out_only_while_the_computer_does_nothing() {
        let mut reading = Reading {
            at: Instant::now(),
            input: -20.0,
            gate: None,
            squeezed: 0.0,
            compressor: None,
            studio: [-120.0; 2],
            sharp: -90.0,
            clean: 0.0,
            deess: 0.0,
            steady: 0.0,
        };
        assert_eq!(reading.ends(), [-20.0, -20.0]);
        reading.studio = [-35.0, -30.0];
        assert_eq!(reading.ends(), [-35.0, -30.0]);
    }

    #[test]
    fn talking_is_told_from_noise() {
        assert!(heard(std::iter::repeat_n(-30.0, 60)).loudness(5.0).is_none(), "a steady hum is not talking");
        let talk = heard((0..60).map(|i| if i % 6 < 3 { -14.0 } else { -58.0 }));
        let [loudest, most] = talk.loudness(5.0).expect("a voice");
        assert!((loudest + 14.0).abs() < 0.1 && (most + 14.0).abs() < 0.1);
        assert!(heard(std::iter::repeat_n(-70.0, 60)).loudness(5.0).is_none());
    }
}
