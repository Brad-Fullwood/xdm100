//! Reads WAV files a piece at a time. An hour of a call is over 1 GB as samples.
use anyhow::{Context, Result, ensure};
use hound::{SampleFormat, WavReader, WavSpec};
use std::{fs::File, io::BufReader, path::Path};

pub struct WavFrames {
    reader: WavReader<BufReader<File>>,
}

impl WavFrames {
    pub fn open(path: &Path) -> Result<Self> {
        let reader = WavReader::open(path).with_context(|| format!("open {}", path.display()))?;
        let spec = reader.spec();
        ensure!(matches!(spec.channels, 1 | 2), "unsupported channel count {}", spec.channels);
        ensure!(
            matches!((spec.sample_format, spec.bits_per_sample), (SampleFormat::Float, 32) | (SampleFormat::Int, 16 | 24 | 32)),
            "unsupported WAV format {:?} {}-bit", spec.sample_format, spec.bits_per_sample
        );
        Ok(Self { reader })
    }

    pub fn spec(&self) -> WavSpec {
        self.reader.spec()
    }

    /// Frames in the file.
    pub fn len(&self) -> usize {
        self.reader.duration() as usize
    }

    pub fn seek(&mut self, frame: usize) -> Result<()> {
        Ok(self.reader.seek(frame.min(self.len()) as u32)?)
    }

    /// Up to `count` frames from here on, fewer at the end. One channel sounds on both sides.
    pub fn read(&mut self, count: usize) -> Result<Vec<[f32; 2]>> {
        let spec = self.spec();
        let samples = count.min(self.len()) * usize::from(spec.channels);
        let samples: Vec<f32> = match spec.sample_format {
            SampleFormat::Float => self.reader.samples::<f32>().take(samples).collect::<Result<_, _>>()?,
            SampleFormat::Int => {
                let full = (1i64 << (spec.bits_per_sample - 1)) as f32;
                let samples = self.reader.samples::<i32>().take(samples);
                samples.map(|s| s.map(|v| v as f32 / full)).collect::<Result<_, _>>()?
            }
        };
        Ok(match spec.channels {
            1 => samples.into_iter().map(|s| [s; 2]).collect(),
            _ => samples.as_chunks::<2>().0.to_vec(),
        })
    }
}
