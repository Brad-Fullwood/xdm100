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
    /// The spectra as they are drawn now.
    curves: [Vec<f32>; 2],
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

/// A step the voice passes, and the colour it leaves on it. `None` where nothing is changed.
#[derive(Clone, Copy)]
pub struct Stop {
    pub at: f32,
    pub colour: Option<Rgb>,
}

/// The end of the mic that is spoken into, in points of the window.
#[derive(Clone, Copy)]
pub struct Front {
    pub x: f32,
    pub y: f32,
    /// Half its height.
    pub reach: f32,
}

/// What the voice passes on its way, as parts of the width.
#[derive(Clone)]
pub struct Way {
    /// Where the light comes out of the mic, and its colour there.
    pub start: f32,
    /// Where the voice goes into the mic, when the mic is shown.
    pub front: Option<Front>,
    pub colour: Rgb,
    pub stops: Vec<Stop>,
    /// Where it changes from the plain mic to studio sound.
    pub studio: [f32; 2],
    /// Where voice effects begin, when one is on.
    pub effects: Option<f32>,
    /// Where the light fades away, when no program listens.
    pub ends: Option<f32>,
    pub live: bool,
    /// How far the loudest voice swings to each side, as a part of the height.
    pub swing: f32,
    pub ground: Rgb,
}

/// Points of the window for each column that is worked out. The light changes slowly from left to
/// right, and the graphics card smooths what lies between.
const STEP: usize = 2;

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
    let (w, h) = (f32::from(area.size.width) as usize / STEP, f32::from(area.size.height) as usize);
    if w < 8 || h < 8 {
        return;
    }
    let out = draw_way(w, h, middle, way, trail, clock);
    screen.borrow_mut().show(area, px(10.), picture(w as u32, h as u32, out), window);
}

/// A function that also exists for processors with AVX2, where it works on eight points at a time
/// instead of four. Rust builds for the oldest x86-64 processor unless told otherwise.
macro_rules! wide {
    ($name:ident as $body:ident($($arg:ident: $type:ty),* $(,)?) -> $out:ty) => {
        fn $name($($arg: $type),*) -> $out {
            #[cfg(target_arch = "x86_64")]
            if std::is_x86_feature_detected!("avx2") && std::is_x86_feature_detected!("fma") {
                #[target_feature(enable = "avx2,fma")]
                fn fast($($arg: $type),*) -> $out {
                    $body($($arg),*)
                }
                // SAFETY: this processor has just been asked for both.
                return unsafe { fast($($arg),*) };
            }
            $body($($arg),*)
        }
    };
}

wide!(draw_way as way_picture(w: usize, h: usize, middle: f32, way: &Way, trail: &Trail, clock: f32) -> Vec<u8>);
wide!(draw_tube as tube_picture(
    w: usize, h: usize, curves: &[Vec<f32>; 2], colours: [Rgb; 3], glow: &mut [f32], keep: f32,
) -> Vec<u8>);

/// `1 - exp(-x)`, close enough for light and cheap enough for every point.
fn exposed(x: f32) -> f32 {
    1.0 - 1.0 / (1.0 + x + 0.5 * x * x)
}

/// Rows are worked on as plain lists of numbers, which the compiler turns into work on several
/// points at once.
#[inline(always)]
fn way_picture(w: usize, h: usize, middle: f32, way: &Way, trail: &Trail, clock: f32) -> Vec<u8> {
    let start = ((way.start * w as f32).max(0.0) as usize).min(w - 1);
    let levels = trail.levels(w - start, TRIP);
    let drift = clock * (w - start) as f32 / TRIP;
    let columns: Vec<Column> =
        (0..w).map(|x| Column::at(x, start, w, h, middle, &levels, way, trail, clock)).collect();
    let list = |of: &dyn Fn(&Column) -> f32| columns[start..].iter().map(of).collect::<Vec<f32>>();
    let strands: [[Vec<f32>; 3]; 5] = std::array::from_fn(|k| {
        [
            list(&|c| c.strands[k].y),
            list(&|c| c.strands[k].lean.powi(2) * 0.55),
            list(&|c| c.strands[k].bright * c.power * 0.9),
        ]
    });
    let colour: [Vec<f32>; 3] = std::array::from_fn(|i| list(&|c| c.colour[i]));
    let haze = list(&|c| c.haze * 0.20);
    let gates: Vec<(usize, [f32; 4])> = columns
        .iter()
        .enumerate()
        .map(|(x, c)| {
            let (beam, tint) = c.gate;
            let [r, g, b] = tint.unwrap_or([0.14, 0.13, 0.12]);
            (x, [r, g, b, beam])
        })
        .filter(|(_, light)| light[3] > 0.01)
        .collect();
    let dusty: Vec<(usize, f32)> =
        columns.iter().enumerate().filter(|(_, c)| c.dust > 0.01).map(|(x, c)| (x, c.dust)).collect();
    let arriving = way.front.filter(|_| way.live).map(|front| Arriving::new(front, trail, clock));
    let mut out = vec![255u8; w * h * 4];
    let mut sum = vec![0.0f32; w - start];
    let mut light: [Vec<f32>; 3] = std::array::from_fn(|_| vec![0.0f32; w]);
    for (y, row) in out.chunks_exact_mut(w * 4).enumerate() {
        let (fy, up) = (y as f32, y as f32 / h as f32);
        let away = fy / h as f32 - middle;
        // The room: a little lighter around the light.
        let shade = 1.0 - 0.45 * up * up;
        let near = 1.0 / (1.0 + away * away * 26.0);
        sum.fill(0.0);
        for [at, lean, bright] in &strands {
            for (((sum, at), lean), bright) in sum.iter_mut().zip(at).zip(lean).zip(bright) {
                let d2 = (fy - at) * (fy - at) * lean;
                *sum += bright / (1.0 + d2) + bright * 0.10 / (1.0 + d2 * 0.012);
            }
        }
        for ((to, tint), ground) in light.iter_mut().zip(&colour).zip(way.ground) {
            to.fill(ground * shade);
            for (((to, sum), tint), haze) in to[start..].iter_mut().zip(&sum).zip(tint).zip(&haze) {
                let white = ((sum - 0.8).max(0.0) * 0.38).min(0.6);
                *to += tint * exposed(*sum) + (tint - ground) * haze * near * shade + white;
            }
        }
        for (x, dust) in &dusty {
            let spread = away / (0.05 + 0.20 * dust);
            if spread.abs() > 2.2 {
                continue;
            }
            let thick = (-spread * spread).exp() * dust;
            let grain = hash((*x as f32 - drift).floor() as i32, y as i32);
            let lit = smooth(1.0 - 0.50 * thick, 1.0, grain) * (0.35 + 0.4 * thick);
            for to in &mut light {
                to[*x] += lit;
            }
        }
        if let Some(arriving) = &arriving {
            for x in 0..arriving.columns.min(w) {
                let lit = arriving.at((x * STEP) as f32, fy);
                for (to, tint) in light.iter_mut().zip(way.colour) {
                    to[x] += lit * tint;
                }
            }
        }
        let glow = 0.25 + 0.9 / (1.0 + away * away * 30.0);
        for (x, [r, g, b, beam]) in &gates {
            for (to, tint) in light.iter_mut().zip([r, g, b]) {
                to[*x] += tint * beam * glow;
            }
        }
        let [r, g, b] = &light;
        for (((to, r), g), b) in row.as_chunks_mut::<4>().0.iter_mut().zip(r).zip(g).zip(b) {
            to[0] = (b.clamp(0.0, 1.0) * 255.0) as u8;
            to[1] = (g.clamp(0.0, 1.0) * 255.0) as u8;
            to[2] = (r.clamp(0.0, 1.0) * 255.0) as u8;
        }
    }
    out
}

/// The voice on its way into the mic: rounds of sound that spread from the mouth, which is outside
/// the window.
struct Arriving {
    front: Front,
    columns: usize,
    /// How strong the voice is, at the edge of the window and at the mic.
    strength: [f32; 2],
    clock: f32,
}

impl Arriving {
    /// Between two rounds, and how far they go in a second.
    const APART: f32 = 17.0;
    const SPEED: f32 = 88.0;

    fn new(front: Front, trail: &Trail, clock: f32) -> Self {
        // What is at the mic now left the mouth a moment ago.
        let strength = [0, 1].map(|i| {
            let heard = trail.levels(2, 0.24)[i][0];
            smooth(trail.floor[0] + 0.03, trail.floor[0] + 0.22, heard) * heard
        });
        Self { front, columns: (front.x + front.reach) as usize / STEP, strength, clock }
    }

    #[inline(always)]
    fn at(&self, x: f32, y: f32) -> f32 {
        let Front { x: front, y: middle, reach } = self.front;
        let mouth = -0.9 * front;
        let (dx, dy) = (x - mouth, y - middle);
        let far = (dx * dx + dy * dy).sqrt();
        // As wide as the end of the mic when they get there.
        let aside = dy / dx * (front - mouth) / reach;
        let within = 1.0 - smooth(0.45, 1.25, aside.abs());
        if within <= 0.0 {
            return 0.0;
        }
        let part = (x / front).min(1.0);
        let strength = self.strength[0] + (self.strength[1] - self.strength[0]) * part;
        let crest = 0.5 + 0.5 * ((far - self.clock * Self::SPEED) / Self::APART * std::f32::consts::TAU).cos();
        let there = smooth(-4.0, 0.35 * front, x) * (1.0 - smooth(front, front + reach * 0.8, x));
        within * there * (crest.powi(5) * (0.05 + 1.25 * strength) + 0.16 * strength)
    }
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
    /// The nearest step: how bright its beam is here, and its colour.
    gate: (f32, Option<Rgb>),
}

impl Column {
    #[expect(clippy::too_many_arguments, reason = "one call, in the loop above")]
    fn at(x: usize, start: usize, w: usize, h: usize, middle: f32, levels: &[[f32; 2]], way: &Way, trail: &Trail, clock: f32) -> Self {
        let across = x as f32 / w as f32;
        let wide = 26.0 / (w * STEP) as f32;
        let colour = way.stops.iter().filter_map(|s| s.colour.map(|c| (s.at, c))).fold(
            way.colour,
            |colour, (at, to)| blend(colour, to, 0.72 * smooth(at - wide, at + wide, across)),
        );
        let away = |stop: &Stop| (across - stop.at).abs();
        let gate = way.stops.iter().min_by(|a, b| away(a).total_cmp(&away(b))).map_or((0.0, None), |stop| {
            let d = away(stop) * (w * STEP) as f32;
            (0.7 / (1.0 + d * d * 1.4), stop.colour)
        });
        let level = if x >= start { levels.get(x - start).copied().unwrap_or_default() } else { [0.0; 2] };
        let part = smooth(way.studio[0], way.studio[1], across);
        let heard = level[0] + (level[1] - level[0]) * part;
        let floor = trail.floor[0] + (trail.floor[1] - trail.floor[0]) * part;
        let voice = smooth(floor + 0.03, floor + 0.22, heard) * heard;
        // It grows out of the mic, and ends where nobody listens.
        let born = smooth(0.0, 70.0, x as f32 * STEP as f32 - (start * STEP) as f32);
        let end = way.ends.map_or(1.0, |at| 1.0 - smooth(at - 0.05, at + 0.06, across));
        let there = if way.live { born * end } else { 0.0 };
        let tall = h as f32 * (0.012 + way.swing * voice.powf(1.2)) * there;
        let twist = way.effects.map_or(0.0, |at| smooth(at - wide, at + wide, across));
        let fx = (x * STEP) as f32;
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
    let (w, h) = (f32::from(area.size.width) as usize / STEP, f32::from(area.size.height) as usize);
    if w < 8 || h < 8 {
        return;
    }
    let screen = &mut *screen.borrow_mut();
    let keep = screen.fade(0.16);
    if screen.glow.len() != w * h {
        screen.glow = vec![0.0; w * h];
    }
    // The curves follow the readings, which come less often than frames.
    for (shown, to) in screen.curves.iter_mut().zip([before, after]) {
        if shown.len() == to.len() {
            for (shown, to) in shown.iter_mut().zip(to) {
                *shown += (to - *shown) * (1.0 - keep.powf(2.6));
            }
        } else {
            *shown = to.to_vec();
        }
    }
    let out = draw_tube(w, h, &screen.curves, colours, &mut screen.glow, keep);
    screen.show(area, px(5.), picture(w as u32, h as u32, out), window);
}

#[inline(always)]
fn tube_picture(w: usize, h: usize, curves: &[Vec<f32>; 2], colours: [Rgb; 3], glow: &mut [f32], keep: f32) -> Vec<u8> {
    let [plain, line, high] = colours;
    let curve = |points: &Vec<f32>| -> Vec<f32> {
        if points.is_empty() {
            return vec![-9.0; w];
        }
        let step = (points.len() - 1) as f32 / (w - 1) as f32;
        (0..w).map(|x| between(points, x as f32 * step).clamp(0.0, 1.0) * h as f32).collect()
    };
    let [raw, heard] = curves.each_ref().map(curve);
    let lean = |curve: &[f32], x: usize| {
        let slope = (curve[(x + 1).min(w - 1)] - curve[x.saturating_sub(1)]) / (2 * STEP) as f32;
        1.0 / (1.0 + slope * slope)
    };
    let leans: Vec<f32> = (0..w).map(|x| lean(&heard, x)).collect();
    // Without anything taken out there is no rim to draw.
    let rims: Vec<f32> = (0..w).map(|x| lean(&raw, x) * 0.8).collect();
    let tints: [Vec<f32>; 3] = std::array::from_fn(|i| {
        (0..w).map(|x| blend(line, high, smooth(0.25, 0.95, x as f32 / w as f32))[i]).collect()
    });
    let mut out = vec![255u8; w * h * 4];
    let (mut lights, mut smokes) = (vec![0.0f32; w], vec![0.0f32; w]);
    for (y, (row, glow)) in out.chunks_exact_mut(w * 4).zip(glow.chunks_exact_mut(w)).enumerate() {
        let up = (h - y) as f32;
        // Every third line is a touch darker, as on a tube.
        let scan = if y % 3 == 0 { 0.86 } else { 1.0 };
        for (((to, old), top), lean) in lights.iter_mut().zip(glow).zip(&heard).zip(&leans) {
            let d2 = (up - top) * (up - top) * lean;
            let edge = 1.0 / (1.0 + d2 * 0.50) + 0.16 / (1.0 + d2 * 0.006);
            let part = up / top.max(1.0);
            let under = if up < *top { 0.10 + 0.34 * part * part } else { 0.0 };
            *old = (*old * keep).max(under * 0.8 + 0.5 / (1.0 + d2 * 0.2));
            *to = edge + under + *old * 0.30;
        }
        // What was taken out stands above the line as smoke.
        for (((to, was), top), rim) in smokes.iter_mut().zip(&raw).zip(&heard).zip(&rims) {
            let gone = was - top;
            let within = if (up < *was) & (up > *top) { 0.12 + 0.20 * (up - top) / gone.max(1.0) } else { 0.0 };
            let edge = if gone > 1.0 { 0.28 / (1.0 + (up - was) * (up - was) * rim) } else { 0.0 };
            *to = within + edge;
        }
        for ((channel, tint), plain) in [2, 1, 0].into_iter().zip(&tints).zip(plain) {
            let points = row.as_chunks_mut::<4>().0.iter_mut();
            for (((to, light), smoke), tint) in points.zip(&lights).zip(&smokes).zip(tint) {
                let white = (light - 1.05).max(0.0) * 0.5;
                let v = 0.030 + (tint * light + white + plain * smoke) * scan;
                to[channel] = (v.clamp(0.0, 1.0) * 255.0) as u8;
            }
        }
    }
    out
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

    /// Run in release with `--ignored --nocapture` to see what a frame costs.
    #[test]
    #[ignore = "measures, and checks nothing"]
    fn cost_of_a_frame() {
        let mut trail = Trail::new();
        let now = Instant::now();
        for i in 0..160u64 {
            let loud = 0.5 + 0.4 * (i as f32 * 0.7).sin();
            trail.points.push_back((now - Duration::from_millis(50 * i), [loud, loud]));
        }
        trail.floor = [0.4, 0.1];
        let way = Way {
            start: 0.28,
            front: Some(Front { x: 110.0, y: 90.0, reach: 44.0 }),
            colour: [1.0; 3],
            stops: (0..10).map(|i| Stop { at: 0.3 + 0.07 * i as f32, colour: Some([1.0; 3]) }).collect(),
            studio: [0.5, 0.8],
            effects: Some(0.8),
            ends: None,
            live: true,
            swing: 0.265,
            ground: [0.07; 3],
        };
        let curves = [vec![0.5; 96], vec![0.4; 96]];
        let mut glow = vec![0.0; 1160 / STEP * 226];
        // Time on the processor, so that other work on the computer does not count.
        let spent = || {
            let stat = std::fs::read_to_string("/proc/thread-self/schedstat").unwrap();
            stat.split(' ').next().unwrap().parse::<u64>().unwrap()
        };
        let timed = |name: &str, run: &mut dyn FnMut()| {
            let best = (0..60)
                .map(|_| {
                    let from = spent();
                    run();
                    spent() - from
                })
                .min();
            println!("{name}: {:.2} ms", best.unwrap() as f32 / 1e6);
        };
        timed("way", &mut || drop(std::hint::black_box(draw_way(1240 / STEP, 304, 0.415, &way, &trail, 3.0))));
        timed("tube", &mut || drop(std::hint::black_box(draw_tube(1160 / STEP, 226, &curves, [[0.5; 3]; 3], &mut glow, 0.9))));
    }
}
