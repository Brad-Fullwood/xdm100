//! Plays a recording faster at its own pitch.
//!
//! PipeWire's stream rate and `rubato`, which is here already, change the pitch along with the speed, and the libraries
//! that do not (Rubber Band, SoundTouch) are C++ under the GPL or LGPL. For speech a short overlap of pieces that fit
//! each other (WSOLA) is enough.

/// Each piece gives this many frames, 20 ms, and fades into the next one over the same time.
const HOP: usize = 960;
/// How far from its place a piece may start, so that its waves go on where those of the last one were: more than half a
/// wave of the lowest voice.
const NEAR: usize = 480;

/// The sound of a file, read from one place on.
#[derive(Default)]
pub struct Stretch {
    /// Read and still needed, and the frame of the file it starts at.
    held: Vec<[f32; 2]>,
    from: usize,
    /// Where the next piece belongs.
    next: f64,
    /// Where the sound of the last piece goes on.
    last: Option<usize>,
    ended: bool,
}

impl Stretch {
    pub fn from(frame: usize) -> Self {
        Self { from: frame, next: frame as f64, ..Self::default() }
    }

    /// At least `count` frames at `speed`, fewer at the end of the file. `read` gives the next so many frames of it.
    pub fn read<E>(&mut self, count: usize, speed: f64, mut read: impl FnMut(usize) -> Result<Vec<[f32; 2]>, E>) -> Result<Vec<[f32; 2]>, E> {
        let mut out = Vec::with_capacity(count + HOP);
        while out.len() < count && !self.ended {
            let place = self.next as usize;
            let need = place.max(self.last.unwrap_or(0)) + NEAR + HOP;
            while self.from + self.held.len() < need {
                let more = read(HOP * 10)?;
                if more.is_empty() {
                    break;
                }
                self.held.extend(more);
            }
            let end = self.from + self.held.len();
            if place + HOP + NEAR > end || self.last.is_some_and(|last| last + HOP > end) {
                // What is left is shorter than a piece, and goes out as it is.
                let rest = self.last.unwrap_or(place).clamp(self.from, end);
                out.extend(&self.held[rest - self.from..]);
                self.ended = true;
                break;
            }
            let start = match self.last {
                None => place,
                Some(last) => {
                    let start = self.fitting(last, place);
                    let (old, new) = (&self.held[last - self.from..][..HOP], &self.held[start - self.from..][..HOP]);
                    out.extend(old.iter().zip(new).enumerate().map(|(i, (old, new))| {
                        let part = (i as f32 + 0.5) / HOP as f32;
                        [0, 1].map(|side| old[side] + (new[side] - old[side]) * part)
                    }));
                    start
                }
            };
            if self.last.is_none() {
                out.extend(&self.held[start - self.from..][..HOP]);
            }
            self.last = Some(start + HOP);
            self.next += HOP as f64 * speed;
            let needed = (start + HOP).min((self.next as usize).saturating_sub(NEAR)).max(self.from);
            self.held.drain(..(needed - self.from).min(self.held.len()));
            self.from = needed;
        }
        Ok(out)
    }

    /// The start near `place` whose sound is most like what follows the last piece.
    fn fitting(&self, last: usize, place: usize) -> usize {
        let mono = |at: usize| self.held.get(at - self.from).map_or(0.0, |f| f[0] + f[1]);
        let like = |start: usize| {
            let (mut both, mut own) = (0.0f32, 1e-9f32);
            // Every sixth frame: 8 kHz is plenty to tell where a wave is.
            for i in (0..HOP).step_by(6) {
                let new = mono(start + i);
                both += mono(last + i) * new;
                own += new * new;
            }
            both / own.sqrt()
        };
        let best = |starts: &mut dyn Iterator<Item = usize>| starts.map(|s| (s, like(s))).fold((place, f32::MIN), |a, b| if b.1 > a.1 { b } else { a }).0;
        let low = place.saturating_sub(NEAR).max(self.from);
        let about = best(&mut (low..=place + NEAR).step_by(8));
        best(&mut (about.saturating_sub(8).max(low)..=(about + 8).min(place + NEAR)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::convert::Infallible;

    fn stretched(sound: &[[f32; 2]], speed: f64) -> Vec<[f32; 2]> {
        let (mut stretch, mut at, mut all) = (Stretch::from(0), 0, vec![]);
        loop {
            let read = |count: usize| {
                let piece = sound[at..(at + count).min(sound.len())].to_vec();
                at += piece.len();
                Ok::<_, Infallible>(piece)
            };
            let Ok(out) = stretch.read(9_600, speed, read);
            if out.is_empty() {
                return all;
            }
            all.extend(out);
        }
    }

    /// A voice of 110 Hz with its overtones.
    fn voice(seconds: usize) -> Vec<[f32; 2]> {
        let wave = |n: usize, k: usize| (std::f32::consts::TAU * 110.0 * k as f32 * (n as f32 / 48_000.0)).sin() / k as f32;
        (0..seconds * 48_000).map(|n| [0.2 * (1..6).map(|k| wave(n, k)).sum::<f32>(); 2]).collect()
    }

    /// Waves a second: times that it comes up through nothing.
    fn pitch(sound: &[[f32; 2]]) -> f32 {
        let ups = sound.windows(2).filter(|w| w[0][0] < 0.0 && w[1][0] >= 0.0).count();
        ups as f32 * 48_000.0 / sound.len() as f32
    }

    #[test]
    fn it_gets_shorter_and_keeps_its_pitch_and_its_loudness() {
        let sound = voice(6);
        let power = |s: &[[f32; 2]]| s.iter().map(|f| f[0] * f[0]).sum::<f32>() / s.len() as f32;
        for speed in [1.25, 1.5, 2.0] {
            let fast = stretched(&sound, speed);
            let wanted = sound.len() as f64 / speed;
            assert!((fast.len() as f64 - wanted).abs() < 3_000.0, "{speed}: {} for {wanted}", fast.len());
            assert!((pitch(&fast) - pitch(&sound)).abs() < 1.5, "{speed}: {} Hz", pitch(&fast));
            assert!((power(&fast) / power(&sound)).log10().abs() < 0.05, "{speed}");
            // A step from one frame to the next would be heard as a click.
            let step = |s: &[[f32; 2]]| s.windows(2).map(|w| (w[1][0] - w[0][0]).abs()).fold(0.0, f32::max);
            assert!(step(&fast) < step(&sound) * 1.3, "{speed}: {} and {}", step(&fast), step(&sound));
        }
    }

    #[test]
    fn a_very_short_sound_comes_out_and_ends() {
        assert_eq!(stretched(&voice(1)[..500], 2.0).len(), 500);
        assert!(stretched(&[], 1.5).is_empty());
    }
}
