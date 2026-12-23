//! Colours and type. The window is a dark rack that holds painted modules: controls on a painted
//! plate use `ink`, controls on the rack itself use `text`.
use gpui::{Hsla, Rgba, rgb};

pub const BODY: &str = "Barlow";
pub const LABEL: &str = "Barlow Condensed";

macro_rules! colours {
    ($($(#[$doc:meta])* $name:ident = $hex:literal),* $(,)?) => {
        $($(#[$doc])* pub fn $name() -> Hsla { rgb($hex).into() })*
    };
}

colours! {
    chassis = 0x1f1c1a,
    rail = 0x2a2623,
    /// A raised surface on the chassis.
    panel = 0x302b28,
    raised = 0x3d3733,
    /// A recess: meters, text fields, fader slots.
    well = 0x131110,
    line = 0x463f3a,
    text = 0xf3eadb,
    dim = 0xb9ad9d,
    ink = 0x16130f,
    knob = 0x1b1816,
    /// The lights around a dial on a painted plate.
    glow = 0xffd591,
    red = 0xef5543,
    amber = 0xf4b43c,
    live = 0x5fcf96,
    cream = 0xe9dfc9,
    gate = 0x45ad86,
    compressor = 0xe3a72f,
    exciter = 0xe8694a,
    big_bottom = 0x6b9bea,
    phones = 0xb493e6,
    steady = 0xd79b6c,
}

/// Paint for mixer channels and pads.
pub const PAINT: [u32; 10] = [
    0xe9dfc9, // cream
    0x6b9bea, // blue
    0xe8694a, // vermilion
    0x9aa7b0, // steel
    0x45ad86, // green
    0xef8fb4, // pink
    0xe3a72f, // mustard
    0x4fb9c9, // turquoise
    0xb493e6, // violet
    0xb9c65a, // lime
];

pub fn paint(index: u8) -> Hsla {
    rgb(PAINT[index as usize % PAINT.len()]).into()
}

/// The red foam behind the mesh of the mic, lit by the voice.
pub fn hot() -> Hsla {
    rgb(0xff5a3c).into()
}

/// `a` with `amount` of `b` mixed in.
pub fn mix(a: Hsla, b: Hsla, amount: f32) -> Hsla {
    let (a, b) = (Rgba::from(a), Rgba::from(b));
    let part = |a: f32, b: f32| a + (b - a) * amount;
    Rgba {
        r: part(a.r, b.r),
        g: part(a.g, b.g),
        b: part(a.b, b.b),
        a: part(a.a, b.a),
    }
    .into()
}

/// A plate whose module is switched off: the same paint, faded.
pub fn faded(plate: Hsla) -> Hsla {
    mix(plate, rgb(0x8f877c).into(), 0.42)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn luminance(colour: Hsla) -> f32 {
        let c = Rgba::from(colour);
        let part = |v: f32| {
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * part(c.r) + 0.7152 * part(c.g) + 0.0722 * part(c.b)
    }

    fn contrast(a: Hsla, b: Hsla) -> f32 {
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn text_is_readable_on_every_surface() {
        let plates = [cream(), gate(), compressor(), exciter(), big_bottom(), phones(), steady()]
            .into_iter()
            .chain((0..PAINT.len() as u8).map(paint));
        for plate in plates {
            assert!(contrast(ink(), plate) >= 4.5, "ink on {plate:?}");
            assert!(contrast(ink(), faded(plate)) >= 4.5, "ink on faded {plate:?}");
        }
        for surface in [chassis(), rail(), panel(), raised(), well()] {
            assert!(contrast(text(), surface) >= 7.0);
            assert!(contrast(dim(), surface) >= 4.5, "dim on {surface:?}");
        }
    }
}
