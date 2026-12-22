//! Native Rust real-time audio DSP: biquad filters and UNIFY-compatible APHEX channel strip.
use std::f32::consts::PI;
use xdm100_core::{
    protocol::Effect,
    settings::{HighPass, Param, Sound},
};

pub const SAMPLE_RATE: f32 = 48_000.0;

#[derive(Clone, Copy, Debug)]
pub struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1: f32,
    z2: f32,
}

impl Default for Biquad {
    fn default() -> Self {
        Self::bypass()
    }
}

impl Biquad {
    pub fn bypass() -> Self {
        Self {
            b0: 1.0,
            b1: 0.0,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
            z1: 0.0,
            z2: 0.0,
        }
    }

    pub fn from_coeffs(b0: f64, b1: f64, b2: f64, a0: f64, a1: f64, a2: f64) -> Self {
        Self {
            b0: (b0 / a0) as f32,
            b1: (b1 / a0) as f32,
            b2: (b2 / a0) as f32,
            a1: (a1 / a0) as f32,
            a2: (a2 / a0) as f32,
            z1: 0.0,
            z2: 0.0,
        }
    }

    /// `b0 b1 b2 a1 a2`. What it has heard stays, so this can follow a dial.
    pub fn set_coefficients(&mut self, coefficients: [f64; 5]) {
        [self.b0, self.b1, self.b2, self.a1, self.a2] = coefficients.map(|c| c as f32);
    }

    pub fn set_highpass(&mut self, freq: f32, q: f32, sr: f32) {
        let freq = freq.clamp(10.0, sr * 0.45);
        let w0 = 2.0 * PI * freq / sr;
        let alpha = w0.sin() / (2.0 * q.max(0.1));
        let cos = w0.cos();
        let a0 = 1.0 + alpha;
        self.b0 = ((1.0 + cos) * 0.5) / a0;
        self.b1 = -(1.0 + cos) / a0;
        self.b2 = ((1.0 + cos) * 0.5) / a0;
        self.a1 = (-2.0 * cos) / a0;
        self.a2 = (1.0 - alpha) / a0;
    }

    pub fn set_lowpass(&mut self, freq: f32, q: f32, sr: f32) {
        let freq = freq.clamp(10.0, sr * 0.45);
        let w0 = 2.0 * PI * freq / sr;
        let alpha = w0.sin() / (2.0 * q.max(0.1));
        let cos = w0.cos();
        let a0 = 1.0 + alpha;
        self.b0 = ((1.0 - cos) * 0.5) / a0;
        self.b1 = (1.0 - cos) / a0;
        self.b2 = ((1.0 - cos) * 0.5) / a0;
        self.a1 = (-2.0 * cos) / a0;
        self.a2 = (1.0 - alpha) / a0;
    }

    pub fn set_bandpass(&mut self, freq: f32, q: f32, sr: f32) {
        let freq = freq.clamp(20.0, sr * 0.45);
        let w0 = 2.0 * PI * freq / sr;
        let alpha = w0.sin() / (2.0 * q.max(0.1));
        let cos = w0.cos();
        let a0 = 1.0 + alpha;
        self.b0 = alpha / a0;
        self.b1 = 0.0;
        self.b2 = -alpha / a0;
        self.a1 = (-2.0 * cos) / a0;
        self.a2 = (1.0 - alpha) / a0;
    }

    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        if self.z1.abs() < 1e-24 {
            self.z1 = 0.0;
        }
        if self.z2.abs() < 1e-24 {
            self.z2 = 0.0;
        }
        y
    }

    pub fn reset(&mut self) {
        self.z1 = 0.0;
        self.z2 = 0.0;
    }
}

#[inline]
pub fn db_to_lin(db: f32) -> f32 {
    10.0f32.powf(db / 20.0)
}

#[inline]
pub fn lin_to_db(lin: f32) -> f32 {
    20.0 * lin.max(1e-6).log10()
}

/// Software APHEX-style voice processor matching UNIFY's order:
/// High-pass -> Noise Gate -> Compressor -> Aural Exciter + Big Bottom.
pub struct ChannelDsp {
    sr: f32,
    hpf: [Biquad; 2],
    hpf_mode: HighPass,
    // Gate state
    gate_env: f32,
    gate_gain: f32,
    gate_open: bool,
    gate_hold_left: u32,
    // Compressor state
    comp_env_db: f32,
    // Exciter & Big Bottom filters
    exc_hp: [Biquad; 2],
    exc_tune: f32,
    bb_lp: [Biquad; 2],
    bb_tune: f32,
    bb_env: f32,
}

impl ChannelDsp {
    pub fn new(sr: f32) -> Self {
        let mut s = Self {
            sr,
            hpf: [Biquad::bypass(); 2],
            hpf_mode: HighPass::Off,
            gate_env: 0.0,
            gate_gain: 1.0,
            gate_open: false,
            gate_hold_left: 0,
            comp_env_db: -90.0,
            exc_hp: [Biquad::bypass(); 2],
            exc_tune: 0.0,
            bb_lp: [Biquad::bypass(); 2],
            bb_tune: 0.0,
            bb_env: 0.0,
        };
        s.update_filters(HighPass::Off, 3500.0, 90.0);
        s
    }

    fn update_filters(&mut self, hp: HighPass, exc_tune: f32, bb_tune: f32) {
        if hp != self.hpf_mode {
            self.hpf_mode = hp;
            let f = match hp {
                HighPass::Off => 0.0,
                HighPass::Low => 75.0,
                HighPass::High => 150.0,
            };
            for b in &mut self.hpf {
                if f > 0.0 {
                    b.set_highpass(f, std::f32::consts::FRAC_1_SQRT_2, self.sr);
                } else {
                    *b = Biquad::bypass();
                }
            }
        }
        if (exc_tune - self.exc_tune).abs() > 1.0 {
            self.exc_tune = exc_tune;
            for b in &mut self.exc_hp {
                b.set_highpass(exc_tune, std::f32::consts::FRAC_1_SQRT_2, self.sr);
            }
        }
        if (bb_tune - self.bb_tune).abs() > 0.5 {
            self.bb_tune = bb_tune;
            for b in &mut self.bb_lp {
                b.set_lowpass(bb_tune, std::f32::consts::FRAC_1_SQRT_2, self.sr);
            }
        }
    }

    /// Process stereo buffer in-place. When `gate_only` is true, only the noise gate runs
    /// (used as the optional software gate fallback on XDM-100 firmware 1.0.0).
    pub fn process(&mut self, frames: &mut [[f32; 2]], sound: &Sound, gate_only: bool) {
        if frames.is_empty() {
            return;
        }
        let exc_tune = sound.get(Param::ExciterTune) as f32;
        let bb_tune = sound.get(Param::BigBottomTune) as f32;
        self.update_filters(sound.high_pass, exc_tune, bb_tune);

        let do_hp = !gate_only && sound.high_pass != HighPass::Off;
        let do_gate = sound.enabled.contains(&Effect::Gate);
        let do_comp = !gate_only && sound.enabled.contains(&Effect::Compressor);
        let do_exc = !gate_only && sound.enabled.contains(&Effect::Exciter);
        let do_bb = !gate_only && sound.enabled.contains(&Effect::BigBottom);

        if !(do_hp || do_gate || do_comp || do_exc || do_bb) {
            return;
        }

        // Precompute gate parameters
        let gate_thresh_db = sound.get(Param::GateThreshold) as f32;
        let gate_hyst_db = 1.0 + 7.0 * (sound.get(Param::GateHysteresis) as f32 / 100.0);
        let gate_close_db = gate_thresh_db - gate_hyst_db;
        let gate_floor = db_to_lin(-(sound.get(Param::GateRange) as f32));
        let gate_att = (-1.0 / ((sound.get(Param::GateAttack) as f32 / 1000.0).max(0.0001) * self.sr)).exp();
        let gate_rel = (-1.0 / ((sound.get(Param::GateRelease) as f32 / 1000.0).max(0.005) * self.sr)).exp();
        let gate_hold_samples = ((sound.get(Param::GateHold) as f32 / 1000.0) * self.sr) as u32;

        // Precompute compressor parameters
        let comp_thresh = sound.get(Param::CompressorThreshold) as f32;
        let comp_ratio = sound.get(Param::CompressorRatio) as f32;
        let comp_att = (-1.0 / ((sound.get(Param::CompressorAttack) as f32 / 1000.0).max(0.0001) * self.sr)).exp();
        let comp_rel = (-1.0 / ((sound.get(Param::CompressorRelease) as f32 / 1000.0).max(0.005) * self.sr)).exp();
        let comp_makeup = db_to_lin(sound.get(Param::CompressorGain) as f32);

        // Exciter & Big Bottom mix/drive
        let exc_mix = (sound.get(Param::ExciterMix) as f32 / 100.0) * 0.45;
        let bb_drive = (sound.get(Param::BigBottomDrive) as f32 / 100.0) * 0.65;

        for frame in frames.iter_mut() {
            let mut l = frame[0];
            let mut r = frame[1];

            if do_hp {
                l = self.hpf[0].process(l);
                r = self.hpf[1].process(r);
            }

            if do_gate {
                let peak = l.abs().max(r.abs());
                self.gate_env = 0.995 * self.gate_env + 0.005 * peak;
                let level_db = lin_to_db(peak.max(self.gate_env));
                if level_db >= gate_thresh_db {
                    self.gate_open = true;
                    self.gate_hold_left = gate_hold_samples;
                } else if level_db < gate_close_db {
                    if self.gate_hold_left > 0 {
                        self.gate_hold_left -= 1;
                    } else {
                        self.gate_open = false;
                    }
                }
                let target = if self.gate_open { 1.0 } else { gate_floor };
                let coeff = if target > self.gate_gain { gate_att } else { gate_rel };
                self.gate_gain = coeff * self.gate_gain + (1.0 - coeff) * target;
                l *= self.gate_gain;
                r *= self.gate_gain;
            }

            if do_comp {
                let peak_db = lin_to_db(l.abs().max(r.abs()));
                let coeff = if peak_db > self.comp_env_db {
                    comp_att
                } else {
                    comp_rel
                };
                self.comp_env_db = coeff * self.comp_env_db + (1.0 - coeff) * peak_db;
                let over = (self.comp_env_db - comp_thresh).max(0.0);
                let gr_db = over * (1.0 / comp_ratio - 1.0);
                let g = db_to_lin(gr_db) * comp_makeup;
                l *= g;
                r *= g;
            }

            if do_exc || do_bb {
                let (mut add_l, mut add_r) = (0.0f32, 0.0f32);
                if do_exc {
                    let hl = self.exc_hp[0].process(l);
                    let hr = self.exc_hp[1].process(r);
                    // Asymmetric soft waveshaper generates even + odd bright presence harmonics.
                    let shape = |x: f32| (x * 2.5).tanh() + 0.25 * (x * x);
                    add_l += (shape(hl) - hl) * exc_mix;
                    add_r += (shape(hr) - hr) * exc_mix;
                }
                if do_bb {
                    let bl = self.bb_lp[0].process(l);
                    let br = self.bb_lp[1].process(r);
                    let low_mag = bl.abs().max(br.abs());
                    self.bb_env = 0.999 * self.bb_env + 0.001 * low_mag;
                    let boost = bb_drive / (1.0 + self.bb_env * 4.0);
                    add_l += (bl * 2.0).tanh() * boost;
                    add_r += (br * 2.0).tanh() * boost;
                }
                l += add_l;
                r += add_r;
            }

            frame[0] = l;
            frame[1] = r;
        }
    }
}
