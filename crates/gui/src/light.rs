//! Pictures drawn point by point on the processor each frame: the voice as light on its way to the
//! apps, and the phosphor screen of the equaliser. GPUI has no shaders of its own to do this with.
use gpui::{Bounds, Corners, Hsla, Pixels, RenderImage, Rgba, Window, px};
use image::{Frame, RgbaImage};
use std::{
    cell::RefCell,
    collections::VecDeque,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

pub type Rgb = [f32; 3];

pub fn rgb(colour: Hsla) -> Rgb {
    let c = Rgba::from(colour);
    [c.r, c.g, c.b]
}

fn blend(a: Rgb, b: Rgb, part: f32) -> Rgb {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * part)
}

pub fn smooth(low: f32, high: f32, x: f32) -> f32 {
    let t = ((x - low) / (high - low)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// GPUI wants blue first.
pub fn picture(width: u32, height: u32, bgra: Vec<u8>) -> Arc<RenderImage> {
    let buffer = RgbaImage::from_raw(width, height, bgra).expect("four bytes a point");
    Arc::new(RenderImage::new([Frame::new(buffer)]))
}

/// A picture that is drawn again and again.
#[derive(Default)]
pub struct Screen {
    shown: Option<Arc<RenderImage>>,
    /// Light that is still fading.
    glow: Vec<f32>,
    drawn: Option<Instant>,
}

impl Screen {
    fn show(&mut self, area: Bounds<Pixels>, radius: Pixels, new: Arc<RenderImage>, window: &mut Window) {
        let _ = window.paint_image(area, area, Corners::all(radius), new.clone(), 0, false);
        if let Some(old) = self.shown.replace(new) {
            let _ = window.drop_image(old);
        }
    }

    /// How much older light has faded since the last frame.
    fn fade(&mut self, half_life: f32) -> f32 {
        let now = Instant::now();
        let since = self.drawn.replace(now).map_or(1.0, |t| (now - t).as_secs_f32());
        0.5f32.powf(since / half_life)
    }
}

/// How loud the voice was over the last seconds, before and after studio sound, from 0 to 1.
pub struct Trail {
    points: VecDeque<(Instant, [f32; 2])>,
    /// The level it falls to between words, which is the noise.
    floor: [f32; 2],
}

const KEPT: Duration = Duration::from_secs(8);
/// Levels arrive every 50 ms, so the newest is drawn a little late to have one on both sides.
const LATE: f32 = 0.09;

/// A height for a peak level.
fn height(peak: f32) -> f32 {
    ((20.0 * peak.max(1e-5).log10() + 66.0) / 58.0).clamp(0.0, 1.0)
}

impl Trail {
    pub fn new() -> Self {
        Self { points: VecDeque::new(), floor: [0.0; 2] }
    }

    pub fn hear(&mut self, before: f32, after: f32) {
        let now = Instant::now();
        let to = [height(before), height(after)];
        for (floor, level) in self.floor.iter_mut().zip(to) {
            let speed = if level < *floor { 0.25 } else { 0.006 };
            *floor += (level - *floor) * speed;
        }
        self.points.push_front((now, to));
        while self.points.back().is_some_and(|(at, _)| now - *at > KEPT) {
            self.points.pop_back();
        }
    }

    /// The levels at `count` evenly spaced ages from now to `span` seconds ago.
    fn levels(&self, count: usize, span: f32) -> Vec<[f32; 2]> {
        let now = Instant::now();
        let age = |i: usize| (now - self.points[i].0).as_secs_f32();
        let mut newer = 0;
        let mut levels: Vec<[f32; 2]> = (0..count)
            .map(|i| {
                let at = LATE + span * i as f32 / count as f32;
                while newer + 1 < self.points.len() && age(newer + 1) < at {
                    newer += 1;
                }
                let Some((_, a)) = self.points.get(newer) else { return [0.0; 2] };
                let Some((_, b)) = self.points.get(newer + 1) else { return [0.0; 2] };
                let (from, to) = (age(newer), age(newer + 1));
                let part = smooth(from, to, at);
                [a[0] + (b[0] - a[0]) * part, a[1] + (b[1] - a[1]) * part]
            })
            .collect();
        // Readings do not arrive evenly. Averaging twice over their distance takes out the steps.
        if span > 0.0 {
            let reach = (0.045 * count as f32 / span) as usize;
            levels = averaged(&averaged(&levels, reach), reach);
        }
        levels
    }

    /// The loudness now, for things that glow with it.
    pub fn now(&self) -> f32 {
        self.levels(1, 0.0)[0][0]
    }
}

/// Each level as the average of those up to `reach` away.
fn averaged(levels: &[[f32; 2]], reach: usize) -> Vec<[f32; 2]> {
    let mut sums = vec![[0.0f32; 2]];
    for level in levels {
        let last = sums[sums.len() - 1];
        sums.push([last[0] + level[0], last[1] + level[1]]);
    }
    (0..levels.len())
        .map(|i| {
            let (from, to) = (i.saturating_sub(reach), (i + reach + 1).min(levels.len()));
            [0, 1].map(|c| (sums[to][c] - sums[from][c]) / (to - from) as f32)
        })
        .collect()
}

/// What the voice passes on its way, as parts of the width.
#[derive(Clone)]
pub struct Way {
    /// Where the light comes out of the mic.
    pub start: f32,
    /// Where studio sound, the effects and the apps begin.
    pub gates: [f32; 3],
    /// The colour of each stretch, or `None` where nothing is changed.
    pub colours: [Option<Rgb>; 4],
    pub effects: bool,
    /// Programs that listen. With none the light fades away.
    pub apps: usize,
    pub live: bool,
    pub ground: Rgb,
}

/// Seconds the light takes from the mic to the right edge.
const TRIP: f32 = 2.6;

fn hash(x: i32, y: i32) -> f32 {
    let mut n = (x as u32).wrapping_mul(0x9E37_79B1) ^ (y as u32).wrapping_mul(0x85EB_CA77);
    n = (n ^ (n >> 15)).wrapping_mul(0xC2B2_AE3D);
    ((n ^ (n >> 13)) & 0xFFFF) as f32 / 65535.0
}

/// The voice as strands of light. What the mic hears between words drifts along as dust.
pub fn paint_way(
    area: Bounds<Pixels>,
    middle: f32,
    way: &Way,
    trail: &Trail,
    clock: f32,
    screen: &Rc<RefCell<Screen>>,
    window: &mut Window,
) {
    let (w, h) = (f32::from(area.size.width) as usize, f32::from(area.size.height) as usize);
    if w < 8 || h < 8 {
        return;
    }
    let start = (way.start * w as f32) as usize;
    let levels = trail.levels(w - start.min(w - 1), TRIP);
    let speed = (w - start) as f32 / TRIP;
    let mut out = vec![0u8; w * h * 4];
    let mut columns: Vec<Column> = Vec::with_capacity(w);
    for x in 0..w {
        columns.push(Column::at(x, start, w, h, middle, &levels, way, trail, clock));
    }
    let drift = clock * speed;
    for (y, row) in out.chunks_exact_mut(w * 4).enumerate() {
        let (fy, up) = (y as f32, y as f32 / h as f32);
        for (x, (to, c)) in row.chunks_exact_mut(4).zip(&columns).enumerate() {
            // The room: a little lighter around the light.
            let away = (fy - middle * h as f32) / h as f32;
            let haze = c.haze / (1.0 + away * away * 26.0);
            let mut light = blend(way.ground, c.colour, haze * 0.20);
            let shade = 1.0 - 0.45 * up * up;
            light = light.map(|v| v * shade);
            if c.power > 0.0 {
                let mut sum = 0.0;
                for s in &c.strands {
                    let d = (fy - s.y).abs() * s.lean;
                    sum += s.bright / (1.0 + d * d * 0.55) + s.bright * 0.10 / (1.0 + d * 0.16);
                }
                let sum = sum * c.power;
                let core = 1.0 - (-sum * 0.9).exp();
                let white = (sum - 0.9).max(0.0) * 0.35;
                for (v, k) in light.iter_mut().zip(c.colour) {
                    *v += k * core + white.min(0.6);
                }
            }
            if c.dust > 0.01 {
                let spread = away * h as f32 / (h as f32 * (0.05 + 0.20 * c.dust));
                let thick = (-spread * spread).exp() * c.dust;
                let grain = hash((x as f32 - drift).floor() as i32, y as i32);
                let lit = smooth(1.0 - 0.50 * thick, 1.0, grain);
                for v in &mut light {
                    *v += lit * (0.35 + 0.4 * thick);
                }
            }
            for (gate, on) in c.gate {
                let beam = gate * if on { 1.0 } else { 0.28 };
                for (v, k) in light.iter_mut().zip(if on { c.colour } else { [0.5, 0.47, 0.43] }) {
                    *v += k * beam * (0.25 + 0.9 / (1.0 + away * away * 30.0));
                }
            }
            for (channel, v) in [light[2], light[1], light[0]].into_iter().enumerate() {
                to[channel] = (v.clamp(0.0, 1.0) * 255.0) as u8;
            }
            to[3] = 255;
        }
    }
    screen.borrow_mut().show(area, px(10.), picture(w as u32, h as u32, out), window);
}

struct Strand {
    y: f32,
    /// Steep strands are as thin as flat ones.
    lean: f32,
    bright: f32,
}

struct Column {
    strands: [Strand; 5],
    colour: Rgb,
    power: f32,
    dust: f32,
    haze: f32,
    gate: [(f32, bool); 3],
}

impl Column {
    #[expect(clippy::too_many_arguments, reason = "one call, in the loop above")]
    fn at(x: usize, start: usize, w: usize, h: usize, middle: f32, levels: &[[f32; 2]], way: &Way, trail: &Trail, clock: f32) -> Self {
        let across = x as f32 / w as f32;
        let wide = 26.0 / w as f32;
        let passed = way.gates.map(|g| smooth(g - wide, g + wide, across));
        let mut colour = way.colours[0].unwrap_or([0.9; 3]);
        for (to, part) in way.colours[1..].iter().zip(passed) {
            if let Some(to) = to {
                colour = blend(colour, *to, part);
            }
        }
        let gate = std::array::from_fn(|i| {
            let d = (across - way.gates[i]).abs() * w as f32;
            (0.7 / (1.0 + d * d * 1.4), way.colours[i + 1].is_some())
        });
        let level = if x >= start { levels.get(x - start).copied().unwrap_or_default() } else { [0.0; 2] };
        let part = passed[0];
        let heard = level[0] + (level[1] - level[0]) * part;
        let floor = trail.floor[0] + (trail.floor[1] - trail.floor[0]) * part;
        let voice = smooth(floor + 0.03, floor + 0.22, heard) * heard;
        // It grows out of the mic, and ends where nobody listens.
        let born = smooth(start as f32, start as f32 + 70.0, x as f32);
        let end = if way.apps == 0 { 1.0 - smooth(way.gates[2] - 0.05, way.gates[2] + 0.06, across) } else { 1.0 };
        let there = if way.live { born * end } else { 0.0 };
        let tall = h as f32 * (0.012 + 0.265 * voice.powf(1.2)) * there;
        let twist = if way.effects { passed[1] } else { 0.0 };
        let fx = x as f32;
        let strands = std::array::from_fn(|k| {
            let n = k as f32;
            let (a, b) = (0.021 + 0.0063 * n, 0.047 + 0.0041 * n);
            let wild = 0.13 + 0.02 * n;
            let p = [
                fx * a - clock * (5.2 + n * 0.55) + n * 1.9,
                fx * b - clock * (8.0 - n * 0.8) + n * 0.7,
                fx * wild - clock * 14.0,
            ];
            let size = tall * (1.0 - 0.13 * n);
            let y = p[0].sin() * 0.68 + p[1].sin() * 0.32 + p[2].sin() * 0.45 * twist;
            let slope = p[0].cos() * 0.68 * a + p[1].cos() * 0.32 * b + p[2].cos() * 0.45 * twist * wild;
            Strand {
                y: middle * h as f32 + y * size,
                lean: 1.0 / (1.0 + (slope * size).powi(2)).sqrt(),
                bright: [1.0, 0.62, 0.45, 0.32, 0.24][k],
            }
        });
        Self {
            strands,
            colour,
            power: there * (0.30 + 1.1 * voice),
            dust: there * (floor * 1.6).min(1.0) * (1.0 - 0.5 * voice),
            haze: there * (0.25 + voice),
            gate,
        }
    }
}

/// Height over a spectrum's points at a place between them.
fn between(points: &[f32], at: f32) -> f32 {
    let last = points.len() - 1;
    let i = (at as usize).min(last);
    let t = at - i as f32;
    let p = |j: isize| points[(i as isize + j).clamp(0, last as isize) as usize];
    let (a, b, c, d) = (p(-1), p(0), p(1), p(2));
    b + 0.5 * t * (c - a + t * (2.0 * a - 5.0 * b + 4.0 * c - d + t * (3.0 * (b - c) + d - a)))
}

/// The two spectra as light on a tube that keeps glowing for a moment. `before` and `after` are
/// heights from 0 to 1.
pub fn paint_tube(
    area: Bounds<Pixels>,
    before: &[f32],
    after: &[f32],
    colours: [Rgb; 3],
    screen: &Rc<RefCell<Screen>>,
    window: &mut Window,
) {
    let (w, h) = (f32::from(area.size.width) as usize, f32::from(area.size.height) as usize);
    if w < 8 || h < 8 {
        return;
    }
    let [plain, line, high] = colours;
    let screen = &mut *screen.borrow_mut();
    let keep = screen.fade(0.16);
    if screen.glow.len() != w * h {
        screen.glow = vec![0.0; w * h];
    }
    let curve = |points: &[f32]| -> Vec<f32> {
        if points.is_empty() {
            return vec![-1.0; w];
        }
        let step = (points.len() - 1) as f32 / (w - 1) as f32;
        (0..w).map(|x| between(points, x as f32 * step).clamp(0.0, 1.0) * h as f32).collect()
    };
    let (raw, heard) = (curve(before), curve(after));
    let lean = |curve: &[f32], x: usize| {
        let slope = (curve[(x + 1).min(w - 1)] - curve[x.saturating_sub(1)]) / 2.0;
        1.0 / (1.0 + slope * slope).sqrt()
    };
    let (raw_lean, heard_lean): (Vec<f32>, Vec<f32>) =
        (0..w).map(|x| (lean(&raw, x), lean(&heard, x))).unzip();
    let tint: Vec<Rgb> = (0..w).map(|x| blend(line, high, smooth(0.25, 0.95, x as f32 / w as f32))).collect();
    let mut out = vec![0u8; w * h * 4];
    for (y, (row, glow)) in out.chunks_exact_mut(w * 4).zip(screen.glow.chunks_exact_mut(w)).enumerate() {
        let up = (h - y) as f32;
        // Every third line is a touch darker, as on a tube.
        let scan = if y % 3 == 0 { 0.86 } else { 1.0 };
        for x in 0..w {
            let (top, was) = (heard[x], raw[x]);
            let d = (up - top) * heard_lean[x];
            let edge = 1.25 / (1.0 + d * d * 0.50) + 0.20 / (1.0 + d.abs() * 0.10);
            let under = if up < top { 0.10 + 0.34 * (up / top.max(1.0)).powi(2) } else { 0.0 };
            let old = &mut glow[x];
            *old = (*old * keep).max(under * 0.8 + 0.5 / (1.0 + d * d * 0.2));
            let light = edge.max(0.0) * 0.8 + under + *old * 0.30;
            // What was taken out stands above the line as smoke.
            let smoke = if up < was && up > top { 0.12 + 0.20 * (up - top) / (was - top).max(1.0) } else { 0.0 };
            let rim = (up - was) * raw_lean[x];
            let smoke = smoke + if was > top + 1.0 { 0.28 / (1.0 + rim * rim * 0.8) } else { 0.0 };
            let to = &mut row[x * 4..x * 4 + 4];
            for (channel, i) in [2, 1, 0].into_iter().enumerate() {
                let v = 0.030 + (tint[x][i] * light + (light - 1.05).max(0.0) * 0.5 + plain[i] * smoke) * scan;
                to[channel] = (v.clamp(0.0, 1.0) * 255.0) as u8;
            }
            to[3] = 255;
        }
    }
    screen.show(area, px(5.), picture(w as u32, h as u32, out), window);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_trail_remembers_how_loud_it_was() {
        let mut trail = Trail::new();
        assert_eq!(trail.now(), 0.0);
        let now = Instant::now();
        for i in 0..40u64 {
            let loud = if i < 20 { 1.0 } else { 0.2 };
            trail.points.push_back((now - Duration::from_millis(50 * i), [loud, loud / 2.0]));
        }
        let levels = trail.levels(100, 1.8);
        assert!((levels[10][0] - 1.0).abs() < 1e-3 && (levels[10][1] - 0.5).abs() < 1e-3);
        assert!((levels[80][0] - 0.2).abs() < 1e-3);
    }

    #[test]
    fn the_noise_floor_finds_the_quiet_between_words() {
        let mut trail = Trail::new();
        for i in 0..200 {
            let level = if i % 20 < 12 { 0.2 } else { 0.002 };
            trail.hear(level, level);
        }
        assert!((trail.floor[0] - height(0.002)).abs() < 0.06, "{}", trail.floor[0]);
        assert!(trail.points.len() <= 200);
    }

    #[test]
    fn a_curve_goes_through_its_points() {
        let points = [0.1, 0.5, 0.2, 0.9];
        for (i, p) in points.iter().enumerate() {
            assert!((between(&points, i as f32) - p).abs() < 1e-6);
        }
    }
}
