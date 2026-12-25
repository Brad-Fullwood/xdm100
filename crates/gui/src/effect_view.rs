//! What an effect does to a voice, drawn from its settings: a word and what follows it, or a tone before and after.
use crate::{chart::key, history::stroke, theme, voice::Pedal};
use gpui::{Bounds, Div, Hsla, Pixels, Window, canvas, div, fill, point, prelude::*, px, size};
use std::f32::consts::TAU;
use xdm100_core::mixer::{Room, Voice};

/// Seconds that the picture of an echo or a room shows.
const SECS: f32 = 2.4;

/// How loud a short word is at `secs`.
fn word(secs: f32) -> f32 {
    let at = (secs - 0.08) / 0.34;
    if (0.0..1.0).contains(&at) { (at * TAU / 2.0).sin().sqrt() * (0.72 + 0.28 * (at * 19.0).sin()) } else { 0.0 }
}

/// What the effect adds after the word.
fn after(voice: &Voice, pedal: Pedal, secs: f32) -> f32 {
    if pedal == Pedal::Echo {
        let echo = voice.echo.clone().unwrap_or_default();
        let (delay, mix, decay) = ((echo.delay as f32).max(0.03), echo.mix as f32, echo.decay as f32);
        let count = (SECS / delay) as i32;
        return (1..=count).map(|n| mix * decay.powi(n - 1) * word(secs - delay * n as f32)).fold(0.0, f32::max);
    }
    let reverb = voice.reverb.clone().unwrap_or_default();
    let long = match reverb.room {
        Room::SmallRoom => 0.18,
        Room::MediumRoom => 0.3,
        Room::LargeRoom => 0.45,
        Room::SmallHall => 0.7,
        Room::LargeHall => 1.1,
    };
    let since = secs - 0.2;
    // Many reflections, none of them the same.
    let rough = 0.7 + 0.3 * (secs * 97.0).sin() * (secs * 41.0).cos();
    if since < 0.0 { 0.0 } else { reverb.mix as f32 * (-since / long).exp() * rough * 1.3 }
}

/// The tone that comes out at `at`, from 0 to 1 across. Three waves of a voice go in.
fn tone(voice: &Voice, pedal: Pedal, at: f32) -> f32 {
    let wave = |times: f32| (at * TAU * 3.0 * times).sin();
    let plain = wave(1.0);
    let moved = |semitones: f64| wave(2f32.powf(semitones as f32 / 12.0));
    match pedal {
        Pedal::Pitch => moved(voice.pitch.unwrap_or(0.0)),
        // Without a pitch it goes down.
        Pedal::Disguise => moved(voice.pitch.filter(|p| *p != 0.0).unwrap_or(-5.0)),
        Pedal::Robot => {
            let mix = voice.robot.as_ref().map_or(1.0, |r| r.mix as f32);
            let steps = (plain * 2.0).round() / 2.0;
            plain * (1.0 - mix) + steps * mix * 0.9
        }
        _ => {
            let horn = voice.megaphone.clone().unwrap_or_default();
            let (mix, drive) = (horn.mix as f32, horn.drive as f32);
            plain * (1.0 - mix) + (plain * (1.0 + 5.0 * drive)).clamp(-0.62, 0.62) * mix
        }
    }
}

fn paint(area: Bounds<Pixels>, voice: &Voice, pedal: Pedal, colour: Hsla, on: bool, window: &mut Window) {
    let (plain, middle) = (theme::text().opacity(0.55), area.top() + area.size.height / 2.0);
    let half = area.size.height / 2.0;
    if matches!(pedal, Pedal::Echo | Pedal::Reverb) {
        let bars = (f32::from(area.size.width) / 7.0) as usize;
        for i in 0..bars {
            let secs = i as f32 / bars as f32 * SECS;
            let (said, added) = (word(secs), after(voice, pedal, secs));
            let high = half * said.max(added).clamp(0.02, 1.0);
            let left = area.left() + area.size.width * (i as f32 / bars as f32);
            let bar = Bounds::new(point(left, middle - high), size(px(4.), high * 2.0));
            window.paint_quad(fill(bar, if said >= added && said > 0.0 { plain } else { colour }).corner_radii(px(2.)));
        }
        return;
    }
    let line = |of: &dyn Fn(f32) -> f32| -> Vec<_> {
        let count = (f32::from(area.size.width) / 2.0) as usize;
        let at = |i: usize| i as f32 / count.max(1) as f32;
        (0..=count).map(|i| point(area.left() + area.size.width * at(i), middle - half * 0.86 * of(at(i)))).collect()
    };
    stroke(&line(&|at| (at * TAU * 3.0).sin()), 2.0, plain, window);
    let changed = line(&|at| tone(voice, pedal, at));
    if on {
        stroke(&changed, 7.0, colour.opacity(0.2), window);
    }
    stroke(&changed, 2.5, colour, window);
}

pub fn picture(voice: &Voice, pedal: Pedal, colour: Hsla, on: bool) -> Div {
    let voice = voice.clone();
    // The grey of the robot is too near to the plain voice.
    let colour = if pedal == Pedal::Robot { theme::live() } else { colour };
    let colour = if on { colour } else { colour.opacity(0.42) };
    let words = match pedal {
        Pedal::Echo => "What comes back",
        Pedal::Reverb => "What the room adds",
        _ if on => "What apps hear",
        _ => "When it is on",
    };
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .gap_1()
        .px(px(14.))
        .py(px(8.))
        .rounded_md()
        .bg(theme::well())
        .text_color(theme::text())
        .child(div().flex().flex_none().gap_4().child(key(theme::text().opacity(0.55), "You")).child(key(colour, words)))
        .child(
            canvas(|_, _, _| (), move |area, (), window, _| paint(area, &voice, pedal, colour, on, window)).flex_1().min_h_0().w_full(),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use xdm100_core::mixer::Echo;

    #[test]
    fn the_word_comes_back_after_the_delay() {
        let voice = Voice { echo: Some(Echo { delay: 1.0, mix: 0.5, decay: 0.4, ..Echo::default() }), ..Voice::default() };
        assert_eq!(after(&voice, Pedal::Echo, 0.8), 0.0);
        assert!((after(&voice, Pedal::Echo, 1.25) - 0.5 * word(0.25)).abs() < 1e-3);
        assert!((after(&voice, Pedal::Echo, 2.25) - 0.2 * word(0.25)).abs() < 1e-3);
    }

    #[test]
    fn a_higher_pitch_has_more_waves() {
        let crossings = |pitch| {
            let voice = Voice { pitch: Some(pitch), ..Voice::default() };
            let line: Vec<f32> = (0..2000).map(|i| tone(&voice, Pedal::Pitch, i as f32 / 2000.0)).collect();
            line.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count()
        };
        assert!(crossings(12.0) > crossings(0.0) && crossings(0.0) > crossings(-12.0));
    }
}
