//! Normalisation needs the loudness of the edited recording first. Seek the same open
//! file for the second pass so memory use does not grow by a stereo buffer per hour.
use super::{Limiter, Loudness, gain_towards, overlap, stereo_spec, write_frames};
use crate::wav::WavFrames;
use anyhow::{Context, Result, ensure};
use hound::WavWriter;
use std::{
    io::{BufWriter, Write},
    ops::Range,
    path::Path,
    process::{Command, Stdio},
};
use tempfile::NamedTempFile;
use xdm100_core::{recording::{ExportFormat, ExportPreset}, transcript::leave_out};

const CHUNK: usize = 16_384;

fn pieces(len: usize, rate: u32, cuts: &[[f64; 2]]) -> impl Iterator<Item = Range<usize>> {
    let at = move |secs: f64| ((secs.max(0.0) * f64::from(rate)) as usize).min(len);
    let mut from = 0;
    cuts.iter().map(Some).chain([None]).filter_map(move |cut| {
        let end = cut.map_or(len, |c| at(c[0])).max(from);
        let range = from..end;
        from = cut.map_or(len, |c| at(c[1])).max(end);
        (!range.is_empty()).then_some(range)
    })
}

fn edited_len(len: usize, rate: u32, cuts: &[[f64; 2]]) -> usize {
    let fade = (rate / 100) as usize;
    pieces(len, rate, cuts).fold(0usize, |total, range| {
        total + (range.len() - fade.min(total).min(range.len()))
    })
}

fn check_wav_size(frames: usize, bits: u16) -> Result<()> {
    // RIFF has 32-bit lengths. A mono call that fits in its own file may not fit in stereo.
    let bytes = 2 * usize::from(bits / 8);
    ensure!(
        frames <= (u32::MAX as usize - 68) / bytes,
        "This copy is too long for a stereo WAV file. Choose FLAC or MP3."
    );
    Ok(())
}

fn edited(wav: &mut WavFrames, cuts: &[[f64; 2]], mut emit: impl FnMut(&mut [[f32; 2]]) -> Result<()>) -> Result<()> {
    let rate = wav.spec().sample_rate;
    let fade = (rate / 100) as usize;
    let mut tail = Vec::with_capacity(CHUNK + fade);
    for range in pieces(wav.len(), rate, cuts) {
        wav.seek(range.start)?;
        let mut left = range.len();
        while left > 0 {
            let piece = wav.read(left.min(CHUNK))?;
            ensure!(!piece.is_empty(), "The recording ended sooner than its WAV header says.");
            // Only the start of a retained section meets a cut. Keep its last 10 ms even when
            // the whole section is shorter than that and overlaps two consecutive edits.
            let skip = if left == range.len() { overlap(&mut tail, &piece, fade) } else { 0 };
            tail.extend_from_slice(&piece[skip..]);
            let ready = tail.len().saturating_sub(fade);
            if ready > 0 {
                emit(&mut tail[..ready])?;
                tail.copy_within(ready.., 0);
                tail.truncate(fade);
            }
            left -= piece.len();
        }
    }
    if !tail.is_empty() {
        emit(&mut tail)?;
    }
    Ok(())
}

pub(super) fn encode(
    wav: &mut WavFrames,
    output: &mut NamedTempFile,
    preset: ExportPreset,
    format: ExportFormat,
    cuts: &[[f64; 2]],
) -> Result<()> {
    let rate = wav.spec().sample_rate;
    ensure!((1..=768_000).contains(&rate), "Unsupported sample rate {rate} Hz");
    let cuts = leave_out(&[], cuts);
    let length = edited_len(wav.len(), rate, &cuts);
    ensure!(length > 0, "Nothing is left to copy. Keep some audio and try again.");
    let bits = if format == ExportFormat::Wav16 { 16 } else { 24 };
    if matches!(format, ExportFormat::Wav16 | ExportFormat::Wav24) {
        check_wav_size(length, bits)?;
    }
    let mut loudness = Loudness::new(rate);
    edited(wav, &cuts, |frames| {
        loudness.add(frames);
        Ok(())
    })?;
    let (target, ceiling) = preset.loudness();
    let gain = gain_towards(loudness.lufs(), target, (-24.0, 24.0));
    let mut limiter = Limiter::new(rate, gain, ceiling);
    match format {
        ExportFormat::Wav16 | ExportFormat::Wav24 => {
            let mut out = BufWriter::new(output.as_file_mut());
            let mut writer = WavWriter::new(&mut out, stereo_spec(rate, bits))?;
            edited(wav, &cuts, |frames| {
                limiter.process(frames);
                write_frames(&mut writer, frames, bits)
            })?;
            writer.finalize()?;
            out.flush()?;
        }
        ExportFormat::Mp3 { .. } | ExportFormat::Flac => {
            ffmpeg(output.path(), rate, format, |pipe| {
                let mut bytes = Vec::with_capacity(CHUNK * 6);
                edited(wav, &cuts, |frames| {
                    limiter.process(frames);
                    bytes.clear();
                    for sample in frames.iter().flatten() {
                        let sample = (sample.clamp(-1.0, 1.0) * 8_388_607.0) as i32;
                        bytes.extend_from_slice(&sample.to_le_bytes()[..3]);
                    }
                    pipe.write_all(&bytes)?;
                    Ok(())
                })
            })?;
        }
    }
    Ok(())
}

/// FFmpeg can read raw PCM directly. A second temporary WAV would both consume disk space
/// and reintroduce the 4 GiB limit for long FLAC and MP3 exports.
fn ffmpeg(path: &Path, rate: u32, format: ExportFormat, send: impl FnOnce(&mut std::process::ChildStdin) -> Result<()>) -> Result<()> {
    let mut command = Command::new("ffmpeg");
    command.args(["-nostdin", "-y", "-loglevel", "error", "-f", "s24le", "-ar", &rate.to_string(), "-ac", "2", "-i", "pipe:0"]);
    match format {
        ExportFormat::Flac => command.args(["-c:a", "flac", "-f", "flac"]),
        ExportFormat::Mp3 { kbps } => command.args(["-c:a", "libmp3lame", "-b:a", &format!("{}k", kbps.clamp(128, 320)), "-f", "mp3"]),
        _ => unreachable!("only compressed formats use ffmpeg"),
    };
    let mut child = command.arg(path).stdin(Stdio::piped()).spawn().context("start ffmpeg to save the copy")?;
    let sent = send(child.stdin.as_mut().expect("piped FFmpeg input"));
    // wait() closes stdin and reaps the encoder, including after a broken pipe.
    let status = child.wait().context("wait for ffmpeg")?;
    ensure!(status.success(), "ffmpeg could not save this copy ({status}).");
    sent.context("send the edited recording to ffmpeg")?;
    ensure!(path.metadata()?.len() > 0, "ffmpeg produced an empty file.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export::{cut, export_recording, normalize_for_preset, read_wav_stereo};

    #[test]
    fn streaming_matches_the_original_cut_normalisation_and_fades() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("input.wav");
        let output = dir.path().join("copy.wav");
        let rate = 48_000;
        let at = |i| i as f64 / f64::from(rate);
        // The middle piece is far shorter than the fade and the first cut crosses a read boundary.
        let edits = vec![
            [at(CHUNK - 20), at(CHUNK + 9)], [at(CHUNK + 31), at(CHUNK + 96)],
            [at(CHUNK * 3 + 147), at(CHUNK * 3 + 403)], [1.9, 4.0],
        ];
        for (channels, amplitude) in [(2, 0.25), (1, 0.1), (1, 0.)] {
            let mut spec = stereo_spec(rate, 24);
            spec.channels = channels;
            let mut writer = WavWriter::create(&input, spec).unwrap();
            for i in 0..rate * 2 {
                for c in 0..channels {
                    let wave = ((i as f32 * 0.041 + f32::from(c)).sin() * amplitude) * 8_388_607.;
                    writer.write_sample(wave as i32).unwrap();
                }
            }
            writer.finalize().unwrap();
            let (frames, _) = read_wav_stereo(&input).unwrap();
            for cuts in [vec![], edits.clone(), vec![[0., 0.123], [1., 3.]]] {
                let mut reference = cut(&frames, rate, &cuts);
                assert_eq!(edited_len(frames.len(), rate, &cuts), reference.len());
                let mut actual = vec![];
                edited(&mut WavFrames::open(&input).unwrap(), &cuts, |piece| {
                    assert!(piece.len() <= CHUNK);
                    actual.extend_from_slice(piece);
                    Ok(())
                }).unwrap();
                assert!(actual == reference, "crossfade or seek changed the samples");
                normalize_for_preset(&mut reference, rate, ExportPreset::Spotify);
                for (format, scale) in [(ExportFormat::Wav16, 32_768.), (ExportFormat::Wav24, 8_388_608.)] {
                    export_recording(&input, &output, ExportPreset::Spotify, format, &cuts).unwrap();
                    let (rendered, _) = read_wav_stereo(&output).unwrap();
                    assert_eq!(reference.len(), rendered.len());
                    let expected = reference.iter().flatten().map(|s| (s * (scale - 1.)) as i32 as f32 / scale);
                    assert!(expected.eq(rendered.iter().flatten().copied()), "normaliser changed at a block boundary");
                }
            }
        }
    }

    #[test]
    fn long_mono_calls_are_checked_against_the_stereo_wav_limit() {
        for bits in [16, 24] {
            let max = (u32::MAX as usize - 68) / (2 * usize::from(bits / 8));
            assert!(check_wav_size(max, bits).is_ok());
            assert!(check_wav_size(max + 1, bits).is_err());
            let hours = 6 * 3600 * 48_000;
            let kept = edited_len(hours, 48_000, &[[0.0, 3.0 * 3600.0]]);
            assert!(check_wav_size(kept, bits).is_ok());
        }
    }

    #[test]
    fn a_clip_copy_stays_inside_the_selection_and_keeps_the_original() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("input.wav");
        let output = dir.path().join("clip.wav");
        let mut frames = vec![[-0.25; 2]; 48_000];
        frames[12_000..18_000].fill([0.25; 2]);
        frames[24_000..36_000].fill([0.25; 2]);
        crate::export::write_wav_stereo(&input, &frames, 48_000, 24).unwrap();
        let original = std::fs::read(&input).unwrap();
        let cuts = leave_out(&[[0.375, 0.5]], &[[0., 0.25], [0.75, f64::from(u32::MAX)]]);
        export_recording(&input, &output, ExportPreset::Broadcast, ExportFormat::Wav24, &cuts).unwrap();
        let (copy, _) = read_wav_stereo(&output).unwrap();
        assert_eq!(copy.len(), 18_000 - 480, "one 10 ms join");
        assert!(copy.iter().all(|frame| frame[0] > 0.));
        assert_eq!(std::fs::read(&input).unwrap(), original);
    }

    #[test]
    fn removing_everything_keeps_an_existing_destination() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("source.wav");
        let output = dir.path().join("copy.wav");
        crate::export::write_wav_stereo(&input, &[[0.1; 2]; 16], 48_000, 24).unwrap();
        std::fs::write(&output, b"old").unwrap();
        assert!(export_recording(&input, &output, ExportPreset::YouTube, ExportFormat::Wav16, &[[0., 1.]]).is_err());
        assert_eq!(std::fs::read(&output).unwrap(), b"old");
    }
}
