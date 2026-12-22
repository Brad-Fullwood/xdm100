//! `xdm100-words <model folder>`: turns speech into words. The service runs it as a program of its
//! own, because the model takes 1.2 GB of memory, which is free again when this ends.
//!
//! It reads a [`Hear`] line and its sound from standard input, answers with a [`Heard`] line, and
//! ends when the input does.
use anyhow::{Context, Result};
use sherpa_onnx::{OfflineRecognizer, OfflineRecognizerConfig, OfflineTransducerModelConfig};
use std::{
    io::{self, BufRead, Read},
    path::Path,
};
use xdm100_core::{
    ipc,
    words::{Hear, Heard, Word},
};

const THREADS: i32 = 4;
/// Calls and everything else on the computer go first.
const NICE: i32 = 10;
/// The last word gets this long when the model does not say how long it is, in seconds.
const WORD: f64 = 0.3;

fn main() -> Result<()> {
    let folder = std::env::args().nth(1).context("usage: xdm100-words <model folder>")?;
    let _ = rustix::process::nice(NICE);
    let recognizer = match load(Path::new(&folder)) {
        Ok(recognizer) => recognizer,
        Err(e) => return Ok(ipc::send(io::stdout(), &Heard::Failed(format!("{e:#}")))?),
    };
    ipc::send(io::stdout(), &Heard::Ready)?;
    let mut input = io::stdin().lock();
    let mut line = String::new();
    while input.read_line(&mut line)? > 0 {
        let hear: Hear = serde_json::from_str(&line)?;
        line.clear();
        let mut bytes = vec![0; hear.samples * 4];
        input.read_exact(&mut bytes)?;
        let sound: Vec<f32> = bytes.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
        let answer = words(&recognizer, &sound, hear.rate).map_or_else(|| Heard::Failed("no answer".into()), Heard::Words);
        ipc::send(io::stdout(), &answer)?;
    }
    Ok(())
}

fn load(folder: &Path) -> Result<OfflineRecognizer> {
    let file = |name: &str| Some(folder.join(name).to_string_lossy().into_owned());
    let mut config = OfflineRecognizerConfig::default();
    // Hotwords need the beam search, which loses parts of sentences with this model.
    let model = &mut config.model_config;
    model.transducer = OfflineTransducerModelConfig {
        encoder: file("encoder.int8.onnx"),
        decoder: file("decoder.int8.onnx"),
        joiner: file("joiner.int8.onnx"),
    };
    model.tokens = file("tokens.txt");
    model.model_type = Some("nemo_transducer".into());
    model.provider = Some("cpu".into());
    model.num_threads = THREADS;
    OfflineRecognizer::create(&config).context("the speech model could not be loaded")
}

fn words(recognizer: &OfflineRecognizer, sound: &[f32], rate: u32) -> Option<Vec<Word>> {
    let stream = recognizer.create_stream();
    stream.accept_waveform(rate as i32, sound);
    recognizer.decode(&stream);
    let result = stream.get_result()?;
    let starts = result.timestamps.unwrap_or_default();
    let lengths = result.durations.unwrap_or_default();
    Some(join(&result.tokens, &starts, &lengths))
}

/// The model answers in pieces of words. A piece that starts a word starts with a space.
fn join(pieces: &[String], starts: &[f32], lengths: &[f32]) -> Vec<Word> {
    let mut words: Vec<Word> = vec![];
    for (i, piece) in pieces.iter().enumerate() {
        let start = starts.get(i).map_or(0.0, |&s| f64::from(s));
        let length = lengths.get(i).map_or(0.0, |&l| f64::from(l));
        let text = piece.trim_start_matches([' ', '▁']);
        match words.last_mut() {
            Some(word) if text.len() == piece.len() => {
                word.text += text;
                // Punctuation follows the word at no time of its own.
                if text.chars().any(char::is_alphanumeric) {
                    word.end = start + length;
                }
            }
            _ => words.push(Word { start, end: start + length, text: text.into() }),
        }
    }
    words.retain(|w| !w.text.is_empty());
    let next: Vec<f64> = words.iter().skip(1).map(|w| w.start).chain([f64::MAX]).collect();
    for (word, next) in words.iter_mut().zip(next) {
        let end = if word.end > word.start { word.end } else { word.start + WORD };
        word.end = end.min(next);
    }
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pieces_become_words_with_times() {
        let pieces = [" f", "ell", "ow", " Amer", "icans", ",", " a"].map(String::from);
        let starts = [1.28, 1.36, 1.52, 1.76, 2.08, 2.4, 3.28];
        let lengths = [0.08, 0.16, 0.24, 0.32, 0.32, 0.32, 0.0];
        let words = join(&pieces, &starts, &lengths);
        let texts: Vec<_> = words.iter().map(|w| w.text.as_str()).collect();
        assert_eq!(texts, ["fellow", "Americans,", "a"]);
        assert!((words[0].start - 1.28).abs() < 1e-6 && (words[0].end - 1.76).abs() < 1e-6);
        assert!((words[1].end - 2.4).abs() < 1e-6, "the comma is not part of the time");
        assert!((words[2].end - 3.58).abs() < 1e-6);
    }
}
