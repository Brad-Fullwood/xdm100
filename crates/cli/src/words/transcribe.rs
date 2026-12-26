//! Turns recordings into transcripts, one after the other.
use super::{Shared, read, write};
use anyhow::{Context, Result};
use hound::{SampleFormat, WavReader};
use std::{
    fs::File,
    io::BufReader,
    path::{Path, PathBuf},
};
use xdm100_core::{
    ipc::Event,
    recording::{RecordingEntry, call_tracks, checked_recording_dir},
    transcript::paragraphs,
    words::{Said, Transcript, Who, Word},
};

/// The model gets at most this much at once, and at least the second, in seconds.
const LONGEST: usize = 30;
const SHORTEST: usize = 12;
/// Sound that stays below this has no speech in it (-60 dB).
const SILENCE: f32 = 0.001;

/// Works until the queue is empty.
pub fn work(shared: &Shared) {
    while let Some(dir) = next(shared) {
        let result = transcribe(shared, &dir);
        let mut state = shared.state();
        // None after a stop: `working` is no longer this recording.
        let mine = state.working.take_if(|(working, _)| *working == dir).is_some();
        if mine && let Err(e) = result {
            state.failed = Some((dir, format!("{e:#}")));
        }
    }
}

fn next(shared: &Shared) -> Option<PathBuf> {
    let mut state = shared.state();
    if state.waiting.is_empty() {
        return None;
    }
    let dir = state.waiting.remove(0);
    state.working = Some((dir.clone(), 0.0));
    Some(dir)
}

fn transcribe(shared: &Shared, dir: &Path) -> Result<()> {
    let folder = checked_recording_dir(dir)?;
    let entry: RecordingEntry =
        serde_json::from_slice(&std::fs::read(folder.join("recording.json"))?)?;
    let tracks = if let Some([you, them]) = call_tracks(&folder) {
        vec![(Some(Who::You), you), (Some(Who::Them), them)]
    } else {
        vec![(None, entry.mix_file)]
    };
    let mut said: Vec<Said> = vec![];
    let count = tracks.len() as f32;
    for (i, (who, file)) in tracks.into_iter().enumerate() {
        let hear = |sound: &[f32], rate| shared.speech.hear(sound, rate);
        let words = track(&file, hear, |part| {
            let mut state = shared.state();
            match &mut state.working {
                Some((working, progress)) if working == dir => {
                    *progress = (i as f32 + part) / count;
                    true
                }
                _ => false,
            }
        })?;
        let Some(words) = words else { return Ok(()) };
        said.extend(paragraphs(who, words));
    }
    said.sort_by(|a, b| a.start().total_cmp(&b.start()));
    {
        let _held = shared.files.lock();
        if !shared.state().working.as_ref().is_some_and(|(working, _)| working == dir) {
            return Ok(());
        }
        // Failure to load an existing transcript must not silently clear its edits.
        let cuts = read(dir)?.map(|old| old.cuts).unwrap_or_default();
        write(dir, &Transcript { said, cuts })?;
    }
    let transcript = super::load(shared, dir)?;
    let _ = shared.events.send(Event::Transcript { dir: dir.into(), transcript });
    Ok(())
}

/// The words of one file, read in parts so that a long one needs no more memory. `None` when
/// `go_on` says stop. It is told how far this is.
fn track(
    file: &Path,
    hear: impl Fn(&[f32], u32) -> Result<Vec<Word>>,
    go_on: impl Fn(f32) -> bool,
) -> Result<Option<Vec<Word>>> {
    let mut reader = WavReader::open(file).with_context(|| format!("open {}", file.display()))?;
    let rate = reader.spec().sample_rate;
    let second = rate as usize;
    let total = reader.duration().max(1) as f32;
    let mut sound = Mono::new(&mut reader);
    let (mut buffer, mut start, mut words) = (vec![], 0, vec![]);
    loop {
        if !go_on(start as f32 / total) {
            return Ok(None);
        }
        let room = LONGEST * second - buffer.len();
        for sample in sound.by_ref().take(room) {
            buffer.push(sample?);
        }
        if buffer.is_empty() {
            return Ok(Some(words));
        }
        let end = if buffer.len() < LONGEST * second {
            buffer.len()
        } else {
            quietest(&buffer, SHORTEST * second, second)
        };
        let part = &buffer[..end];
        if part.iter().any(|s| s.abs() > SILENCE) {
            let offset = start as f64 / f64::from(rate);
            words.extend(hear(part, rate)?.into_iter().map(|w| Word {
                start: w.start + offset,
                end: w.end + offset,
                ..w
            }));
        }
        start += end;
        buffer.drain(..end);
    }
}

/// The middle of the quietest 0.3 s after `from`, which is the best place to divide speech.
pub fn quietest(sound: &[f32], from: usize, second: usize) -> usize {
    let block = second / 100;
    let window = 30;
    let levels: Vec<f32> =
        sound[from..].chunks_exact(block).map(|b| b.iter().map(|s| s * s).sum()).collect();
    let quiet = levels
        .windows(window)
        .enumerate()
        .min_by(|a, b| a.1.iter().sum::<f32>().total_cmp(&b.1.iter().sum()));
    quiet.map_or(sound.len(), |(i, _)| from + (i + window / 2) * block)
}

/// The samples of a WAV file with its channels mixed into one.
struct Mono<'a> {
    reader: &'a mut WavReader<BufReader<File>>,
}

impl<'a> Mono<'a> {
    fn new(reader: &'a mut WavReader<BufReader<File>>) -> Self {
        Self { reader }
    }
}

impl Iterator for Mono<'_> {
    type Item = Result<f32>;

    fn next(&mut self) -> Option<Self::Item> {
        let spec = self.reader.spec();
        let channels = usize::from(spec.channels);
        let mut sum = 0.0;
        for _ in 0..channels {
            let sample = match spec.sample_format {
                SampleFormat::Float => self.reader.samples::<f32>().next()?,
                SampleFormat::Int => {
                    let full = (1u32 << (spec.bits_per_sample - 1)) as f32;
                    self.reader.samples::<i32>().next()?.map(|s| s as f32 / full)
                }
            };
            match sample {
                Ok(sample) => sum += sample,
                Err(e) => return Some(Err(e.into())),
            }
        }
        Some(Ok(sum / channels as f32))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hound::{WavSpec, WavWriter};
    use std::cell::RefCell;

    #[test]
    fn a_long_file_is_divided_where_it_is_quiet() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("long.wav");
        let rate = 8000;
        let spec = WavSpec { channels: 2, sample_rate: rate, bits_per_sample: 24, sample_format: SampleFormat::Int };
        let mut writer = WavWriter::create(&path, spec).unwrap();
        // 70 s of sound with silence from 20 s to 21 s and from 45 s to 46 s.
        for i in 0..70 * rate {
            let quiet = [20, 45].contains(&(i / rate));
            let sample = if quiet { 0 } else { 4_000_000 };
            writer.write_sample(sample).unwrap();
            writer.write_sample(sample).unwrap();
        }
        writer.finalize().unwrap();

        let parts = RefCell::new(vec![]);
        let hear = |sound: &[f32], _| {
            parts.borrow_mut().push(sound.len() as f64 / 8000.0);
            assert!((sound[0] - 0.4768).abs() < 0.001 || sound[0] == 0.0);
            Ok(vec![Word { start: 1.0, end: 2.0, text: "word".into() }])
        };
        let words = track(&path, hear, |_| true).unwrap().unwrap();
        let parts = parts.into_inner();
        assert_eq!(parts.len(), 3);
        assert!((20.0..21.0).contains(&parts[0]) && (45.0..46.0).contains(&(parts[0] + parts[1])));
        assert!((parts.iter().sum::<f64>() - 70.0).abs() < 1e-6, "nothing is lost");
        assert!((words[1].start - parts[0] - 1.0).abs() < 1e-6, "times count from the start of the file");
        let hear = |_: &[f32], _| Ok(vec![]);
        assert!(track(&path, hear, |part| part < 0.3).unwrap().is_none(), "it stops when told");
    }
}
