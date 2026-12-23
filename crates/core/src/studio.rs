//! Studio sound: what this computer adds to the mic after the modules inside it.
//!
//! While it is on, WirePlumber puts it between the XDM-100 and every program that uses it, so the
//! programs keep "RØDE XDM-100" as their microphone.
use crate::settings::Spec;
use serde::{Deserialize, Serialize};

/// A module with one dial.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Amount {
    pub on: bool,
    /// Percent.
    pub amount: f64,
}

impl Default for Amount {
    fn default() -> Self {
        Self { on: false, amount: AMOUNT.default }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Shape {
    LowShelf,
    Bell,
    HighShelf,
}

/// One point of the equaliser.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Band {
    pub shape: Shape,
    /// Hz
    pub freq: f64,
    /// dB
    pub gain: f64,
    pub q: f64,
    /// Off keeps the point where it is, without effect.
    #[serde(default = "yes")]
    pub on: bool,
}

fn yes() -> bool {
    true
}

impl Band {
    /// Filter coefficients `b0 b1 b2 a1 a2`, from Robert Bristow-Johnson's Audio EQ Cookbook.
    pub fn coefficients(&self, rate: f64) -> [f64; 5] {
        let a = 10f64.powf(self.gain / 40.0);
        let (sin, cos) = (std::f64::consts::TAU * self.freq / rate).sin_cos();
        let alpha = sin / (2.0 * self.q);
        // The high shelf is the low one with the spectrum turned around.
        let (cos, turn) = if self.shape == Shape::HighShelf { (-cos, -1.0) } else { (cos, 1.0) };
        let (b, a) = if self.shape == Shape::Bell {
            (
                [1.0 + alpha * a, -2.0 * cos, 1.0 - alpha * a],
                [1.0 + alpha / a, -2.0 * cos, 1.0 - alpha / a],
            )
        } else {
            let (up, down, root) = (a + 1.0, a - 1.0, 2.0 * a.sqrt() * alpha);
            (
                [
                    a * (up - down * cos + root),
                    turn * 2.0 * a * (down - up * cos),
                    a * (up - down * cos - root),
                ],
                [
                    up + down * cos + root,
                    turn * -2.0 * (down + up * cos),
                    up + down * cos - root,
                ],
            )
        };
        [b[0] / a[0], b[1] / a[0], b[2] / a[0], a[1] / a[0], a[2] / a[0]]
    }

    /// How much it changes this frequency, in dB.
    pub fn gain_at(&self, freq: f64, rate: f64) -> f64 {
        if !self.on {
            return 0.0;
        }
        let [b0, b1, b2, a1, a2] = self.coefficients(rate);
        let (sin, cos) = (std::f64::consts::TAU * freq / rate).sin_cos();
        let (sin2, cos2) = (2.0 * sin * cos, 2.0 * cos * cos - 1.0);
        let power = |c0: f64, c1: f64, c2: f64| {
            (c0 + c1 * cos + c2 * cos2).powi(2) + (c1 * sin + c2 * sin2).powi(2)
        };
        10.0 * (power(b0, b1, b2) / power(1.0, a1, a2)).log10()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Eq {
    pub on: bool,
    pub bands: [Band; 5],
}

/// What each point of the equaliser is for.
pub const BANDS: [(&str, &str); 5] = [
    ("Body", "Weight and warmth. Too much sounds boomy."),
    ("Mud", "Boxy, muffled tone. Most voices are clearer with a little less."),
    ("Nose", "Honky, nasal tone."),
    ("Clarity", "The edges of words. More makes you easier to follow."),
    ("Air", "Breath and sparkle. Too much hisses."),
];

impl Default for Eq {
    fn default() -> Self {
        let band = |shape, freq, q| Band { shape, freq, gain: 0.0, q, on: true };
        Self {
            on: false,
            bands: [
                band(Shape::LowShelf, 120.0, 0.7),
                band(Shape::Bell, 300.0, 1.0),
                band(Shape::Bell, 900.0, 1.2),
                band(Shape::Bell, 3500.0, 0.9),
                band(Shape::HighShelf, 9000.0, 0.7),
            ],
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Studio {
    /// Every program hears it. Off leaves the plain mic.
    pub on: bool,
    /// Removes noise with a small neural network, also while you talk.
    pub clean: Amount,
    /// Softens sharp S sounds.
    pub deess: Amount,
    pub eq: Eq,
    /// Slowly brings your voice to the same level when you move.
    pub steady: Amount,
}

pub const AMOUNT: Spec = Spec { label: "Amount", unit: "%", min: 0.0, max: 100.0, default: 70.0, log: false };
pub const EQ_FREQ: Spec = Spec { label: "Frequency", unit: "Hz", min: 40.0, max: 16_000.0, default: 1000.0, log: true };
pub const EQ_GAIN: Spec = Spec { label: "Gain", unit: "dB", min: -12.0, max: 12.0, default: 0.0, log: false };
pub const EQ_Q: Spec = Spec { label: "Width", unit: "", min: 0.3, max: 6.0, default: 1.0, log: true };

fn within(spec: &Spec, value: f64) -> f64 {
    if value.is_finite() { value.clamp(spec.min, spec.max) } else { spec.default }
}

impl Studio {
    /// Every value within its range.
    pub fn complete(mut self) -> Self {
        for module in [&mut self.clean, &mut self.deess, &mut self.steady] {
            module.amount = within(&AMOUNT, module.amount);
        }
        for band in &mut self.eq.bands {
            band.freq = within(&EQ_FREQ, band.freq);
            band.gain = within(&EQ_GAIN, band.gain);
            band.q = within(&EQ_Q, band.q);
        }
        self
    }

    /// It changes the sound.
    pub fn is_active(&self) -> bool {
        self.on && (self.clean.on || self.deess.on || self.eq.on || self.steady.on)
    }
}

/// Points of a spectrum, evenly spread by ratio from [`EQ_FREQ`]'s lowest to its highest.
pub const SPECTRUM: usize = 96;

/// The frequency of a point.
pub fn spectrum_freq(point: usize) -> f64 {
    EQ_FREQ.min * (EQ_FREQ.max / EQ_FREQ.min).powf(point as f64 / (SPECTRUM - 1) as f64)
}

/// Levels in dB below full scale, for drawing.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StudioMeters {
    /// As the mic delivers it.
    pub before: Vec<f32>,
    /// As programs hear it.
    pub after: Vec<f32>,
    /// The peak level now, falling quickly, before and after.
    pub peaks: [f32; 2],
    /// How sure the noise remover is that this is speech, from 0 to 1.
    pub voice: f32,
    /// dB taken off by each module now, and the dB steady level adds.
    pub clean: f32,
    pub deess: f32,
    pub steady: f32,
}

/// Where the mic set-up is.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tune {
    /// Listening to the empty room.
    Quiet { left: f32 },
    /// Listening to the voice. `heard` is how much speech there is so far, from 0 to 1.
    Speak { heard: f32 },
    /// The new settings are in use.
    Done(TuneReport),
    Failed(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Grade {
    Good,
    Fair,
    Poor,
}

/// One thing that was measured.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Finding {
    pub grade: Grade,
    /// Such as "Distance".
    pub what: String,
    /// What was heard, in words.
    pub heard: String,
    /// What was changed, or what to do about it.
    pub advice: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TuneReport {
    pub findings: Vec<Finding>,
    /// The settings from before are kept until this is false.
    pub can_undo: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TuneStep {
    Start,
    /// Stop, or close the report and keep the new settings.
    Close,
    /// Go back to the settings from before.
    Undo,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_install_leaves_the_mic_plain() {
        let studio: Studio = serde_json::from_str("{}").unwrap();
        assert_eq!(studio, Studio::default());
        assert!(!studio.is_active());
    }

    #[test]
    fn bands_change_the_sound_where_they_should() {
        let band = |shape, freq| Band { shape, freq, gain: 6.0, q: 0.9, on: true };
        for (band, at, far) in [
            (band(Shape::LowShelf, 200.0), 30.0, 5000.0),
            (band(Shape::Bell, 1000.0), 1000.0, 50.0),
            (band(Shape::HighShelf, 4000.0), 20_000.0, 200.0),
        ] {
            assert!((band.gain_at(at, 48_000.0) - 6.0).abs() < 0.3, "{band:?}");
            assert!(band.gain_at(far, 48_000.0).abs() < 0.3, "{band:?}");
        }
    }

    #[test]
    fn values_out_of_range_are_brought_back() {
        let mut studio = Studio::default();
        studio.eq.bands[1].gain = 99.0;
        studio.eq.bands[2].freq = f64::NAN;
        studio.clean.amount = -5.0;
        let studio = studio.complete();
        assert_eq!(studio.eq.bands[1].gain, 12.0);
        assert_eq!(studio.eq.bands[2].freq, 1000.0);
        assert_eq!(studio.clean.amount, 0.0);
    }
}
