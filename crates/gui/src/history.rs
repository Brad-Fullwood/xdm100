//! What the meters said over the last seconds, and the pictures drawn from it: levels that scroll by,
//! and the curve of a module that turns the voice down.
use crate::{controls::decibels, theme};
use gpui::{Bounds, Hsla, PathBuilder, Pixels, Point, Window, fill, point, px, size};
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};
use xdm100_core::ipc::Meters;

/// Seconds on screen.
pub const SPAN: f32 = 8.0;
/// Readings come every 50 ms. The newest is shown this much late, so that it slides in.
const LATE: f32 = 0.1;
/// The lowest level on screen, in dB. The top is 0.
pub const FLOOR: f32 = -66.0;
/// The cut that reaches half way down the screen, in dB.
const CUT: f32 = 24.0;

/// Levels in dB, before and after each stage.
#[derive(Clone, Copy)]
pub struct Reading {
    at: Instant,
    pub input: f32,
    pub gate: Option<[f32; 2]>,
    pub compressor: Option<[f32; 2]>,
    pub studio: [f32; 2],
    pub clean: f32,
    pub deess: f32,
    pub steady: f32,
}

#[derive(Default)]
pub struct History {
    readings: VecDeque<Reading>,
}

impl History {
    pub fn hear(&mut self, meters: &Meters) {
        let now = Instant::now();
        // Readings are 50 ms apart, but a busy moment hands over several at once.
        let at = self.readings.back().map(|last| last.at + Duration::from_millis(50)).map_or(now, |next| {
            let off = if next > now { next - now } else { now - next };
            match off < Duration::from_millis(250) {
                true if next > now => next - off / 10,
                true => next + off / 10,
                false => now,
            }
        });
        let studio = &meters.studio;
        self.readings.push_back(Reading {
            at,
            input: decibels(meters.output),
            gate: meters.gate.map(|p| p.map(decibels)),
            compressor: meters.compressor.map(|p| p.map(decibels)),
            studio: studio.peaks.map(decibels),
            clean: studio.clean,
            deess: studio.deess,
            steady: studio.steady,
        });
        while self.readings.front().is_some_and(|r| now.saturating_duration_since(r.at) > Duration::from_secs_f32(SPAN + 1.0)) {
            self.readings.pop_front();
        }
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

/// One way to look at the history.
#[derive(Clone)]
pub struct View {
    pub levels: fn(&Reading) -> [f32; 2],
    /// dB taken off, or added when above 0.
    pub change: fn(&Reading) -> f32,
    pub colour: Hsla,
    /// It can also turn up, so its line rests lower.
    pub both_ways: bool,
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
    let mut path = PathBuilder::stroke(px(width));
    path.move_to(points[0]);
    points[1..].iter().for_each(|p| path.line_to(*p));
    if let Ok(path) = path.build() {
        window.paint_path(path, colour);
    }
}

fn rule(area: Bounds<Pixels>, up: f32, colour: Hsla, window: &mut Window) {
    let y = area.bottom() - area.size.height * up;
    window.paint_quad(fill(Bounds::new(point(area.left(), y), size(area.size.width, px(1.))), colour));
}

/// The levels as they scroll by: before in grey, after in the module's colour, and what it takes off
/// hanging from the top.
pub fn paint(area: Bounds<Pixels>, history: &History, view: &View, window: &mut Window) {
    for db in [-12.0, -24.0, -36.0, -48.0, -60.0] {
        rule(area, level_height(db), theme::line().opacity(0.45), window);
    }
    let across = |secs: f32| area.right() - area.size.width * ((secs - LATE) / SPAN);
    for second in 1..SPAN as usize {
        let line = Bounds::new(point(across(second as f32 + LATE), area.top()), size(px(1.), area.size.height));
        window.paint_quad(fill(line, theme::line().opacity(0.25)));
    }
    let readings: Vec<&Reading> = history.readings.iter().collect();
    if readings.len() < 2 {
        return;
    }
    let xs: Vec<Pixels> = readings.iter().map(|r| across(r.at.elapsed().as_secs_f32())).collect();
    let line = |of: &dyn Fn(&Reading) -> f32| -> Vec<Point<Pixels>> {
        readings.iter().zip(&xs).map(|(r, x)| point(*x, area.bottom() - area.size.height * of(r))).collect()
    };
    let ground = xs.iter().map(|x| point(*x, area.bottom()));
    window.with_content_mask(Some(gpui::ContentMask { bounds: area }), |window| {
        let before = line(&|r| level_height((view.levels)(r)[0]));
        ribbon(&before, ground.clone(), theme::text().opacity(0.17), window);
        stroke(&before, 1.2, theme::text().opacity(0.42), window);
        let after = line(&|r| level_height((view.levels)(r)[1]));
        ribbon(&after, ground, view.colour.opacity(0.34), window);
        stroke(&after, 5.0, view.colour.opacity(0.18), window);
        stroke(&after, 2.0, view.colour, window);
        // The change has its own scale, from the top or from a line under it.
        let rest = if view.both_ways { 0.78 } else { 1.0 };
        let change = line(&|r| {
            let db = (view.change)(r);
            rest + db / CUT * if view.both_ways { 0.44 } else { 0.5 }
        });
        let zero = xs.iter().map(|x| point(*x, area.bottom() - area.size.height * rest));
        ribbon(&change, zero, theme::red().opacity(0.30), window);
        stroke(&change, 2.0, theme::mix(theme::red(), theme::text(), 0.25), window);
        if view.both_ways {
            rule(area, rest, theme::red().opacity(0.5), window);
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

    fn heard(levels: impl Iterator<Item = f32>) -> History {
        let mut history = History::default();
        for level in levels {
            history.hear(&Meters { output: 10f32.powf(level / 20.0), ..Meters::default() });
        }
        history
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
