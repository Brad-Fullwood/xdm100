//! Metal, paint and glass. Each surface is worked out once and kept.
use crate::light::{picture, smooth};
use gpui::{Bounds, Corners, Hsla, Pixels, RenderImage, Rgba, Window, point, px, size};
use std::{cell::RefCell, collections::HashMap, f32::consts::PI, sync::Arc};

/// Points for each pixel of the layout, so a scaled screen stays sharp.
const FINE: f32 = 2.0;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Surface {
    Knob,
    Grain,
    Gauge { lit: bool },
    Lamp { colour: u32 },
    Sheen,
}

thread_local! {
    static KEPT: RefCell<HashMap<(Surface, u32, u32), Arc<RenderImage>>> = RefCell::default();
}

/// `shade` gets a place from -1 to 1 and returns red, green, blue and cover.
fn made(kind: Surface, wide: f32, high: f32, shade: impl Fn(f32, f32) -> [f32; 4]) -> Arc<RenderImage> {
    let (w, h) = ((wide * FINE).round() as u32, (high * FINE).round() as u32);
    KEPT.with_borrow_mut(|kept| {
        kept.entry((kind, w, h))
            .or_insert_with(|| {
                let mut out = Vec::with_capacity((w * h * 4) as usize);
                for y in 0..h {
                    for x in 0..w {
                        let at = |i: u32, n: u32| (i as f32 + 0.5) / n as f32 * 2.0 - 1.0;
                        let [r, g, b, a] = shade(at(x, w), at(y, h));
                        out.extend([b, g, r, a].map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8));
                    }
                }
                picture(w, h, out)
            })
            .clone()
    })
}

fn put(area: Bounds<Pixels>, radius: Pixels, what: Arc<RenderImage>, window: &mut Window) {
    let _ = window.paint_image(area, area, Corners::all(radius), what, 0, false);
}

fn speck(x: f32, y: f32) -> f32 {
    let n = (x * 127.1 + y * 311.7).sin() * 43_758.547;
    n - n.floor()
}

/// A turned metal knob with a grip around it and its shadow, without the pointer. `area` is the
/// square its shadow needs, 1.5 times as wide as the knob.
pub fn knob(area: Bounds<Pixels>, window: &mut Window) {
    let side = f32::from(area.size.width);
    let knob = made(Surface::Knob, side, side, |x, y| {
        // In units of the knob's radius.
        let (x, y) = (x * 1.5, y * 1.5);
        let (r, turn) = ((x * x + y * y).sqrt(), y.atan2(x));
        let soft = 1.5 * 2.0 / (side * FINE);
        let under = ((x * x + (y - 0.17).powi(2)).sqrt() - 0.80) / 0.62;
        let shadow = 0.62 * (1.0 - smooth(0.0, 1.0, under));
        let solid = 1.0 - smooth(1.0 - soft, 1.0 + soft, r);
        // Light comes from above, a little from the left.
        let lamp = -PI / 2.0 - 0.45;
        let facing = (turn - lamp).cos();
        let metal = if r > 0.80 {
            // The grip.
            let ridge = (turn * (side * 0.62).round()).sin();
            let slope = smooth(1.0, 0.80, r);
            let base = 0.075 + 0.085 * facing.max(0.0) + 0.03 * slope;
            base * (1.0 + 0.55 * ridge) + 0.05 * smooth(0.90, 0.80, r) * facing.max(0.0)
        } else if r > 0.735 {
            // A polished edge.
            0.16 + 0.62 * facing.max(0.0).powi(2) + 0.16 * (-facing).max(0.0).powi(6)
        } else {
            // The turned face has two bright fans.
            let fan = (turn - lamp).cos().abs().powi(9) * 0.26 + (turn - lamp + 0.5).cos().abs().powi(30) * 0.12;
            let grooves = (speck((r * 74.0).floor(), 3.0) - 0.5) * 0.030;
            let bowl = 0.05 * (y * -0.6 + 0.4);
            0.105 + fan * smooth(0.0, 0.32, r) + grooves + bowl
        };
        let warm = [1.0, 0.975, 0.945];
        let cover = solid + shadow * (1.0 - solid);
        let [red, green, blue] = warm.map(|k| metal * k * solid / cover.max(1e-4));
        [red, green, blue, cover]
    });
    put(area, px(0.), knob, window);
}

/// Fine grain, as on powder-coated steel, over anything painted.
pub fn grain(area: Bounds<Pixels>, window: &mut Window) {
    const TILE: f32 = 512.0;
    let grain = made(Surface::Grain, TILE / FINE, TILE / FINE, |x, y| {
        let (x, y) = ((x + 1.0) * TILE / 2.0, (y + 1.0) * TILE / 2.0);
        let n = speck(x.floor(), y.floor()) * 0.6 + speck((x / 2.0).floor() + 91.0, (y / 2.0).floor()) * 0.4;
        let light = if n > 0.5 { 1.0 } else { 0.0 };
        [light, light, light, (n - 0.5).abs() * 0.15]
    });
    window.with_content_mask(Some(gpui::ContentMask { bounds: area }), |window| {
        let (mut y, side) = (area.top(), px(TILE / FINE));
        while y < area.bottom() {
            let mut x = area.left();
            while x < area.right() {
                put(Bounds::new(point(x, y), size(side, side)), px(0.), grain.clone(), window);
                x += side;
            }
            y += side;
        }
    });
}

/// Light falling on a plate from above.
pub fn sheen(area: Bounds<Pixels>, radius: Pixels, window: &mut Window) {
    let sheen = made(Surface::Sheen, 48.0, 48.0, |x, y| {
        let d = ((x + 0.25).powi(2) * 0.7 + (y + 1.15).powi(2) * 0.9).sqrt();
        let bright = 0.30 * (1.0 - smooth(0.0, 1.5, d));
        let dark = 0.16 * smooth(0.6, 2.4, d);
        if bright > dark { [1.0, 0.98, 0.93, bright - dark] } else { [0.0, 0.0, 0.0, dark - bright] }
    });
    put(area, radius, sheen, window);
}

/// The lit paper of a needle meter behind its glass.
pub fn gauge(area: Bounds<Pixels>, lit: bool, window: &mut Window) {
    let (w, h) = (f32::from(area.size.width), f32::from(area.size.height));
    let face = made(Surface::Gauge { lit }, w, h, |x, y| {
        let bulb = (x * x * 0.55 + (y - 1.25).powi(2) * 0.55).sqrt();
        let warm = 1.0 - smooth(0.1, 1.75, bulb);
        let paper = if lit { [1.0, 0.80 + 0.17 * warm, 0.42 + 0.42 * warm] } else { [0.50, 0.455, 0.38] };
        let power = if lit { 0.74 + 0.30 * warm } else { 0.84 };
        // The frame throws a shadow onto the paper.
        let inside = smooth(-1.0, -0.72, y) * 0.45 + 0.55;
        let edge = smooth(1.0, 0.90, x.abs()) * 0.25 + 0.75;
        let mut c = paper.map(|v| v * power * inside * edge);
        // A reflection in the glass.
        let glass = smooth(0.02, -0.02, y + 0.25 + x * 0.55) * 0.10;
        c = c.map(|v| v + glass);
        [c[0], c[1], c[2], 1.0]
    });
    put(area, px(5.), face, window);
}

/// A jewel lamp. `area` holds its glow, three times as wide as the lamp.
pub fn lamp(area: Bounds<Pixels>, on: bool, colour: Hsla, window: &mut Window) {
    let side = f32::from(area.size.width);
    let c = Rgba::from(colour);
    let key = u32::from_be_bytes([c.r, c.g, c.b, if on { 1.0 } else { 0.0 }].map(|v| (v * 255.0) as u8));
    let jewel = made(Surface::Lamp { colour: key }, side, side, |x, y| {
        let (x, y) = (x * 3.0, y * 3.0);
        let r = (x * x + y * y).sqrt();
        let soft = 6.0 / (side * FINE);
        let solid = 1.0 - smooth(0.80 - soft, 0.80 + soft, r);
        let bezel = 1.0 - smooth(1.0 - soft, 1.0 + soft, r);
        let halo = if on { 0.55 * (1.0 - smooth(0.7, 3.0, r)).powi(2) } else { 0.0 };
        let deep = if on { 0.72 + 0.45 * (1.0 - r) } else { 0.20 + 0.10 * (y * 0.8 + 0.2).max(0.0) };
        let hot = if on { 0.55 * (1.0 - smooth(0.0, 0.62, r)) } else { 0.0 };
        let shine = 0.75 * (1.0 - smooth(0.05, 0.30, ((x + 0.26).powi(2) + (y + 0.34).powi(2)).sqrt())) * if on { 1.0 } else { 0.45 };
        let ring = 0.10 + 0.30 * (-y).max(0.0);
        let cover = bezel + halo * (1.0 - bezel);
        let [red, green, blue] = [c.r, c.g, c.b].map(|k| {
            let jewel = k * deep + hot + shine;
            let body = jewel * solid + ring * (1.0 - solid);
            (body * bezel + k * halo * (1.0 - bezel)) / cover.max(1e-4)
        });
        [red, green, blue, cover]
    });
    put(area, px(0.), jewel, window);
}
