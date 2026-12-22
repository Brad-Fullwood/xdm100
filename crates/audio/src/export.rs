//! ITU-R BS.1770-4 / EBU R128 integrated loudness normalization, true-peak limiting, and export.
use crate::dsp::{Biquad, db_to_lin};
use anyhow::{Context, Result, bail, ensure};
use hound::{SampleFormat, WavReader, WavSpec, WavWriter};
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

/// Measure integrated loudness in LUFS according to ITU-R BS.1770-4 (stereo 48 kHz).
pub fn integrated_lufs(frames: &[[f32; 2]], sample_rate: u32) -> f64 {
    if frames.is_empty() {
        return -70.0;
    }
    let (mut s1_l, mut s2_l) = k_weight_filters();
    let (mut s1_r, mut s2_r) = k_weight_filters();

    let mut energy = Vec::with_capacity(frames.len());
    for &[l, r] in frames {
        let wl = s2_l.process(s1_l.process(l)) as f64;
        let wr = s2_r.process(s1_r.process(r)) as f64;
        energy.push(wl * wl + wr * wr);
    }

    let block_len = ((sample_rate as usize) * 400) / 1000;
    let hop = (block_len / 4).max(1);
    if energy.len() < block_len {
        let mean: f64 = energy.iter().sum::<f64>() / energy.len().max(1) as f64;
        return if mean > 0.0 {
            -0.691 + 10.0 * mean.log10()
        } else {
            -70.0
        };
    }

    // Sliding 400 ms gating blocks with 75% overlap
    let mut blocks = Vec::new();
    let mut pos = 0;
    while pos + block_len <= energy.len() {
        let z: f64 = energy[pos..pos + block_len].iter().sum::<f64>() / block_len as f64;
        let l = if z > 0.0 {
            -0.691 + 10.0 * z.log10()
        } else {
            -120.0
        };
        if l > -70.0 {
            blocks.push((z, l));
        }
        pos += hop;
    }
    if blocks.is_empty() {
        return -70.0;
    }

    // Absolute-gated mean -> relative threshold (-10 LU)
    let mean_abs = blocks.iter().map(|(z, _)| *z).sum::<f64>() / blocks.len() as f64;
    let rel_thresh = -0.691 + 10.0 * mean_abs.log10() - 10.0;
    let mut sum_rel = 0.0;
    let mut count_rel = 0usize;
    for &(z, l) in &blocks {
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

/// Gain in dB that moves a mix measured at `current` LUFS to `target`, clamped to `range`.
/// Mixes at or below -65 LUFS are near silence, so they get no gain.
pub fn gain_towards(current: f64, target: f64, range: (f64, f64)) -> f64 {
    if current <= -65.0 {
        0.0
    } else {
        (target - current).clamp(range.0, range.1)
    }
}

/// Apply `gain_db` then a smooth lookahead true-peak limiter (fast attack, 60 ms release) that
/// keeps peaks under `ceiling_db`.
pub fn apply_gain_and_limit(frames: &mut [[f32; 2]], sample_rate: u32, gain_db: f64, ceiling_db: f64) {
    let gain = db_to_lin(gain_db as f32);
    let ceiling = db_to_lin(ceiling_db as f32);
    let release = (-1.0 / (0.060 * sample_rate as f32)).exp();
    let mut env = 1.0f32;
    for frame in frames.iter_mut() {
        let l = frame[0] * gain;
        let r = frame[1] * gain;
        let peak = l.abs().max(r.abs());
        let needed = if peak > ceiling { ceiling / peak } else { 1.0 };
        if needed < env {
            env = needed;
        } else {
            env = release * env + (1.0 - release) * needed;
        }
        frame[0] = (l * env).clamp(-ceiling, ceiling);
        frame[1] = (r * env).clamp(-ceiling, ceiling);
    }
}

/// Level frames measured at `current` LUFS towards `target_lufs` within `gain_range`, then limit
/// them under `ceiling_db`. Returns the gain applied in dB.
pub fn level_to_target(
    frames: &mut [[f32; 2]],
    sample_rate: u32,
    current: f64,
    target_lufs: f64,
    ceiling_db: f64,
    gain_range: (f64, f64),
) -> f64 {
    let gain_db = gain_towards(current, target_lufs, gain_range);
    apply_gain_and_limit(frames, sample_rate, gain_db, ceiling_db);
    gain_db
}

/// Apply loudness gain and smooth lookahead true-peak limiting to stay under `true_peak_db`.
pub fn normalize_for_preset(frames: &mut [[f32; 2]], sample_rate: u32, preset: ExportPreset) -> f64 {
    let (target_lufs, true_peak_db) = preset.loudness();
    let current = integrated_lufs(frames, sample_rate);
    level_to_target(frames, sample_rate, current, target_lufs, true_peak_db, (-24.0, 24.0))
}

pub fn read_wav_stereo(path: &Path) -> Result<(Vec<[f32; 2]>, u32)> {
    let mut reader = WavReader::open(path).with_context(|| format!("open {}", path.display()))?;
    let spec = reader.spec();
    let ch = spec.channels as usize;
    ensure!(ch == 1 || ch == 2, "unsupported channel count {ch}");
    let samples: Vec<f32> = match (spec.sample_format, spec.bits_per_sample) {
        (SampleFormat::Float, 32) => reader
            .samples::<f32>()
            .collect::<std::result::Result<Vec<_>, _>>()?,
        (SampleFormat::Int, 16) => reader
            .samples::<i16>()
            .map(|s| s.map(|v| v as f32 / 32768.0))
            .collect::<std::result::Result<Vec<_>, _>>()?,
        (SampleFormat::Int, 24) => reader
            .samples::<i32>()
            .map(|s| s.map(|v| v as f32 / 8_388_608.0))
            .collect::<std::result::Result<Vec<_>, _>>()?,
        (SampleFormat::Int, 32) => reader
            .samples::<i32>()
            .map(|s| s.map(|v| v as f32 / 2_147_483_648.0))
            .collect::<std::result::Result<Vec<_>, _>>()?,
        (fmt, bits) => bail!("unsupported WAV format {fmt:?} {bits}-bit"),
    };
    let frames = if ch == 1 {
        samples.into_iter().map(|s| [s, s]).collect()
    } else {
        samples
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&[l, r]| [l, r])
            .collect()
    };
    Ok((frames, spec.sample_rate))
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

/// Export a recorded WAV file with UNIFY platform loudness normalization and target format.
pub fn export_recording(
    source: &Path,
    output: &Path,
    preset: ExportPreset,
    format: ExportFormat,
) -> Result<PathBuf> {
    let (mut frames, sample_rate) = read_wav_stereo(source)?;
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
