//! Ranges and defaults of the effect parameters, and their encoding. See docs/protocol.md.
use crate::{
    protocol::Effect,
    settings::{Param, Spec},
};
use serde::Deserialize;
use std::sync::LazyLock;

/// The gate works on 48 kHz samples and stores fractions of 2^31.
const RATE: f64 = 48_000.0;
const FULL_SCALE: f64 = 2_147_483_648.0;

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Tables {
    comp_threshold: Vec<i32>,
    comp_attack: Vec<i32>,
    comp_release: Vec<i32>,
    comp_gain: Vec<i32>,
    mix: Vec<i32>,
    tune_a: Vec<i32>,
    tune_b: Vec<i32>,
}

static TABLES: LazyLock<Tables> =
    LazyLock::new(|| serde_json::from_str(include_str!("luts.json")).expect("luts.json is valid"));

impl Param {
    pub const ALL: [Param; 15] = [
        Self::GateThreshold,
        Self::GateRange,
        Self::GateAttack,
        Self::GateHold,
        Self::GateRelease,
        Self::GateHysteresis,
        Self::CompressorThreshold,
        Self::CompressorRatio,
        Self::CompressorAttack,
        Self::CompressorRelease,
        Self::CompressorGain,
        Self::ExciterMix,
        Self::ExciterTune,
        Self::BigBottomDrive,
        Self::BigBottomTune,
    ];

    pub fn effect(self) -> Effect {
        self.address().0
    }

    pub fn id(self) -> u8 {
        self.address().1
    }

    fn address(self) -> (Effect, u8) {
        match self {
            Self::CompressorThreshold => (Effect::Compressor, 1),
            Self::CompressorRatio => (Effect::Compressor, 2),
            Self::CompressorAttack => (Effect::Compressor, 3),
            Self::CompressorRelease => (Effect::Compressor, 4),
            Self::CompressorGain => (Effect::Compressor, 5),
            Self::GateThreshold => (Effect::Gate, 1),
            Self::GateAttack => (Effect::Gate, 2),
            Self::GateHold => (Effect::Gate, 3),
            Self::GateRelease => (Effect::Gate, 4),
            Self::GateRange => (Effect::Gate, 5),
            Self::GateHysteresis => (Effect::Gate, 6),
            Self::ExciterMix => (Effect::Exciter, 1),
            Self::ExciterTune => (Effect::Exciter, 2),
            Self::BigBottomDrive => (Effect::BigBottom, 1),
            Self::BigBottomTune => (Effect::BigBottom, 2),
        }
    }

    /// UNIFY's ranges and defaults for the XDM-100.
    pub fn spec(self) -> Spec {
        let linear = |label, unit, min, max, default| Spec {
            label,
            unit,
            min,
            max,
            default,
            log: false,
        };
        let log = |label, unit, min, max, default| Spec {
            label,
            unit,
            min,
            max,
            default,
            log: true,
        };
        match self {
            Self::GateThreshold => linear("Threshold", "dB", -60.0, 0.0, -40.0),
            Self::GateRange => linear("Reduction", "dB", 0.0, 100.0, 9.0),
            Self::GateAttack => log("Attack", "ms", 0.1, 1000.0, 30.0),
            Self::GateHold => log("Hold", "ms", 50.0, 2000.0, 50.0),
            Self::GateRelease => log("Release", "ms", 50.0, 2000.0, 200.0),
            Self::GateHysteresis => linear("Steadiness", "%", 0.0, 100.0, 20.0),
            Self::CompressorThreshold => linear("Threshold", "dB", -60.0, 0.0, -25.0),
            Self::CompressorRatio => linear("Ratio", ":1", 1.5, 4.5, 2.0),
            Self::CompressorAttack => log("Attack", "ms", 0.1, 10.0, 0.7),
            Self::CompressorRelease => log("Release", "ms", 5.0, 200.0, 21.0),
            Self::CompressorGain => linear("Make-up", "dB", 0.0, 9.0, 3.0),
            Self::ExciterMix => linear("Harmonics", "%", 0.0, 100.0, 85.0),
            Self::ExciterTune => linear("Tune", "Hz", 600.0, 5000.0, 3500.0),
            Self::BigBottomDrive => linear("Drive", "%", 0.0, 100.0, 80.0),
            Self::BigBottomTune => linear("Tune", "Hz", 60.0, 312.0, 90.0),
        }
    }
}

/// The bytes the mic stores for `value`. Gate values are for firmware 1.1.0 and later.
pub fn encode(param: Param, value: f64) -> Vec<u8> {
    let spec = param.spec();
    let value = value.clamp(spec.min, spec.max);
    // UNIFY truncates. The small addition keeps a value that sits on an index there.
    let index = |position: f64| (position * 255.0 + 1e-6) as usize;
    let at = index(spec.position(value));
    let word = |table: &[i32], at: usize| table[at].to_le_bytes().to_vec();
    let fraction = |x: f64| {
        ((x * FULL_SCALE).min(i32::MAX as f64) as i32)
            .to_le_bytes()
            .to_vec()
    };
    let t = &*TABLES;
    match param {
        Param::CompressorThreshold => word(&t.comp_threshold, index(-value / 60.0)),
        Param::CompressorAttack => word(&t.comp_attack, at),
        Param::CompressorRelease => word(&t.comp_release, at),
        Param::CompressorGain => word(&t.comp_gain, at),
        Param::CompressorRatio | Param::BigBottomTune => vec![at as u8],
        Param::ExciterMix | Param::BigBottomDrive => [word(&t.mix, at), vec![at as u8]].concat(),
        Param::ExciterTune => [word(&t.tune_a, at), word(&t.tune_b, at), vec![at as u8]].concat(),
        Param::GateThreshold => fraction(10f64.powf(value / 20.0)),
        Param::GateRange => fraction(10f64.powf(-value / 20.0)),
        Param::GateHold | Param::GateRelease => fraction(1.0 / (value / 1000.0 * RATE)),
        Param::GateHysteresis => fraction(10f64.powf((-1.0 - 7.0 * value / 100.0) / 20.0)),
        Param::GateAttack => {
            let c = (5000.0 / (value * RATE)).cos();
            fraction((c * c - 4.0 * c + 3.0).sqrt() + c - 1.0)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(param: Param, value: f64) -> String {
        encode(param, value)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Values read from the owner's mic before anything was written to it.
    #[test]
    fn matches_the_values_stored_on_a_real_mic() {
        assert_eq!(hex(Param::CompressorThreshold, -25.0), "00 00 97 0a");
        assert_eq!(hex(Param::CompressorRatio, 2.0), "2a");
        assert_eq!(hex(Param::CompressorGain, 3.0), "dd e6 8d 1b");
        assert_eq!(hex(Param::ExciterMix, 85.0), "00 ec e2 29 d8");
        assert_eq!(
            hex(Param::ExciterTune, 3500.0),
            "92 24 89 34 db b6 ad 34 a8"
        );
        assert_eq!(hex(Param::BigBottomDrive, 80.0), "00 f2 e5 23 cc");
        assert_eq!(hex(Param::BigBottomTune, 90.0), "1e");
    }

    /// Expected bytes from the analysis of UNIFY in docs/protocol.md.
    #[test]
    fn matches_unify_for_times_and_the_gate() {
        assert_eq!(hex(Param::CompressorAttack, 0.7), "a3 30 5c 00");
        assert_eq!(hex(Param::CompressorRelease, 21.0), "f0 93 04 00");
        assert_eq!(hex(Param::GateThreshold, -40.0), "14 ae 47 01");
        assert_eq!(hex(Param::GateAttack, 30.0), "92 94 71 00");
        assert_eq!(hex(Param::GateHold, 50.0), "40 a7 0d 00");
        assert_eq!(hex(Param::GateRelease, 200.0), "d0 69 03 00");
        assert_eq!(hex(Param::GateRange, 9.0), "6f 86 6a 2d");
        assert_eq!(hex(Param::GateHysteresis, 20.0), "ea 11 19 61");
    }

    #[test]
    fn every_parameter_encodes_across_and_beyond_its_range() {
        for param in Param::ALL {
            let spec = param.spec();
            let len = encode(param, spec.default).len();
            for value in [spec.min - 1.0, spec.min, spec.max, spec.max + 1.0] {
                assert_eq!(encode(param, value).len(), len, "{param:?} at {value}");
            }
            assert!((spec.value_at(spec.position(spec.default)) - spec.default).abs() < 1e-6);
        }
        assert_eq!(hex(Param::GateThreshold, 0.0), "ff ff ff 7f");
    }
}
