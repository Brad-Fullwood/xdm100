//! ITU-R BS.1770-4 / EBU R128 integrated loudness normalization, true-peak limiting, and export.
use crate::{
    dsp::{Biquad, db_to_lin},
    wav::WavFrames,
};
use anyhow::{Context, Result, ensure};
use hound::{SampleFormat, WavSpec, WavWriter};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};
use xdm100_core::recording::{ExportFormat, ExportPreset};

/// ITU-R BS.1770-4 K-weighting stage 1 (pre-filter high-shelf) + stage 2 (RLB high-pass) at 48 kHz.
fn k_weight_filters() -> (Biquad, Biquad) {
    let stage1 = Biquad::from_coeffs(
        1.53512485958697,
        -2.69169618940638,
        1.19839281085285,
        1.0,
        -1.69065929318241,
        0.73248077421585,
    );
    let stage2 = Biquad::from_coeffs(
        1.0,
        -2.0,
        1.0,
        1.0,
        -1.99004745483398,
        0.99007225036621,
    );
    (stage1, stage2)
}

/// Integrated loudness in LUFS according to ITU-R BS.1770-4 (48 kHz), of sound that comes in
/// pieces of any length.
pub struct Loudness {
    filters: [(Biquad, Biquad); 2],
    /// A quarter of a gating block.
    hop: usize,
    /// Energy of every full hop so far, and of the one that is not full yet.
    hops: Vec<f64>,
    open: f64,
    in_open: usize,
}

impl Loudness {
    pub fn new(sample_rate: u32) -> Self {
        Self {
            filters: [k_weight_filters(), k_weight_filters()],
            hop: (sample_rate as usize / 10).max(1),
            hops: vec![],
            open: 0.0,
            in_open: 0,
        }
    }

    pub fn add(&mut self, frames: &[[f32; 2]]) {
        for frame in frames {
            for (s, (shelf, high_pass)) in frame.iter().zip(&mut self.filters) {
                self.open += (high_pass.process(shelf.process(*s)) as f64).powi(2);
            }
            self.in_open += 1;
            if self.in_open == self.hop {
                self.hops.push(std::mem::take(&mut self.open));
                self.in_open = 0;
            }
        }
    }

    pub fn lufs(&self) -> f64 {
        let level = |mean: f64| if mean > 0.0 { -0.691 + 10.0 * mean.log10() } else { -120.0 };
        // Shorter than one block: the level of all of it.
        if self.hops.len() < 4 {
            let frames = self.hops.len() * self.hop + self.in_open;
            let energy = self.hops.iter().sum::<f64>() + self.open;
            return level(energy / frames.max(1) as f64).max(-70.0);
        }
        // Gating blocks of 400 ms that overlap by three quarters.
        let blocks = self.hops.windows(4).map(|w| w.iter().sum::<f64>() / (4 * self.hop) as f64);
        gated(&blocks.map(|z| (z, level(z))).filter(|(_, l)| *l > -70.0).collect::<Vec<_>>())
    }
}

/// Loudness of the blocks above the relative gate. Each has its energy and level.
fn gated(blocks: &[(f64, f64)]) -> f64 {
    if blocks.is_empty() {
        return -70.0;
    }

    // Absolute-gated mean -> relative threshold (-10 LU)
    let mean_abs = blocks.iter().map(|(z, _)| *z).sum::<f64>() / blocks.len() as f64;
    let rel_thresh = -0.691 + 10.0 * mean_abs.log10() - 10.0;
    let mut sum_rel = 0.0;
    let mut count_rel = 0usize;
    for &(z, l) in blocks {
        if l > rel_thresh {
            sum_rel += z;
            count_rel += 1;
        }
    }
    if count_rel == 0 || sum_rel <= 0.0 {
        return -70.0;
    }
    -0.691 + 10.0 * (sum_rel / count_rel as f64).log10()
}

pub fn integrated_lufs(frames: &[[f32; 2]], sample_rate: u32) -> f64 {
    let mut loudness = Loudness::new(sample_rate);
    loudness.add(frames);
    loudness.lufs()
}

/// Gain in dB that moves a mix measured at `current` LUFS to `target`, clamped to `range`.
/// Mixes at or below -65 LUFS are near silence, so they get no gain.
pub fn gain_towards(current: f64, target: f64, range: (f64, f64)) -> f64 {
    if current <= -65.0 {
        0.0
    } else {
        (target - current).clamp(range.0, range.1)
    }
}

/// A gain, then a limiter that keeps peaks under a ceiling (instant attack, 60 ms release). The
/// sound comes in pieces of any length.
pub struct Limiter {
    gain: f32,
    ceiling: f32,
    release: f32,
    env: f32,
}

impl Limiter {
    pub fn new(sample_rate: u32, gain_db: f64, ceiling_db: f64) -> Self {
        Self {
            gain: db_to_lin(gain_db as f32),
            ceiling: db_to_lin(ceiling_db as f32),
            release: (-1.0 / (0.060 * sample_rate as f32)).exp(),
            env: 1.0,
        }
    }

    pub fn process(&mut self, frames: &mut [[f32; 2]]) {
        for frame in frames {
            let loud = frame.map(|s| s * self.gain);
            let peak = loud[0].abs().max(loud[1].abs());
            let needed = if peak > self.ceiling { self.ceiling / peak } else { 1.0 };
            self.env = needed.min(self.release * self.env + (1.0 - self.release) * needed);
            *frame = loud.map(|s| (s * self.env).clamp(-self.ceiling, self.ceiling));
        }
    }
}

/// Bring the loudness to the preset, with peaks under its ceiling.
fn normalize_for_preset(frames: &mut [[f32; 2]], sample_rate: u32, preset: ExportPreset) {
    let (target_lufs, true_peak_db) = preset.loudness();
    let gain_db = gain_towards(integrated_lufs(frames, sample_rate), target_lufs, (-24.0, 24.0));
    Limiter::new(sample_rate, gain_db, true_peak_db).process(frames);
}

pub fn read_wav_stereo(path: &Path) -> Result<(Vec<[f32; 2]>, u32)> {
    let mut wav = WavFrames::open(path)?;
    let mut frames = Vec::with_capacity(wav.len());
    loop {
        let piece = wav.read(1 << 16)?;
        if piece.is_empty() {
            return Ok((frames, wav.spec().sample_rate));
        }
        frames.extend(piece);
    }
}

pub fn write_wav_stereo(path: &Path, frames: &[[f32; 2]], sample_rate: u32, bits: u16) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let spec = WavSpec {
        channels: 2,
        sample_rate,
        bits_per_sample: bits,
        sample_format: SampleFormat::Int,
    };
    let mut writer = WavWriter::create(path, spec)?;
    match bits {
        16 => {
            for &[l, r] in frames {
                writer.write_sample((l.clamp(-1.0, 1.0) * 32767.0) as i16)?;
                writer.write_sample((r.clamp(-1.0, 1.0) * 32767.0) as i16)?;
            }
        }
        _ => {
            for &[l, r] in frames {
                writer.write_sample((l.clamp(-1.0, 1.0) * 8_388_607.0) as i32)?;
                writer.write_sample((r.clamp(-1.0, 1.0) * 8_388_607.0) as i32)?;
            }
        }
    }
    writer.finalize()?;
    Ok(())
}

/// Take parts out, given in seconds, in order and not touching. The sound on both sides of a cut
/// overlaps for a moment, so that it does not click.
pub fn cut(frames: &[[f32; 2]], sample_rate: u32, cuts: &[[f64; 2]]) -> Vec<[f32; 2]> {
    let fade = (sample_rate / 100) as usize;
    let at = |secs: f64| ((secs.max(0.0) * f64::from(sample_rate)) as usize).min(frames.len());
    let mut out: Vec<[f32; 2]> = Vec::with_capacity(frames.len());
    let mut from = 0;
    for part in cuts.iter().map(Some).chain([None]) {
        let to = part.map_or(frames.len(), |p| at(p[0])).max(from);
        let kept = &frames[from..to];
        let over = fade.min(out.len()).min(kept.len());
        let start = out.len() - over;
        for (i, (old, new)) in out[start..].iter_mut().zip(kept).enumerate() {
            let new_part = (i + 1) as f32 / (over + 1) as f32;
            *old = std::array::from_fn(|c| old[c] * (1.0 - new_part) + new[c] * new_part);
        }
        out.extend(&kept[over..]);
        from = part.map_or(frames.len(), |p| at(p[1])).max(to);
    }
    out
}

/// Export a recorded WAV file with UNIFY platform loudness normalization and target format.
pub fn export_recording(
    source: &Path,
    output: &Path,
    preset: ExportPreset,
    format: ExportFormat,
    cuts: &[[f64; 2]],
) -> Result<PathBuf> {
    let (mut frames, sample_rate) = read_wav_stereo(source)?;
    if !cuts.is_empty() {
        frames = cut(&frames, sample_rate, cuts);
    }
    normalize_for_preset(&mut frames, sample_rate, preset);

    if let Some(parent) = output.parent() {
        fs::create_dir_all(parent)?;
    }

    match format {
        ExportFormat::Wav24 => {
            write_wav_stereo(output, &frames, sample_rate, 24)?;
            Ok(output.to_path_buf())
        }
        ExportFormat::Wav16 => {
            write_wav_stereo(output, &frames, sample_rate, 16)?;
            Ok(output.to_path_buf())
        }
        ExportFormat::Flac => {
            let tmp = output.with_extension("export-tmp.wav");
            write_wav_stereo(&tmp, &frames, sample_rate, 24)?;
            let status = Command::new("ffmpeg")
                .args(["-y", "-loglevel", "error", "-i"])
                .arg(&tmp)
                .args(["-c:a", "flac"])
                .arg(output)
                .status()
                .context("run ffmpeg for FLAC export")?;
            let _ = fs::remove_file(&tmp);
            ensure!(status.success(), "ffmpeg FLAC export failed");
            Ok(output.to_path_buf())
        }
        ExportFormat::Mp3 { kbps } => {
            let tmp = output.with_extension("export-tmp.wav");
            write_wav_stereo(&tmp, &frames, sample_rate, 24)?;
            let bitrate = format!("{}k", kbps.clamp(128, 320));
            let status = Command::new("ffmpeg")
                .args(["-y", "-loglevel", "error", "-i"])
                .arg(&tmp)
                .args(["-c:a", "libmp3lame", "-b:a", &bitrate])
                .arg(output)
                .status()
                .context("run ffmpeg for MP3 export")?;
            let _ = fs::remove_file(&tmp);
            ensure!(status.success(), "ffmpeg MP3 export failed");
            Ok(output.to_path_buf())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::cut;

    #[test]
    fn cuts_leave_the_rest_without_a_jump() {
        let frames: Vec<[f32; 2]> = (0..48_000).map(|i| [(i as f32 * 0.02).sin(); 2]).collect();
        let out = cut(&frames, 48_000, &[[0.0, 0.1], [0.3, 0.5], [0.9, 2.0]]);
        // 0.2 s and 0.4 s are left, with one overlap of 10 ms.
        assert_eq!(out.len(), 48_000 * 6 / 10 - 480);
        let jump = out.windows(2).map(|w| (w[1][0] - w[0][0]).abs()).fold(0.0, f32::max);
        assert!(jump < 0.03, "{jump}");
        assert_eq!(cut(&frames, 48_000, &[]), frames);
        assert!(cut(&frames, 48_000, &[[0.0, 9.0]]).is_empty());
    }
}
