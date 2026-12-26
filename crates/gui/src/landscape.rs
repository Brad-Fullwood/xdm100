//! A voice as a landscape: time runs from left to right, low notes are at the back and high ones in
//! front, and loud is high. Drawn point by point on the processor, one column at a time from front
//! to back, so nothing hidden is worked on.
use crate::light::{Rgb, smooth};
use xdm100_core::studio::{SPECTRUM, spectrum_freq};

/// Half the width of the land. Everything else is measured against it.
const HALF: f32 = 1.6;
/// From the highest notes to the lowest.
const DEEP: f32 = 1.25;
/// The highest mountain.
const HIGH: f32 = 0.46;
/// From the middle of the land to the eye, over the ground.
const AWAY: f32 = 3.5;
/// Room under the front edge, in pixels, for two lines of words.
const WORDS: f32 = 46.0;
/// Room over a strip for its title.
const TITLE: f32 = 40.0;
/// The pitch line floats over the back edge, clear of the loudest hill under it.
const LINE_LOW: f32 = 0.66;
const LINE_TALL: f32 = 0.20;
/// The lowest and the highest usual pitch, as heights for [`Camera::point`].
pub const BAND: [f32; 2] = [LINE_LOW / HIGH, (LINE_LOW + LINE_TALL) / HIGH];
/// The middle of the pitch line, as a height for [`Camera::point`].
pub const MELODY: f32 = (LINE_LOW + LINE_TALL * 0.5) / HIGH;

/// Speech falls by about 5 dB an octave, so an S would be a molehill beside a vowel.
fn lift(point: usize) -> f32 {
    let octaves = (spectrum_freq(point) as f32 / 400.0).log2();
    if octaves > 0.0 { octaves * 5.0 } else { octaves * 1.5 }
}

pub fn rise(db: f32) -> f32 {
    ((db + 64.0) / 46.0).clamp(0.0, 1.15).powf(1.35)
}

/// Heights from 0 to 1 for each row of time and each of the [`SPECTRUM`] points.
#[derive(Clone, Default)]
pub struct Heights(pub Vec<f32>);

impl Heights {
    /// From levels where 0 is -100 dB and 255 is full scale.
    pub fn of(levels: &[u8]) -> Self {
        let lift: Vec<f32> = (0..SPECTRUM).map(lift).collect();
        let raw: Vec<f32> =
            levels.iter().enumerate().map(|(i, v)| rise(f32::from(*v) / 2.55 - 100.0 + lift[i % SPECTRUM])).collect();
        // Single points are noise, and needles look like it.
        let rows = raw.len() / SPECTRUM;
        let raw: Vec<f32> = (0..raw.len())
            .map(|i| {
                let near = |by: usize| {
                    let (before, after) = (i.checked_sub(by * SPECTRUM), i + by * SPECTRUM);
                    before.map_or(0.0, |i| raw[i]) + raw.get(after).copied().unwrap_or(0.0)
                };
                raw[i] * 0.36 + near(1) * 0.24 + near(2) * 0.08
            })
            .collect();
        let at = |row: usize, point: usize| raw[row * SPECTRUM + point];
        let mut even = Vec::with_capacity(raw.len());
        for row in 0..rows {
            let (last, next) = (row.saturating_sub(1), (row + 1).min(rows - 1));
            for p in 0..SPECTRUM {
                let (left, right) = (p.saturating_sub(1), (p + 1).min(SPECTRUM - 1));
                even.push(
                    at(row, p) * 0.40
                        + (at(last, p) + at(next, p)) * 0.17
                        + (at(row, left) + at(row, right)) * 0.13,
                );
            }
        }
        Self(even)
    }

    pub fn flat(rows: usize) -> Self {
        Self(vec![0.0; rows * SPECTRUM])
    }

    /// Adds the levels in dB that are heard now, and forgets the oldest row.
    pub fn push(&mut self, levels: &[f32], louder: f32) {
        let new: Vec<f32> = levels.iter().enumerate().map(|(p, db)| rise(db + louder + lift(p))).collect();
        self.0.rotate_left(SPECTRUM);
        let from = self.0.len() - SPECTRUM;
        for (p, to) in self.0[from..].iter_mut().enumerate() {
            let at = |p: usize| new.get(p).copied().unwrap_or(0.0);
            *to = at(p) * 0.6 + (at(p.saturating_sub(1)) + at((p + 1).min(SPECTRUM - 1))) * 0.2;
        }
    }

    pub fn rows(&self) -> usize {
        self.0.len() / SPECTRUM
    }

    /// The height at a part of the time and of the notes.
    pub fn at(&self, [time, note]: [f32; 2]) -> f32 {
        let row = (time * (self.rows().max(1) - 1) as f32) as usize;
        self.0.get(row * SPECTRUM + (note * (SPECTRUM - 1) as f32) as usize).copied().unwrap_or(0.0)
    }
}

/// Where the eye is. Seen from the front, both are 0.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Eye {
    /// To the side, in radians.
    pub turn: f32,
    /// Up or down.
    pub rise: f32,
    /// How many times wider than true the land may be drawn to fill a low, wide picture.
    pub stretch: f32,
}

impl Default for Eye {
    fn default() -> Self {
        Self { turn: 0.0, rise: 0.0, stretch: 1.0 }
    }
}

impl Eye {
    /// For a strip along the page.
    pub const STRIP: Self = Self { turn: 0.0, rise: -0.55, stretch: 4.0 };
}

/// Turns places of the land into points of the picture.
#[derive(Clone, Copy)]
pub struct Camera {
    sin: f32,
    cos: f32,
    up: f32,
    /// Across and up.
    zoom: [f32; 2],
    middle: [f32; 2],
}

impl Camera {
    pub fn new(w: f32, h: f32, eye: Eye) -> Self {
        let (sin, cos) = eye.turn.sin_cos();
        let mut camera = Self { sin, cos, up: 1.75 + eye.rise, zoom: [1.0; 2], middle: [0.0; 2] };
        // As large as fits, with the melody over the back edge.
        let back = if eye.stretch > 1.0 { HIGH } else { LINE_LOW + LINE_TALL * 1.2 };
        let corners = [(-HALF, -1.0, 0.0), (HALF, -1.0, 0.0), (-HALF, 1.0, 0.0), (HALF, 1.0, 0.0), (-HALF, 1.0, back), (HALF, 1.0, back)]
            .map(|(x, z, height)| camera.place(x, z * DEEP / 2.0, height));
        let words = if eye.stretch > 1.0 { 28.0 } else { WORDS };
        let ends = |i: usize| {
            corners.iter().fold([f32::MAX, f32::MIN], |[low, high], c| [low.min(c[i]), high.max(c[i])])
        };
        let ([left, right], [top, bottom]) = (ends(0), ends(1));
        // A live one has a scale at both sides, clear of the hills, which stay as large in a narrow picture.
        let (wide, centre) = if eye.stretch > 1.0 { (w - 192.0, w / 2.0 - 20.0) } else { (w * 0.87, w * 0.475) };
        let (across, up) = (wide.max(60.0) / (right - left), (h - words - if eye.stretch > 1.0 { TITLE } else { 0.0 }).max(40.0) * 0.97 / (bottom - top));
        // It may be drawn taller than true too, so that it fills a high picture.
        let up = up.min(across * if eye.stretch > 1.0 { 2.0 } else { 1.5 });
        // Without a scale at its sides it may be drawn up to twice as wide as true, to fill a low picture.
        camera.zoom = [across.min(up * if eye.stretch > 1.0 { eye.stretch } else { 2.0 }), up];
        camera.middle = [
            centre - camera.zoom[0] * (left + right) / 2.0,
            h - words - camera.zoom[1] * bottom,
        ];
        camera
    }

    /// `x` and `z` from the middle of the land, and the height over it.
    fn place(&self, x: f32, z: f32, height: f32) -> [f32; 2] {
        let across = x * self.cos - z * self.sin;
        let depth = AWAY + x * self.sin + z * self.cos;
        [
            self.middle[0] + self.zoom[0] * across / depth,
            self.middle[1] + self.zoom[1] * (self.up - height) / depth,
        ]
    }

    /// The point of the picture for a part of the time and of the notes, both from 0 to 1.
    pub fn point(&self, time: f32, note: f32, height: f32) -> [f32; 2] {
        self.place((time * 2.0 - 1.0) * HALF, (0.5 - note) * DEEP, height * HIGH)
    }

    /// The part of the time and the note that lie flat under a point of the picture.
    pub fn under(&self, x: f32, y: f32) -> Option<[f32; 2]> {
        let depth = self.zoom[1] * self.up / (y - self.middle[1]).max(1.0);
        let across = (x - self.middle[0]) / self.zoom[0] * depth;
        let deep = depth - AWAY;
        let (gx, gz) = (across * self.cos + deep * self.sin, deep * self.cos - across * self.sin);
        let (time, note) = ((gx / HALF + 1.0) / 2.0, 0.5 - gz / DEEP);
        ((-0.01..=1.01).contains(&time) && (-0.05..=1.05).contains(&note))
            .then(|| [time.clamp(0.0, 1.0), note.clamp(0.0, 1.0)])
    }

    /// The part of the time over the back edge, for the pitch line and the peaks that stand out over the land.
    pub fn over(&self, x: f32, y: f32) -> Option<f32> {
        let (z, k) = (DEEP / 2.0, (x - self.middle[0]) / self.zoom[0]);
        let gx = (z * self.sin + k * (AWAY + z * self.cos)) / (self.cos - k * self.sin);
        let time = (gx / HALF + 1.0) / 2.0;
        ((0.0..=1.0).contains(&time) && y < self.point(time, 0.0, 0.0)[1]).then_some(time)
    }
}

/// The lamps of the desk for what the mic hears, and the paint of studio sound for the rest.
pub const COLOURS: [[Rgb; 3]; 2] = [
    [[0.42, 0.12, 0.05], [0.96, 0.46, 0.13], [1.0, 0.86, 0.58]],
    [[0.04, 0.17, 0.30], [0.12, 0.62, 0.74], [0.75, 0.98, 1.0]],
];

pub struct Scene<'a> {
    pub heights: &'a [Heights; 2],
    /// How much of the second land shows for each row of time, from 0 to 1.
    pub second: &'a [f32],
    /// For each row from 0 to 1, or less than 0 where there is no pitch.
    pub pitch: &'a [f32],
    /// The row that is heard now.
    pub head: Option<f32>,
    /// Low land, slopes and peaks, for both.
    pub colours: [[Rgb; 3]; 2],
    pub ground: Rgb,
    /// How many rows the land has moved to the left.
    pub shift: f32,
    /// From 0 to 1 while the land comes up.
    pub grown: f32,
}

fn mix(a: Rgb, b: Rgb, part: f32) -> Rgb {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * part)
}

/// The land as it is now, with the light on it.
struct Land {
    rows: usize,
    height: Vec<f32>,
    colour: Vec<Rgb>,
}

impl Land {
    fn new(scene: &Scene) -> Self {
        let rows = scene.second.len();
        let [a, b] = &scene.heights.each_ref().map(|h| &h.0);
        let mut height = Vec::with_capacity(rows * SPECTRUM);
        for (row, part) in scene.second.iter().enumerate() {
            let at = row * SPECTRUM..(row + 1) * SPECTRUM;
            // The place that is heard now stands up a little.
            let near = scene.head.map_or(0.0, |head| (-((row as f32 - head) / 5.0).powi(2)).exp());
            let grown = scene.grown * (1.0 + 0.16 * near);
            height.extend(a[at.clone()].iter().zip(&b[at]).map(|(a, b)| (a + (b - a) * part) * grown));
        }
        let get = |row: usize, p: usize| height[row * SPECTRUM + p];
        let mut colour = Vec::with_capacity(height.len());
        for row in 0..rows {
            let (last, next) = (row.saturating_sub(1), (row + 1).min(rows - 1));
            let ramp: [Rgb; 3] =
                std::array::from_fn(|i| mix(scene.colours[0][i], scene.colours[1][i], scene.second[row]));
            // What has been heard glows for a while, and what comes is darker.
            let heard = scene.head.map_or(0.55, |head| {
                let ago = head - row as f32;
                if ago < 0.0 { 0.34 + 0.9 * (ago / 3.0).exp() } else { 0.40 + 0.85 * (-ago / 26.0).exp() }
            });
            for p in 0..SPECTRUM {
                let h = get(row, p);
                let (left, right) = (p.saturating_sub(1), (p + 1).min(SPECTRUM - 1));
                let slope = [
                    (get(next, p) - get(last, p)) * HIGH * rows as f32 / (HALF * 4.0),
                    (get(row, right) - get(row, left)) * HIGH * SPECTRUM as f32 / (DEEP * 2.0),
                ];
                // Light from the left, in front and above.
                let length = (1.0 + slope[0] * slope[0] + slope[1] * slope[1]).sqrt();
                let lit = ((-0.62 * slope[0] + 0.30 * -slope[1] + 0.72) / length).max(0.0);
                let tint = if h < 0.45 { mix(ramp[0], ramp[1], h / 0.45) } else { mix(ramp[1], ramp[2], ((h - 0.45) / 0.5).min(1.0)) };
                let own = h * h * 1.5;
                let glow = (0.10 + 0.95 * lit) * (0.16 + h) + own * heard;
                colour.push(tint.map(|c| c * glow * (0.45 + heard)));
            }
        }
        Self { rows, height, colour }
    }
}

/// The most points across that are worked out. The graphics card widens the picture to its place,
/// so that a window over a whole 4K monitor costs little more than one on a laptop.
const WIDEST: usize = 1600;

/// How many points across a picture for a place of this width has.
pub fn across(w: usize) -> usize {
    w.min(WIDEST)
}

/// Rows of the land for a place of `w` by `h`, as blue, green, red and 255 for each point. A row
/// has [`across`] points.
pub fn draw(w: usize, h: usize, eye: Eye, scene: &Scene) -> Vec<u8> {
    const WORKERS: usize = 4;
    let land = Land::new(scene);
    let camera = Camera::new(w as f32, h as f32, eye);
    // Columns lie one after the other, so that threads can share the work.
    let (place, w) = (w as f32, across(w));
    let wide = place / w as f32;
    let mut columns = vec![[0.0f32; 3]; w * h];
    let each = w.div_ceil(WORKERS);
    std::thread::scope(|scope| {
        for (n, part) in columns.chunks_mut(each * h).enumerate() {
            let (land, camera) = (&land, &camera);
            scope.spawn(move || {
                for (i, column) in part.chunks_mut(h).enumerate() {
                    draw_column(column, ((n * each + i) as f32 + 0.5) * wide, camera, land, scene);
                }
            });
        }
    });
    let glow = Glow::new(&columns, w, h, wide);
    // Steps between columns show more when the picture is widened.
    let [middle, beside, outer] = if wide > 1.2 { [0.32, 0.23, 0.11] } else { [0.56, 0.22, 0.0] };
    let places: Vec<_> = (0..w).map(|x| Glow::place(x, glow.w)).collect();
    let mut out = vec![255u8; w * h * 4];
    let each = h.div_ceil(WORKERS);
    std::thread::scope(|scope| {
        for (n, part) in out.chunks_mut(each * w * 4).enumerate() {
            let (columns, glow, places) = (&columns, &glow, &places);
            scope.spawn(move || {
                // The glow is soft, so one row of it serves the points of a row.
                let rows: Vec<Vec<Rgb>> = (0..part.len() / (w * 4)).map(|i| glow.row(n * each + i)).collect();
                // A few columns at a time, because the points of a row lie far apart.
                for from in (0..w).step_by(16) {
                    for (i, (row, glow)) in part.chunks_mut(w * 4).zip(&rows).enumerate() {
                        let y = n * each + i;
                        for x in from..(from + 16).min(w) {
                            let at = |x: usize| &columns[x.min(w - 1) * h + y];
                            let (left, here, right) = (at(x.saturating_sub(1)), at(x), at(x + 1));
                            let (lefter, righter) = (at(x.saturating_sub(2)), at(x + 2));
                            let (first, next, part) = places[x];
                            let glow = mix(glow[first], glow[next], part);
                            let light: Rgb = std::array::from_fn(|c| {
                                // Steep slopes end in steps from one column to the next.
                                let c = here[c] * middle + (left[c] + right[c]) * beside + (lefter[c] + righter[c]) * outer + glow[c];
                                // Bright light turns white before it stops getting brighter.
                                (c / (1.0 + c * 0.28)).min(1.0) * 255.0
                            });
                            row[x * 4..x * 4 + 3].copy_from_slice(&[light[2] as u8, light[1] as u8, light[0] as u8]);
                        }
                    }
                }
            });
        }
    });
    out
}

fn draw_column(column: &mut [Rgb], x: f32, camera: &Camera, land: &Land, scene: &Scene) {
    let h = column.len() as f32;
    let across = (x - camera.middle[0]) / camera.zoom[0];
    // From the eye through this column, over the ground: `from + depth * along`.
    let along = [across * camera.cos + camera.sin, camera.cos - across * camera.sin];
    let from = [-AWAY * camera.sin, -AWAY * camera.cos];
    let (mut near, mut far) = (0.5f32, 9.0f32);
    for (from, along, half) in [(from[0], along[0], HALF), (from[1], along[1], DEEP / 2.0)] {
        if along.abs() < 1e-5 {
            if from.abs() > half {
                far = 0.0;
            }
            continue;
        }
        let (a, b) = ((-half - from) / along, (half - from) / along);
        near = near.max(a.min(b));
        far = far.min(a.max(b));
    }
    let back = (h * 0.5, h);
    for (y, to) in column.iter_mut().enumerate() {
        // A little light behind the land.
        let shade = 1.0 - 0.35 * ((y as f32 - back.0) / back.1).abs();
        *to = scene.ground.map(|c| c * shade);
    }
    if far <= near {
        return;
    }
    let steps = ((far - near) * 210.0).ceil() as usize;
    let screen = |height: f32, depth: f32| camera.middle[1] + camera.zoom[1] * (camera.up - height) / depth;
    // Everything below this is drawn already.
    let mut top = screen(0.0, near).min(h);
    let mut last = [0.0f32; 3];
    let mut hidden = false;
    let last_row = land.rows as f32 - 1.0;
    for step in 0..=steps {
        let depth = near + (far - near) * step as f32 / steps as f32;
        let (gx, gz) = (from[0] + depth * along[0], from[1] + depth * along[1]);
        let row = ((gx / HALF + 1.0) / 2.0 * last_row + scene.shift).clamp(0.0, last_row);
        let point = ((0.5 - gz / DEEP) * (SPECTRUM - 1) as f32).clamp(0.0, (SPECTRUM - 1) as f32);
        let (r, p) = (row as usize, point as usize);
        let (fr, fp) = (row - r as f32, point - p as f32);
        let (r1, p1) = ((r + 1).min(land.rows - 1), (p + 1).min(SPECTRUM - 1));
        let parts = [(r, p, (1.0 - fr) * (1.0 - fp)), (r1, p, fr * (1.0 - fp)), (r, p1, (1.0 - fr) * fp), (r1, p1, fr * fp)];
        let mut height = 0.0;
        for (r, p, part) in parts {
            height += land.height[r * SPECTRUM + p] * part;
        }
        let y = screen(height * HIGH, depth);
        // Most of the land is behind something nearer.
        if y >= top && step > 0 {
            hidden = true;
            continue;
        }
        let mut colour = [0.0f32; 3];
        for (r, p, part) in parts {
            let c = land.colour[r * SPECTRUM + p];
            (0..3).for_each(|i| colour[i] += c[i] * part);
        }
        // Lines along the time, like the rows of a printed map.
        let line = (point / 5.0).fract();
        let line = (1.0 - (line.min(1.0 - line) * 5.0 / 0.42).min(1.0)) * (0.12 + height);
        let fog = 1.0 - 0.45 * (gz / DEEP + 0.5);
        for c in &mut colour {
            *c = *c * (1.0 + 2.6 * line) * fog;
        }
        if step == 0 {
            // The cut through the land at its edge.
            last = colour.map(|c| c * 0.25);
        } else if hidden {
            last = colour;
        }
        hidden = false;
        if y < top {
            let (from, to) = (y.max(0.0), top);
            let (a, b) = (from as usize, (to.ceil() as usize).min(column.len()));
            let span = (top - y).max(1.0);
            for (i, point) in column[a..b].iter_mut().enumerate() {
                let i = (a + i) as f32;
                let cover = (to.min(i + 1.0) - from.max(i)).clamp(0.0, 1.0);
                let part = ((top - i - 0.5) / span).clamp(0.0, 1.0);
                let light = mix(last, colour, part);
                // The lowest point of a span shares its place with the one below it.
                (0..3).for_each(|c| point[c] += (light[c] - point[c]) * cover);
            }
            top = y.max(0.0);
        }
        last = colour;
    }
    draw_pitch(column, x, camera, scene);
}

/// The melody as a line of light over the back edge.
fn draw_pitch(column: &mut [Rgb], x: f32, camera: &Camera, scene: &Scene) {
    let across = (x - camera.middle[0]) / camera.zoom[0];
    let along = [across * camera.cos + camera.sin, camera.cos - across * camera.sin];
    let from = [-AWAY * camera.sin, -AWAY * camera.cos];
    let depth = (DEEP / 2.0 - from[1]) / along[1];
    let time = ((from[0] + depth * along[0]) / HALF + 1.0) / 2.0;
    if !(0.0..1.0).contains(&time) || scene.pitch.is_empty() {
        return;
    }
    let row = time * (scene.pitch.len() - 1) as f32;
    let (a, b) = (scene.pitch[row as usize], scene.pitch[(row as usize + 1).min(scene.pitch.len() - 1)]);
    if a < 0.0 || b < 0.0 {
        return;
    }
    let hz = a + (b - a) * row.fract();
    let y = camera.middle[1] + camera.zoom[1] * (camera.up - (LINE_LOW + LINE_TALL * hz) * scene.grown) / depth;
    let near = scene.head.map_or(0.5, |head| {
        let ago = head - row;
        if ago < 0.0 { 0.30 } else { 0.42 + 1.4 * (-ago / 14.0).exp() }
    });
    let lean = 1.0 / (1.0 + ((b - a) * LINE_TALL * camera.zoom[1] / depth * 0.35).powi(2));
    let tint = [1.0, 0.93, 0.80];
    let (first, last) = ((y - 14.0).max(0.0) as usize, ((y + 14.0).max(0.0) as usize).min(column.len()));
    for (i, point) in column.iter_mut().enumerate().take(last).skip(first) {
        let d2 = (i as f32 + 0.5 - y).powi(2) * lean;
        let light = near * (0.95 / (1.0 + d2 * 0.9) + 0.10 / (1.0 + d2 * 0.05) - 0.012).max(0.0);
        (0..3).for_each(|c| point[c] += tint[c] * light);
    }
}

/// Light that spills over from what is bright, kept small because it is soft.
struct Glow {
    light: Vec<Rgb>,
    w: usize,
    h: usize,
}

impl Glow {
    const SMALL: usize = 4;

    /// `wide` is how many pixels a point across fills.
    fn new(columns: &[Rgb], w: usize, h: usize, wide: f32) -> Self {
        const SMALL: usize = Glow::SMALL;
        let (sw, sh) = (w / SMALL, h / SMALL);
        let mut light = vec![[0.0f32; 3]; sw * sh];
        for (x, column) in light.chunks_mut(sh).enumerate() {
            // Every second column is enough for an average.
            for dx in (0..SMALL).step_by(2) {
                let from = &columns[(x * SMALL + dx) * h..][..h];
                for (to, from) in column.iter_mut().zip(from.as_chunks::<SMALL>().0) {
                    for from in from {
                        (0..3).for_each(|c| to[c] += (from[c] - 0.45).max(0.0) * 0.75 / (SMALL * SMALL / 2) as f32);
                    }
                }
            }
        }
        for _ in 0..2 {
            light = soften(&light, sw, sh, 1, sh, 7);
            light = soften(&light, sw, sh, sh, 1, ((7.0 / wide).round() as usize).max(1));
        }
        Self { light, w: sw, h: sh }
    }

    /// The two small points beside a point, and the part of the second.
    fn place(at: usize, count: usize) -> (usize, usize, f32) {
        let at = ((at as f32 + 0.5) / Self::SMALL as f32 - 0.5).clamp(0.0, count as f32 - 1.0);
        (at as usize, (at as usize + 1).min(count - 1), at.fract())
    }

    /// The small points across at the height `y`.
    fn row(&self, y: usize) -> Vec<Rgb> {
        let (first, next, part) = Self::place(y, self.h);
        self.light.chunks(self.h).map(|column| mix(column[first], column[next], part)).collect()
    }
}

/// The average of `reach` points to both sides, along steps of `step`.
fn soften(from: &[Rgb], w: usize, h: usize, step: usize, line: usize, reach: usize) -> Vec<Rgb> {
    let length = if step == 1 { h } else { w };
    let mut out = vec![[0.0; 3]; from.len()];
    for n in 0..from.len() / length {
        let start = n * line;
        let mut sum = [0.0f32; 3];
        for i in 0..reach.min(length) {
            (0..3).for_each(|c| sum[c] += from[start + i * step][c]);
        }
        for i in 0..length {
            if i + reach < length {
                (0..3).for_each(|c| sum[c] += from[start + (i + reach) * step][c]);
            }
            if i > reach {
                (0..3).for_each(|c| sum[c] -= from[start + (i - reach - 1) * step][c]);
            }
            out[start + i * step] = sum.map(|s| s / (2 * reach + 1) as f32);
        }
    }
    out
}

/// The notes at the edges of the band for a voice with these usual ones, in Hz.
pub fn band(low: f32, high: f32) -> [f32; 2] {
    // At least a few notes, so that a flat voice does not look like a song.
    [low * 0.92, (high * 1.08).max(low * 0.92 * 0.2f32.exp())]
}

/// The pitch from 0 to 1 between the edges of the band, on the scale that ears use.
pub fn pitch_line(pitch: &[f32], low: f32, high: f32) -> Vec<f32> {
    let [low, high] = band(low, high).map(f32::ln);
    pitch
        .iter()
        .map(|hz| if *hz > 0.0 { ((hz.ln() - low) / (high - low)).clamp(0.0, 1.02) } else { -1.0 })
        .collect()
}

/// Which land shows where, while one takes the place of the other from the row `from` outwards.
/// `part` goes from 0 to 1.
pub fn wave(rows: usize, from: f32, part: f32) -> Vec<f32> {
    let reach = part * (rows as f32 + 60.0);
    (0..rows).map(|row| smooth(0.0, 50.0, reach - (row as f32 - from).abs())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use xdm100_core::study::Study;

    #[test]
    #[ignore = "measures the time of a picture"]
    fn cost_of_a_picture() {
        let rows = 260;
        let levels: Vec<u8> = (0..rows * SPECTRUM)
            .map(|i| (120.0 + 50.0 * ((i / SPECTRUM) as f32 * 0.21).sin() + 40.0 * ((i % SPECTRUM) as f32 * 0.33).cos()) as u8)
            .collect();
        let heights = [Heights::of(&levels), Heights::of(&levels)];
        let (second, pitch) = (vec![1.0; rows], vec![0.4; rows]);
        let scene = Scene { heights: &heights, second: &second, pitch: &pitch, head: Some(254.0), colours: COLOURS, ground: [0.07; 3], shift: 0.5, grown: 1.0 };
        for (w, h) in [(1240, 300), (1480, 480), (2960, 480)] {
            let mut each: Vec<_> = (0..40)
                .map(|_| {
                    let since = std::time::Instant::now();
                    std::hint::black_box(draw(w, h, Eye::STRIP, &scene));
                    since.elapsed()
                })
                .collect();
            each.sort();
            println!("{w}x{h}: middle {:?}, slowest {:?}", each[20], each[39]);
        }
    }

    #[test]
    #[ignore = "makes pictures from a study"]
    fn pictures() {
        let study: Study = serde_json::from_str(&std::fs::read_to_string(std::env::var("STUDY").unwrap()).unwrap()).unwrap();
        let heights = [Heights::of(&study.before), Heights::of(&study.after)];
        let rows = heights[0].rows();
        let [low, _, high] = study.portrait.pitch.unwrap_or([80.0, 110.0, 160.0]);
        let pitch = pitch_line(&study.pitch, low, high);
        let (w, h) = (1240, 470);
        for (name, eye, head, second) in [
            ("a", Eye::default(), None, vec![0.0; rows]),
            ("b", Eye { turn: 0.12, ..Eye::default() }, Some(rows as f32 * 0.4), vec![1.0; rows]),
            ("c", Eye { turn: -0.35, rise: 0.4, stretch: 1.0 }, Some(rows as f32 * 0.5), wave(rows, rows as f32 * 0.5, 0.35)),
        ] {
            let scene = Scene { heights: &heights, second: &second, pitch: &pitch, head, colours: COLOURS, ground: [0.070, 0.063, 0.058], shift: 0.0, grown: 1.0 };
            let since = std::time::Instant::now();
            let mut out = vec![];
            for _ in 0..20 {
                out = draw(w, h, eye, &scene);
            }
            println!("{name}: {:?} a picture", since.elapsed() / 20);
            out.as_chunks_mut::<4>().0.iter_mut().for_each(|p| p.swap(0, 2));
            let image = image::RgbaImage::from_raw(w as u32, h as u32, out).unwrap();
            image
                .save(format!("{}/land-{name}.png", std::env::var("OUT").unwrap()))
                .unwrap();
        }
    }
}
