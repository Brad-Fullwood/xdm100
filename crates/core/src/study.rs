//! What a recording tells about a voice, and how it sounds through other settings.
use crate::studio::{SPECTRUM, Studio};
use crate::words::Who;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Rows of a [`Study`]'s pictures for each second of sound.
pub const ROWS: usize = 40;
/// The longest part that is shown and played, in seconds.
pub const PART: f64 = 12.0;
/// With less speech than this, in seconds, tone, pace and melody say more about the words than about
/// the voice.
pub const ENOUGH: f32 = 12.0;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StudyRequest {
    /// The folder of the recording.
    pub dir: PathBuf,
    /// For a call, use the local microphone unless the listener chooses the other side.
    #[serde(default)]
    pub speaker: Option<Who>,
    /// Where the part starts, in seconds. `None` for the part with the most speech.
    pub from: Option<f64>,
    /// The studio sound to try on it.
    pub studio: Studio,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Study {
    pub dir: PathBuf,
    /// The isolated side of a call. None for a recording with a single source or a mix.
    pub speaker: Option<Who>,
    /// The part that is shown and played, in seconds.
    pub from: f64,
    pub secs: f64,
    /// Its sound file has the voice as the mic sent it. Older recordings have what was on at the time.
    pub untouched: bool,
    /// Length of the recording.
    pub total: f64,
    /// [`SPECTRUM`] levels for each row, as recorded and with the studio sound. Both are equally loud.
    pub before: Vec<u8>,
    pub after: Vec<u8>,
    /// The pitch in Hz for each row, or 0 where there is none.
    pub pitch: Vec<f32>,
    pub portrait: Portrait,
    pub change: Change,
    /// Studio sound worked out for this voice. `None` with too little speech.
    pub fitted: Option<Studio>,
    pub studio: Studio,
    pub error: Option<String>,
}

impl Study {
    pub fn rows(&self) -> usize {
        self.before.len() / SPECTRUM
    }
}

/// The voice, from up to [`LOOKED_AT`] seconds of the recording.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Portrait {
    /// Seconds with speech in them.
    pub speech: f32,
    /// Usual lowest, middle and usual highest pitch in Hz.
    pub pitch: Option<[f32; 3]>,
    /// How far the pitch usually moves from its middle, in semitones.
    pub melody: f32,
    /// Syllables a second while speaking.
    pub pace: Option<f32>,
    /// Pauses of a quarter of a second or more, for each minute.
    pub pauses: f32,
    /// How far speech is above the noise, in dB.
    pub noise: f32,
    /// Seconds that a sound needs to die away in the room.
    pub echo: Option<f32>,
}

impl Portrait {
    pub fn is_enough(&self) -> bool {
        self.speech >= ENOUGH
    }
}

pub const LOOKED_AT: f64 = 90.0;

/// The part before and after studio sound.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Change {
    /// For each third of an octave: its frequency, and how much more of it there is than in usual
    /// speech, in dB, before and after.
    pub tone: Vec<(f32, [f32; 2])>,
    /// How loud S sounds are against the voice, in dB.
    pub sharp: Option<[f32; 2]>,
    /// How far speech is above the noise, in dB.
    pub noise: [f32; 2],
}

/// What the sound is played through, so that it can be heard as others hear it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Through {
    /// Nothing but the user's own speakers.
    #[default]
    Plain,
    /// A call on good headphones.
    Call,
    /// A call on the small speakers of a laptop.
    Laptop,
    /// A telephone.
    Phone,
}

/// Plays the part of the last study over and over.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Taste {
    /// With the studio sound, or as recorded.
    pub processed: bool,
    pub studio: Studio,
    pub through: Through,
}
