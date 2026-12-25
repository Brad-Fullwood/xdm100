//! One take of the voice, heard through several sounds.
use crate::{settings::Sound, studio::Studio, study::Through};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The longest take, in seconds.
pub const LONGEST: f32 = 30.0;
/// A take needs this much sound, in seconds.
pub const SHORTEST: f32 = 1.5;
/// Slices of a take in its picture.
pub const SLICES: usize = 240;
/// Pitches in [`Heard::tone`].
pub const TONES: usize = 32;
/// The level at the bottom of the picture, in dB. The top is 0 dB.
pub const BOTTOM: f32 = -72.0;

/// A sound to hear the take through.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Contender {
    pub name: String,
    /// What the mic does. It is worked out on this computer here, because a take can only go through
    /// the mic once.
    pub sound: Sound,
    pub studio: Studio,
}

/// What a client wants to hear.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Comparing {
    pub sounds: Vec<Contender>,
    /// The name of the sound that plays.
    pub now: String,
    pub playing: bool,
    /// All equally loud, so that the louder one does not win for that.
    pub equal: bool,
    pub through: Through,
}

/// The take that there is.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Take {
    pub secs: f32,
    /// Seconds since 1970.
    pub at: u64,
    pub heard: Heard,
}

/// What the take is like, plain or through a sound.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Heard {
    /// How loud the voice is, in LUFS.
    pub lufs: f32,
    /// How loud the room is between the words, in dB.
    pub room: f32,
    /// The part of the words that is cut away, from 0 to 1.
    pub lost: f32,
    /// Where that is, each from and to as parts of the take from 0 to 1.
    pub cuts: Vec<[f32; 2]>,
    /// The loudest point of each slice, from 0 at [`BOTTOM`] to 255 at 0 dB.
    pub shape: Vec<u8>,
    /// What the sound did to the tone of the words, in dB at pitches from the lowest to the highest of the equaliser.
    /// How much louder it made all of them is taken out.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tone: Vec<f32>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CompareState {
    /// Seconds of the take that is being made.
    pub recording: Option<f32>,
    pub take: Option<Take>,
    /// The sounds that can be heard, by name.
    pub ready: BTreeMap<String, Heard>,
    pub failed: Option<String>,
}
