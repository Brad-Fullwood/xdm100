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

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WordsState {
    pub model: Model,
    /// The recording a transcript is being made of, and how far it is from 0 to 1.
    pub working: Option<(PathBuf, f32)>,
    pub dictation: Dictation,
    /// What was dictated last.
    pub last_words: String,
    /// Recordings that get a transcript after the one being worked on.
    pub waiting: Vec<PathBuf>,
    /// Why the last transcript could not be made.
    pub failed: Option<(PathBuf, String)>,
    /// What the user should know about the last dictation.
    pub notice: Option<String>,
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
