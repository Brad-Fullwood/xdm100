//! Renders the microphone of the Mic page by ray marching, as layers the window lights up live.
//!
//! `cargo run --release -p xdm100-gui --example bake_mic -- <folder> <width> <samples>`
//! writes `body.png` (studio light), `voice.png` (light from inside the grille), and `ring.png` (the
//! status ring). The last two are white, and the window tints them.
use std::{f32::consts::PI, ops, thread};

#[derive(Clone, Copy, Debug, PartialEq)]
struct V(f32, f32, f32);

impl ops::Add for V {
    type Output = V;
    fn add(self, o: V) -> V {
        V(self.0 + o.0, self.1 + o.1, self.2 + o.2)
    }
}
impl ops::Sub for V {
    type Output = V;
    fn sub(self, o: V) -> V {
        V(self.0 - o.0, self.1 - o.1, self.2 - o.2)
    }
}
impl ops::Mul<f32> for V {
    type Output = V;
    fn mul(self, k: f32) -> V {
        V(self.0 * k, self.1 * k, self.2 * k)
    }
}
impl V {
    fn dot(self, o: V) -> f32 {
        self.0 * o.0 + self.1 * o.1 + self.2 * o.2
    }
    fn cross(self, o: V) -> V {
        V(
            self.1 * o.2 - self.2 * o.1,
            self.2 * o.0 - self.0 * o.2,
            self.0 * o.1 - self.1 * o.0,
        )
    }
    fn len(self) -> f32 {
        self.dot(self).sqrt()
    }
    fn unit(self) -> V {
        self * (1.0 / self.len().max(1e-9))
    }
    fn times(self, o: V) -> V {
        V(self.0 * o.0, self.1 * o.1, self.2 * o.2)
    }
}

fn smooth(low: f32, high: f32, x: f32) -> f32 {
    let t = ((x - low) / (high - low)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Stuff {
    Body,
    Grille,
    Face,
    Trim,
    Red,
    Light,
    Knob,
    Mount,
    Cord,
}

/// A cylinder along x from `a` to `b` with rounded edges.
fn drum(p: V, a: f32, b: f32, radius: f32, round: f32) -> f32 {
    let across = (p.1 * p.1 + p.2 * p.2).sqrt() - radius + round;
    let along = (p.0 - (a + b) / 2.0).abs() - (b - a) / 2.0 + round;
    let out = (across.max(0.0).powi(2) + along.max(0.0).powi(2)).sqrt();
    out + across.max(along).min(0.0) - round
}

fn segment(p: V, a: V, b: V, radius: f32) -> f32 {
    let (pa, ba) = (p - a, b - a);
    let h = (pa.dot(ba) / ba.dot(ba)).clamp(0.0, 1.0);
    (pa - ba * h).len() - radius
}

const MOUNT_X: f32 = 0.55;

fn scene(p: V) -> (f32, Stuff) {
    let mut near = (1e9, Stuff::Body);
    let mut add = |d: f32, stuff: Stuff| {
        if d < near.0 {
            near = (d, stuff);
        }
    };
    let turn = p.2.atan2(p.1);
    let r = (p.1 * p.1 + p.2 * p.2).sqrt();
    // The body, with two thin grooves.
    let mut body = drum(p, -0.22, 1.42, 0.5, 0.05);
    for groove in [0.02, 1.2] {
        let ring = ((p.0 - groove).powi(2) + (r - 0.5).powi(2)).sqrt() - 0.012;
        body = body.max(-ring);
    }
    add(body, Stuff::Body);
    add(drum(p, -0.30, -0.20, 0.535, 0.02), Stuff::Red);
    add(drum(p, -1.12, -0.29, 0.555, 0.03), Stuff::Grille);
    add(drum(p, -1.19, -1.09, 0.575, 0.035), Stuff::Trim);
    // The front is a shallow dome.
    let dome = (V(p.0 + 0.02, p.1, p.2).len() - 1.30).max(p.0 + 1.10).max(r - 0.55);
    add(dome, Stuff::Face);
    add(drum(p, 1.40, 1.475, 0.47, 0.012), Stuff::Light);
    let knurl = 0.012 * (turn * 40.0).cos().abs();
    add(drum(p, 1.47, 1.80, 0.41 + knurl * smooth(0.30, 0.38, r), 0.045) * 0.8, Stuff::Knob);
    // The shock mount: an outer ring, a collar, and cords between them.
    let q = p - V(MOUNT_X, 0.0, 0.0);
    let ring = {
        let (x, y) = ((q.0).abs() - 0.09, (r - 0.98).abs() - 0.035);
        (x.max(0.0).powi(2) + y.max(0.0).powi(2)).sqrt() + x.max(y).min(0.0) - 0.025
    };
    add(ring, Stuff::Mount);
    let collar = {
        let (x, y) = ((q.0).abs() - 0.13, (r - 0.53).abs() - 0.02);
        (x.max(0.0).powi(2) + y.max(0.0).powi(2)).sqrt() + x.max(y).min(0.0) - 0.015
    };
    add(collar, Stuff::Mount);
    let eighth = PI / 4.0;
    let at = ((turn / eighth).round()) * eighth;
    let (cos, sin) = (at.cos(), at.sin());
    let local = V(q.0, p.1 * cos + p.2 * sin, -p.1 * sin + p.2 * cos);
    for (from, to) in [(-0.085, 0.085), (0.085, -0.085)] {
        add(segment(local, V(from, 0.55, -0.12), V(to, 0.95, 0.12), 0.02), Stuff::Cord);
    }
    // The stand under it.
    add(segment(p, V(MOUNT_X, -1.03, 0.0), V(MOUNT_X, -1.22, 0.0), 0.13) - 0.01, Stuff::Mount);
    add(segment(p, V(MOUNT_X, -1.2, 0.0), V(MOUNT_X, -3.2, 0.0), 0.085), Stuff::Trim);
    near
}

fn normal(p: V) -> V {
    let e = 0.0008;
    let d = |v: V| scene(v).0;
    V(
        d(p + V(e, 0., 0.)) - d(p - V(e, 0., 0.)),
        d(p + V(0., e, 0.)) - d(p - V(0., e, 0.)),
        d(p + V(0., 0., e)) - d(p - V(0., 0., e)),
    )
    .unit()
}

fn march(from: V, dir: V, far: f32) -> Option<(f32, Stuff)> {
    let mut t = 0.0;
    for _ in 0..220 {
        let (d, stuff) = scene(from + dir * t);
        if d < 0.0006 {
            return Some((t, stuff));
        }
        t += d * 0.85;
        if t > far {
            return None;
        }
    }
    None
}

fn shadow(from: V, dir: V, far: f32) -> f32 {
    let (mut t, mut open) = (0.02, 1.0f32);
    for _ in 0..70 {
        let d = scene(from + dir * t).0;
        open = open.min(14.0 * d / t);
        t += d.clamp(0.01, 0.25);
        if open < 0.005 {
            return 0.0;
        }
        if t > far {
            break;
        }
    }
    open.clamp(0.0, 1.0)
}

fn occlusion(p: V, n: V) -> f32 {
    let mut shut = 0.0;
    for (i, weight) in [0.5, 0.28, 0.16, 0.09, 0.05].into_iter().enumerate() {
        let h = 0.02 + 0.07 * i as f32;
        shut += (h - scene(p + n * h).0) * weight * 6.0;
    }
    (1.0 - shut).clamp(0.0, 1.0)
}

/// The studio around the mic: two long soft boxes and a dim room.
fn studio(d: V) -> V {
    let mut light = V(0.028, 0.030, 0.036) * (1.0 + d.1 * 0.8);
    let top = smooth(0.52, 0.70, d.1) * smooth(0.98, 0.86, d.1) * smooth(-0.95, -0.55, d.0) * smooth(0.95, 0.5, d.0);
    light = light + V(1.0, 0.95, 0.88) * (3.0 * top);
    let side = smooth(0.25, 0.42, d.2) * smooth(0.72, 0.55, d.2) * smooth(-0.55, -0.70, d.0) * smooth(-0.6, 0.0, d.1);
    light = light + V(0.75, 0.88, 1.0) * (1.7 * side);
    let low = smooth(-0.30, -0.42, d.1) * smooth(-0.62, -0.50, d.1) * smooth(-0.2, 0.3, d.2);
    light + V(0.55, 0.62, 0.8) * (0.30 * low)
}

/// Distance from the edge of the nearest hole in a hexagonal grid, negative inside, and the way to
/// its middle.
fn holes(u: f32, v: f32, pitch: f32, radius: f32) -> (f32, f32, f32) {
    let row = pitch * 0.866;
    let mut best = (1e9, 0.0, 0.0);
    let j0 = (v / row).round();
    for dj in -1..=1 {
        let j = j0 + dj as f32;
        let shift = if (j as i32).rem_euclid(2) == 1 { 0.5 } else { 0.0 };
        let i = (u / pitch - shift).round();
        let (du, dv) = ((i + shift) * pitch - u, j * row - v);
        let d = (du * du + dv * dv).sqrt();
        if d < best.0 {
            best = (d, du, dv);
        }
    }
    (best.0 - radius, best.1, best.2)
}

#[derive(Clone, Copy)]
struct Shade {
    body: V,
    voice: V,
    ring: f32,
}

const NONE: Shade = Shade { body: V(0., 0., 0.), voice: V(0., 0., 0.), ring: 0.0 };

fn shade(p: V, dir: V, stuff: Stuff) -> Shade {
    let mut n = normal(p);
    let turn = p.2.atan2(p.1);
    let (mut paint, mut metal, mut rough) = match stuff {
        Stuff::Body => (V(0.030, 0.031, 0.034), 0.55, 0.36),
        Stuff::Grille | Stuff::Face => (V(0.20, 0.20, 0.215), 0.95, 0.30),
        Stuff::Trim => (V(0.32, 0.32, 0.34), 1.0, 0.20),
        Stuff::Red => (V(0.62, 0.035, 0.02), 0.45, 0.28),
        Stuff::Light => (V(0.10, 0.10, 0.10), 0.0, 0.3),
        Stuff::Knob => (V(0.055, 0.055, 0.06), 0.85, 0.30),
        Stuff::Mount => (V(0.026, 0.027, 0.030), 0.35, 0.42),
        Stuff::Cord => (V(0.20, 0.012, 0.010), 0.0, 0.8),
    };
    // Light from inside the grille.
    let mut inner = 0.0f32;
    let mesh = match stuff {
        Stuff::Grille => Some(holes(p.0, turn * 0.555, 0.0581, 0.0215)),
        Stuff::Face => Some(holes(p.1, p.2, 0.0581, 0.0215)),
        _ => None,
    };
    let mut open = 0.0;
    if let Some((edge, du, dv)) = mesh {
        open = smooth(0.003, -0.003, edge);
        // The rim of each hole is pressed in, which catches the light.
        let bend = smooth(0.014, 0.0, edge) * (1.0 - open) * 0.75;
        let (du, dv) = {
            let l = (du * du + dv * dv).sqrt().max(1e-5);
            (du / l, dv / l)
        };
        let (along, around) = if stuff == Stuff::Grille {
            (V(1., 0., 0.), V(0., -turn.sin(), turn.cos()))
        } else {
            (V(0., 1., 0.), V(0., 0., 1.))
        };
        n = (n + along * (du * bend) + around * (dv * bend)).unit();
        // Seen through the holes, the light is a bright core with a haze around it.
        let core = {
            let to = V(-0.72, 0.0, 0.0) - p;
            let along = to.dot(dir).max(0.0);
            (to - dir * along).len()
        };
        inner = open * (0.16 + 1.25 * (-core * core * 7.5).exp());
        // Behind the holes is dark foam.
        paint = paint * (1.0 - open) + V(0.010, 0.010, 0.012) * open;
        metal *= 1.0 - open;
        rough = rough * (1.0 - open) + open;
    }
    let eye = dir * -1.0;
    let ao = occlusion(p, normal(p));
    let mut light = V(0., 0., 0.);
    let specular = |l: V, wide: f32| -> f32 {
        let h = (l + eye).unit();
        let a = (rough + wide).powi(2);
        let nh = n.dot(h).max(0.0);
        let d = a * a / (PI * (nh * nh * (a * a - 1.0) + 1.0).powi(2));
        d * 0.25
    };
    let f0 = V(0.04, 0.04, 0.04) * (1.0 - metal) + paint * metal;
    for (at, colour, wide) in [
        (V(-2.6, 4.2, 3.4), V(1.0, 0.95, 0.88) * 3.1, 0.12),
        (V(-5.0, 0.6, 1.6), V(0.62, 0.78, 1.0) * 1.4, 0.1),
        (V(4.5, 1.6, -3.0), V(1.0, 0.72, 0.48) * 2.6, 0.08),
    ] {
        let l = (at - p).unit();
        let facing = n.dot(l).max(0.0);
        if facing > 0.0 {
            let lit = shadow(p + normal(p) * 0.004, l, 6.0) * facing;
            light = light + colour.times(paint * ((1.0 - metal) / PI * 2.2) + f0 * specular(l, wide)) * lit;
        }
    }
    // Reflections of the studio. A rough surface sees a blurred one.
    let bounce = dir - n * (2.0 * dir.dot(n));
    let fresnel = (1.0 - n.dot(eye).max(0.0)).powi(5);
    let mirror = f0 + (V(1., 1., 1.) - f0) * (fresnel * (1.0 - rough) * 0.8);
    let mut seen = V(0., 0., 0.);
    let side = bounce.cross(V(0.31, 0.92, 0.22)).unit();
    let up = side.cross(bounce);
    for i in 0..16 {
        let (a, r) = (i as f32 * 2.4, (i as f32 / 16.0).sqrt() * rough * 0.75);
        seen = seen + studio((bounce + side * (a.cos() * r) + up * (a.sin() * r)).unit());
    }
    let hidden = if march(p + n * 0.01, bounce, 3.0).is_some() { 0.25 } else { 1.0 };
    light = light + mirror.times(seen * (1.0 / 16.0)) * (ao * hidden * 1.5 * (1.0 - open));
    light = light + paint * (0.10 * ao);

    // The glow of the voice on everything near the grille.
    let mut voice = V(1., 1., 1.) * inner;
    if open < 0.5 {
        let from = V(-0.75, 0.0, 0.0);
        let (l, far) = ((from - p).unit(), (from - p).len());
        if !matches!(stuff, Stuff::Grille | Stuff::Face) {
            let facing = (n.dot(l) * 0.6 + 0.4).max(0.0);
            let strength = facing * 0.55 / (1.0 + far * far * 2.0) * ao;
            voice = voice + V(1., 1., 1.) * strength * (0.25 + metal * 0.4);
        } else {
            voice = voice + V(1., 1., 1.) * (0.07 * (1.0 - open));
        }
    }
    let mut ring = if stuff == Stuff::Light { 0.55 + 0.45 * n.dot(eye).max(0.0) } else { 0.0 };
    if matches!(stuff, Stuff::Body | Stuff::Knob) {
        let gap = if stuff == Stuff::Body { (1.42 - p.0).max(0.0) } else { (p.0 - 1.46).max(0.0) };
        ring = 0.42 * (-gap * 9.0).exp();
    }
    Shade { body: light, voice, ring }
}

fn film(c: V) -> V {
    let f = |x: f32| {
        let x = x * 1.15;
        ((x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14)).clamp(0.0, 1.0).powf(1.0 / 2.2)
    };
    V(f(c.0), f(c.1), f(c.2))
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let folder = args.first().map_or(".", |s| s.as_str()).to_owned();
    let number = |i: usize, or: usize| args.get(i).and_then(|s| s.parse().ok()).unwrap_or(or);
    let (w, samples) = (number(1, 480), number(2, 2));
    let h = w * 5 / 6;
    // Seen from the front left, a little from above.
    let eye = V(-3.35, 1.35, 5.6);
    let look = V(0.16, -0.10, 0.0);
    let ahead = (look - eye).unit();
    let right = ahead.cross(V(0., 1., 0.)).unit();
    let up = right.cross(ahead);
    let zoom = 1.92;
    let threads = thread::available_parallelism().map_or(4, |n| n.get());
    let mut pixels = vec![(NONE, 0.0f32); w * h];
    thread::scope(|scope| {
        for (t, rows) in pixels.chunks_mut(w * h.div_ceil(threads)).enumerate() {
            let first = t * h.div_ceil(threads);
            scope.spawn(move || {
                for (i, out) in rows.iter_mut().enumerate() {
                    let (x, y) = (i % w, first + i / w);
                    let mut sum = (NONE, 0.0);
                    for s in 0..samples * samples {
                        let sub = |k: usize| (k as f32 + 0.5) / samples as f32;
                        let u = (x as f32 + sub(s % samples)) / w as f32 - 0.5;
                        let v = 0.5 - (y as f32 + sub(s / samples)) / h as f32;
                        let dir = (ahead * zoom + right * u + up * (v * h as f32 / w as f32)).unit();
                        if let Some((t, stuff)) = march(eye, dir, 14.0) {
                            let got = shade(eye + dir * t, dir, stuff);
                            sum.0.body = sum.0.body + film(got.body);
                            sum.0.voice = sum.0.voice + got.voice;
                            sum.0.ring += got.ring;
                            sum.1 += 1.0;
                        }
                    }
                    let n = (samples * samples) as f32;
                    *out = (
                        Shade {
                            body: sum.0.body * (1.0 / f32::max(sum.1, 1.0)),
                            voice: sum.0.voice * (1.0 / n),
                            ring: sum.0.ring / n,
                        },
                        sum.1 / n,
                    );
                }
            });
        }
    });
    let save = |name: &str, of: &dyn Fn(&(Shade, f32)) -> [f32; 4]| {
        let bytes: Vec<u8> = pixels
            .iter()
            .flat_map(|p| of(p).map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8))
            .collect();
        let path = format!("{folder}/{name}.png");
        image::save_buffer(&path, &bytes, w as u32, h as u32, image::ColorType::Rgba8).expect(&path);
    };
    save("body", &|(s, a)| [s.body.0, s.body.1, s.body.2, *a]);
    save("voice", &|(s, _)| [1.0, 1.0, 1.0, s.voice.0.powf(0.8)]);
    save("ring", &|(s, _)| [1.0, 1.0, 1.0, s.ring.powf(0.8)]);
}
