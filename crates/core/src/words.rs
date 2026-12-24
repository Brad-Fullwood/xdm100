//! Speech to text on this computer: transcripts of recordings, and dictation.
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Who {
    You,
    Them,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Word {
    /// Seconds from the start of the recording.
    pub start: f64,
    pub end: f64,
    pub text: String,
}

/// What one person said between two pauses.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Said {
    /// `None` when the recording has one track.
    pub who: Option<Who>,
    pub words: Vec<Word>,
}

impl Said {
    pub fn text(&self) -> String {
        self.words.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ")
    }

    pub fn start(&self) -> f64 {
        self.words.first().map_or(0.0, |w| w.start)
    }
}

/// Kept as `transcript.json` next to the recording.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Transcript {
    pub said: Vec<Said>,
    /// Parts to leave out of copies, in seconds, in order and not touching. The recording itself
    /// keeps them.
    pub cuts: Vec<[f64; 2]>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextFormat {
    Markdown,
    /// Subtitles.
    Srt,
    Plain,
}

/// The speech model, which is downloaded when the user asks for it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Model {
    #[default]
    Missing,
    /// Bytes.
    Downloading { done: u64, total: u64 },
    Ready,
    Failed(String),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Dictation {
    #[default]
    Off,
    /// The model is being loaded. What is said now is kept.
    Starting,
    Listening,
    /// Turning the last words into text.
    Finishing,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WordsSettings {
    /// Names and terms to spell this way, such as "MobileNAV".
    pub vocabulary: Vec<String>,
    /// Type dictated words into the focused window. Off puts them on the clipboard.
    pub type_text: bool,
    /// Make a transcript of every new recording.
    pub transcribe_new: bool,
}

impl Default for WordsSettings {
    fn default() -> Self {
        Self { vocabulary: vec![], type_text: true, transcribe_new: false }
    }
}

/// Something that was dictated.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Passage {
    /// When it started, in seconds since 1970.
    pub at: u64,
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WordsState {
    pub model: Model,
    /// The recording a transcript is being made of, and how far it is from 0 to 1.
    pub working: Option<(PathBuf, f32)>,
    pub dictation: Dictation,
    /// What was dictated last.
    pub last_words: String,
    /// When that started, in seconds since 1970.
    pub last_at: u64,
    /// What was dictated before, the newest first. Only in memory, because it can hold anything.
    pub earlier: Vec<Passage>,
    /// Recordings that get a transcript after the one being worked on.
    pub waiting: Vec<PathBuf>,
    /// Why the last transcript could not be made.
    pub failed: Option<(PathBuf, String)>,
    /// What the user should know about the last dictation.
    pub notice: Option<String>,
    /// The desktop refused to let the last dictation be typed, so its words went to the clipboard.
    pub no_typing: bool,
}

impl WordsState {
    /// So many passages are kept.
    pub const EARLIER: usize = 30;

    /// Makes room for new words.
    pub fn next_passage(&mut self, now: u64) {
        let text = std::mem::take(&mut self.last_words).trim().to_owned();
        let at = std::mem::replace(&mut self.last_at, now);
        if !text.is_empty() {
            self.earlier.insert(0, Passage { at, text });
            self.earlier.truncate(Self::EARLIER);
        }
    }

    /// Changes the passage that started then, or forgets it when nothing is left of it. The last one stays as it is
    /// while words are still coming in, because the next ones bring the whole text again.
    pub fn set_passage(&mut self, at: u64, text: &str) {
        let text = text.trim();
        if self.last_at == at && !self.last_words.trim().is_empty() {
            if self.dictation == Dictation::Off {
                self.last_words = text.to_owned();
            }
        } else if text.is_empty() {
            self.earlier.retain(|p| p.at != at);
        } else if let Some(passage) = self.earlier.iter_mut().find(|p| p.at == at) {
            passage.text = text.to_owned();
        }
    }
}

/// What the service asks the speech program: this line, and after it as many mono samples as 32-bit
/// floats, lowest byte first.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct Hear {
    pub samples: usize,
    /// Samples a second.
    pub rate: u32,
}

/// What the speech program answers. The first is `Ready` or `Failed`, then one for each [`Hear`].
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Heard {
    Ready,
    /// Times are from the start of the sound.
    Words(Vec<Word>),
    Failed(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_passage_is_changed_or_forgotten_by_when_it_started() {
        let old = |at, text: &str| Passage { at, text: text.into() };
        let mut state = WordsState { last_words: "Now".into(), last_at: 30, earlier: vec![old(20, "b"), old(10, "a")], ..Default::default() };
        state.set_passage(10, " A ");
        state.set_passage(20, "");
        state.set_passage(99, "nobody");
        assert_eq!(state.earlier, [old(10, "A")]);
        state.dictation = Dictation::Listening;
        state.set_passage(30, "");
        assert_eq!(state.last_words, "Now", "more words are coming");
        state.dictation = Dictation::Off;
        state.set_passage(30, "Then");
        assert_eq!(state.last_words, "Then");
        state.set_passage(30, "");
        assert!(state.last_words.is_empty());
    }

    #[test]
    fn earlier_words_are_kept_newest_first() {
        let mut state = WordsState::default();
        state.next_passage(5);
        assert!(state.earlier.is_empty(), "nothing was said yet");
        for i in 0..40 {
            state.last_words = format!(" words {i} ");
            state.next_passage(10 + i);
        }
        assert_eq!(state.earlier.len(), WordsState::EARLIER);
        assert_eq!(state.earlier[0], Passage { at: 48, text: "words 39".into() });
        assert!(state.last_words.is_empty());
    }
}
