//! Real-time UNIFY Voice FX processor: Reverb, Echo, Robot, Megaphone, Pitch Shifter, Disguise.
use crate::dsp::{Biquad, SAMPLE_RATE};
use std::f32::consts::TAU;
use xdm100_core::mixer::{Room, Voice};

const COMB_TUNINGS: [usize; 8] = [1116, 1188, 1277, 1356, 1422, 1491, 1557, 1617];
const ALLPASS_TUNINGS: [usize; 4] = [556, 441, 341, 225];
const STEREO_SPREAD: usize = 23;
const MAX_ECHO_SAMPLES: usize = 48_000;
const PITCH_BUF_LEN: usize = 4096;
const PITCH_WINDOW: f32 = 1600.0;

struct Comb {
    buf: Vec<f32>,
    idx: usize,
    filter_store: f32,
}

impl Comb {
    fn new(len: usize) -> Self {
        Self {
            buf: vec![0.0; len],
            idx: 0,
            filter_store: 0.0,
        }
    }

    #[inline]
    fn process(&mut self, input: f32, feedback: f32, damp: f32) -> f32 {
        let out = self.buf[self.idx];
        self.filter_store = out * (1.0 - damp) + self.filter_store * damp;
        self.buf[self.idx] = input + self.filter_store * feedback;
        self.idx += 1;
        if self.idx >= self.buf.len() {
            self.idx = 0;
        }
        out
    }
}

struct Allpass {
    buf: Vec<f32>,
    idx: usize,
}

impl Allpass {
    fn new(len: usize) -> Self {
        Self {
            buf: vec![0.0; len],
            idx: 0,
        }
    }

    #[inline]
    fn process(&mut self, input: f32) -> f32 {
        let bufout = self.buf[self.idx];
        let out = -input + bufout;
        self.buf[self.idx] = input + bufout * 0.5;
        self.idx += 1;
        if self.idx >= self.buf.len() {
            self.idx = 0;
        }
        out
    }
}

/// Click-free dual-head crossfading delay-line pitch shifter.
struct PitchShifter {
    buf: [[f32; 2]; PITCH_BUF_LEN],
    write: usize,
    phase: f32,
}

impl PitchShifter {
    fn new() -> Self {
        Self {
            buf: [[0.0; 2]; PITCH_BUF_LEN],
            write: 0,
            phase: 0.0,
        }
    }

    #[inline]
    fn read_linear(&self, delay: f32) -> [f32; 2] {
        let pos = (self.write as f32 - delay).rem_euclid(PITCH_BUF_LEN as f32);
        let i0 = pos as usize % PITCH_BUF_LEN;
        let i1 = (i0 + 1) % PITCH_BUF_LEN;
        let frac = pos - pos.floor();
        [
            self.buf[i0][0] * (1.0 - frac) + self.buf[i1][0] * frac,
            self.buf[i0][1] * (1.0 - frac) + self.buf[i1][1] * frac,
        ]
    }

    #[inline]
    fn process(&mut self, input: [f32; 2], semitones: f32) -> [f32; 2] {
        self.buf[self.write] = input;
        let ratio = 2.0f32.powf(semitones.clamp(-12.0, 12.0) / 12.0);
        let rate = (1.0 - ratio) / PITCH_WINDOW;
        self.phase = (self.phase + rate).rem_euclid(1.0);
        let phase_b = (self.phase + 0.5).rem_euclid(1.0);

        let d_a = 16.0 + self.phase * PITCH_WINDOW;
        let d_b = 16.0 + phase_b * PITCH_WINDOW;
        let w_a = 0.5 - 0.5 * (TAU * self.phase).cos();
        let w_b = 0.5 - 0.5 * (TAU * phase_b).cos();

        let a = self.read_linear(d_a);
        let b = self.read_linear(d_b);
        self.write = (self.write + 1) % PITCH_BUF_LEN;
        [a[0] * w_a + b[0] * w_b, a[1] * w_a + b[1] * w_b]
    }
}

pub struct VoiceFxProcessor {
    sr: f32,
    // Reverb
    combs_l: Vec<Comb>,
    combs_r: Vec<Comb>,
    allpass_l: Vec<Allpass>,
    allpass_r: Vec<Allpass>,
    rev_hp: [Biquad; 2],
    rev_lp: [Biquad; 2],
    rev_cuts: (f32, f32),
    // Echo
    echo_buf: Vec<[f32; 2]>,
    echo_idx: usize,
    echo_hp: [Biquad; 2],
    echo_lp: [Biquad; 2],
    echo_cuts: (f32, f32),
    // Robot
    robot_phase1: f32,
    robot_phase2: f32,
    robot_comb: Vec<f32>,
    robot_comb_idx: usize,
    // Megaphone / Disguise
    mega_bp: [Biquad; 2],
    disguise_bp: [Biquad; 2],
    pitch: PitchShifter,
}

impl Default for VoiceFxProcessor {
    fn default() -> Self {
        Self::new(SAMPLE_RATE)
    }
}

impl VoiceFxProcessor {
    /// Forget every pedal's delayed sound, including pedals currently bypassed.
    /// Reconstructing the processor would allocate the delay lines on the audio thread.
    pub(crate) fn discard_audio(&mut self) {
        for comb in self.combs_l.iter_mut().chain(&mut self.combs_r) {
            comb.buf.fill(0.0);
            comb.filter_store = 0.0;
            comb.idx = 0;
        }
        for pass in self.allpass_l.iter_mut().chain(&mut self.allpass_r) {
            pass.buf.fill(0.0);
            pass.idx = 0;
        }
        for filters in [
            &mut self.rev_hp, &mut self.rev_lp, &mut self.echo_hp, &mut self.echo_lp,
            &mut self.mega_bp, &mut self.disguise_bp,
        ] {
            for filter in filters {
                filter.reset();
            }
        }
        self.echo_buf.fill([0.0; 2]);
        self.echo_idx = 0;
        self.robot_comb.fill(0.0);
        self.robot_comb_idx = 0;
        self.robot_phase1 = 0.0;
        self.robot_phase2 = 0.0;
        self.pitch.buf.fill([0.0; 2]);
        self.pitch.write = 0;
        self.pitch.phase = 0.0;
    }

    pub fn new(sr: f32) -> Self {
        let scale = sr / 44_100.0;
        let combs_l = COMB_TUNINGS
            .iter()
            .map(|&n| Comb::new((n as f32 * scale) as usize))
            .collect();
        let combs_r = COMB_TUNINGS
            .iter()
            .map(|&n| Comb::new(((n + STEREO_SPREAD) as f32 * scale) as usize))
            .collect();
        let allpass_l = ALLPASS_TUNINGS
            .iter()
            .map(|&n| Allpass::new((n as f32 * scale) as usize))
            .collect();
        let allpass_r = ALLPASS_TUNINGS
            .iter()
            .map(|&n| Allpass::new(((n + STEREO_SPREAD) as f32 * scale) as usize))
            .collect();

        let mut mega_bp = [Biquad::bypass(); 2];
        let mut disguise_bp = [Biquad::bypass(); 2];
        for b in &mut mega_bp {
            b.set_bandpass(1350.0, 1.1, sr);
        }
        for b in &mut disguise_bp {
            b.set_bandpass(780.0, 0.85, sr);
        }

        let mut proc = Self {
            sr,
            combs_l,
            combs_r,
            allpass_l,
            allpass_r,
            rev_hp: [Biquad::bypass(); 2],
            rev_lp: [Biquad::bypass(); 2],
            rev_cuts: (0.0, 0.0),
            echo_buf: vec![[0.0; 2]; MAX_ECHO_SAMPLES + 1],
            echo_idx: 0,
            echo_hp: [Biquad::bypass(); 2],
            echo_lp: [Biquad::bypass(); 2],
            echo_cuts: (0.0, 0.0),
            robot_phase1: 0.0,
            robot_phase2: 0.0,
            robot_comb: vec![0.0; (sr / 140.0) as usize],
            robot_comb_idx: 0,
            mega_bp,
            disguise_bp,
            pitch: PitchShifter::new(),
        };
        proc.update_rev_cuts(120.0, 8000.0);
        proc.update_echo_cuts(120.0, 8000.0);
        proc
    }

    fn update_rev_cuts(&mut self, lo: f32, hi: f32) {
        if (lo - self.rev_cuts.0).abs() > 1.0 {
            self.rev_cuts.0 = lo;
            for b in &mut self.rev_hp {
                b.set_highpass(lo, std::f32::consts::FRAC_1_SQRT_2, self.sr);
            }
        }
        if (hi - self.rev_cuts.1).abs() > 1.0 {
            self.rev_cuts.1 = hi;
            for b in &mut self.rev_lp {
                b.set_lowpass(hi, std::f32::consts::FRAC_1_SQRT_2, self.sr);
            }
        }
    }

    fn update_echo_cuts(&mut self, lo: f32, hi: f32) {
        if (lo - self.echo_cuts.0).abs() > 1.0 {
            self.echo_cuts.0 = lo;
            for b in &mut self.echo_hp {
                b.set_highpass(lo, std::f32::consts::FRAC_1_SQRT_2, self.sr);
            }
        }
        if (hi - self.echo_cuts.1).abs() > 1.0 {
            self.echo_cuts.1 = hi;
            for b in &mut self.echo_lp {
                b.set_lowpass(hi, std::f32::consts::FRAC_1_SQRT_2, self.sr);
            }
        }
    }

    pub fn process(&mut self, frames: &mut [[f32; 2]], voice: &Voice) {
        if frames.is_empty() || !voice.is_active() {
            return;
        }

        if let Some(rev) = &voice.reverb {
            self.update_rev_cuts(rev.low_cut as f32, rev.high_cut as f32);
        }
        if let Some(echo) = &voice.echo {
            self.update_echo_cuts(echo.low_cut as f32, echo.high_cut as f32);
        }

        let effective_pitch = if voice.disguise {
            Some(voice.pitch.unwrap_or(-5.0) as f32)
        } else {
            voice.pitch.filter(|p| p.abs() > 0.01).map(|p| p as f32)
        };

        for frame in frames.iter_mut() {
            let mut s = *frame;

            // 1. Pitch shift (and/or Disguise formant warp)
            if let Some(semi) = effective_pitch {
                s = self.pitch.process(s, semi);
            }
            if voice.disguise {
                let d0 = self.disguise_bp[0].process(s[0]);
                let d1 = self.disguise_bp[1].process(s[1]);
                s = [s[0] * 0.35 + d0 * 1.1, s[1] * 0.35 + d1 * 1.1];
            }

            // 2. Robot
            if let Some(robot) = &voice.robot {
                let mix = (robot.mix as f32).clamp(0.0, 1.0);
                let wet = match robot.kind {
                    1 => {
                        self.robot_phase1 = (self.robot_phase1 + 120.0 / self.sr) % 1.0;
                        let carrier = (self.robot_phase1 * TAU).sin();
                        [s[0] * carrier, s[1] * carrier]
                    }
                    2 => {
                        self.robot_phase1 = (self.robot_phase1 + 110.0 / self.sr) % 1.0;
                        self.robot_phase2 = (self.robot_phase2 + 165.0 / self.sr) % 1.0;
                        let c = 0.55 * (self.robot_phase1 * TAU).sin()
                            + 0.45 * (self.robot_phase2 * TAU).sin();
                        [s[0] * c, s[1] * c]
                    }
                    _ => {
                        let mono = 0.5 * (s[0] + s[1]);
                        let delayed = self.robot_comb[self.robot_comb_idx];
                        let y = mono + delayed * 0.78;
                        self.robot_comb[self.robot_comb_idx] = y.clamp(-1.5, 1.5);
                        self.robot_comb_idx = (self.robot_comb_idx + 1) % self.robot_comb.len();
                        [y * 0.55, y * 0.55]
                    }
                };
                s = [
                    s[0] * (1.0 - mix) + wet[0] * mix,
                    s[1] * (1.0 - mix) + wet[1] * mix,
                ];
            }

            // 3. Megaphone
            if let Some(mega) = &voice.megaphone {
                let mix = (mega.mix as f32).clamp(0.0, 1.0);
                let drive = 1.5 + (mega.drive as f32).clamp(0.0, 1.0) * 6.0;
                let bp0 = self.mega_bp[0].process(s[0]);
                let bp1 = self.mega_bp[1].process(s[1]);
                let w0 = (bp0 * drive).tanh() * 0.85;
                let w1 = (bp1 * drive).tanh() * 0.85;
                s = [
                    s[0] * (1.0 - mix) + w0 * mix,
                    s[1] * (1.0 - mix) + w1 * mix,
                ];
            }

            // 4. Echo
            if let Some(echo) = &voice.echo {
                let mix = (echo.mix as f32).clamp(0.0, 1.0);
                let delay_samples =
                    ((echo.delay as f32).clamp(0.02, 1.0) * self.sr) as usize;
                let decay = (echo.decay as f32).clamp(0.0, 0.92);
                let len = self.echo_buf.len();
                let read_idx = (self.echo_idx + len - delay_samples.min(len - 1)) % len;
                let tap = self.echo_buf[read_idx];
                let fb0 = self.echo_lp[0].process(self.echo_hp[0].process(tap[0]));
                let fb1 = self.echo_lp[1].process(self.echo_hp[1].process(tap[1]));
                self.echo_buf[self.echo_idx] = [
                    (s[0] + fb0 * decay).clamp(-2.0, 2.0),
                    (s[1] + fb1 * decay).clamp(-2.0, 2.0),
                ];
                self.echo_idx = (self.echo_idx + 1) % len;
                s = [
                    s[0] * (1.0 - mix * 0.5) + fb0 * mix,
                    s[1] * (1.0 - mix * 0.5) + fb1 * mix,
                ];
            }

            // 5. Reverb
            if let Some(rev) = &voice.reverb {
                let mix = (rev.mix as f32).clamp(0.0, 1.0);
                let (feedback, damp) = match rev.room {
                    Room::SmallRoom => (0.72, 0.45),
                    Room::MediumRoom => (0.78, 0.38),
                    Room::LargeRoom => (0.84, 0.32),
                    Room::SmallHall => (0.87, 0.25),
                    Room::LargeHall => (0.91, 0.20),
                };
                let mono_in = (s[0] + s[1]) * 0.015;
                let mut wl = 0.0f32;
                let mut wr = 0.0f32;
                for c in &mut self.combs_l {
                    wl += c.process(mono_in, feedback, damp);
                }
                for c in &mut self.combs_r {
                    wr += c.process(mono_in, feedback, damp);
                }
                for ap in &mut self.allpass_l {
                    wl = ap.process(wl);
                }
                for ap in &mut self.allpass_r {
                    wr = ap.process(wr);
                }
                wl = self.rev_lp[0].process(self.rev_hp[0].process(wl));
                wr = self.rev_lp[1].process(self.rev_hp[1].process(wr));
                s = [
                    s[0] * (1.0 - mix * 0.5) + wl * mix,
                    s[1] * (1.0 - mix * 0.5) + wr * mix,
                ];
            }

            *frame = s;
        }
    }
}
