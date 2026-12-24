//! The mixer: which devices feed it, the mixes it makes, and the pads.
use crate::settings::{Param, Sound, Spec};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

pub const MAX_MICS: usize = 4;
pub const BANKS: u8 = 8;
pub const PADS_PER_BANK: u8 = 8;

/// A fader at its minimum is silent.
pub const FADER: Spec = Spec {
    label: "Level",
    unit: "dB",
    min: -60.0,
    max: 12.0,
    default: 0.0,
    log: false,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Virtual {
    System,
    Game,
    Music,
    Browser,
    Chat,
    Virtual1,
    Virtual2,
}

impl Virtual {
    pub const ALL: [Self; 7] = [
        Self::System,
        Self::Game,
        Self::Music,
        Self::Browser,
        Self::Chat,
        Self::Virtual1,
        Self::Virtual2,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Game => "Game",
            Self::Music => "Music",
            Self::Browser => "Browser",
            Self::Chat => "Callers",
            Self::Virtual1 => "Virtual 1",
            Self::Virtual2 => "Virtual 2",
        }
    }

    pub fn pipewire_name(self) -> &'static str {
        match self {
            Self::System => "unify_system",
            Self::Game => "unify_game",
            Self::Music => "unify_music",
            Self::Browser => "unify_browser",
            Self::Chat => "unify_chat",
            Self::Virtual1 => "unify_virtual_1",
            Self::Virtual2 => "unify_virtual_2",
        }
    }

    pub fn pipewire_description(self) -> &'static str {
        match self {
            Self::System => "Mixer: System",
            Self::Game => "Mixer: Game",
            Self::Music => "Mixer: Music",
            Self::Browser => "Mixer: Browser",
            Self::Chat => "Mixer: Call",
            Self::Virtual1 => "Mixer: Spare 1",
            Self::Virtual2 => "Mixer: Spare 2",
        }
    }
}

/// What feeds a channel. It is also the channel's identity: a source has one channel.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    /// The XDM-100, whatever its serial number.
    Xdm100,
    /// Another microphone, by its PipeWire node name.
    Mic(String),
    /// A playback device this program creates.
    Virtual(Virtual),
    /// The sounds the pads play.
    Pads,
}

impl Source {
    pub fn is_mic(&self) -> bool {
        matches!(self, Self::Xdm100 | Self::Mic(_))
    }

    /// Stable identifier for meters and multitrack filenames.
    pub fn key(&self) -> String {
        match self {
            Self::Xdm100 => "xdm100".into(),
            Self::Pads => "pads".into(),
            Self::Virtual(v) => v.pipewire_name().into(),
            Self::Mic(node) => format!(
                "mic_{}",
                node.chars()
                    .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
                    .collect::<String>()
            ),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mix {
    /// The main mix. The other mixes follow its faders.
    Stream,
    /// Virtual microphone for call and voice-chat apps.
    Chat,
    Recording,
    Monitor,
    Headphones1,
    Headphones2,
    Headphones3,
    Headphones4,
}

impl Mix {
    pub const ALL: [Self; 8] = [
        Self::Stream,
        Self::Chat,
        Self::Recording,
        Self::Monitor,
        Self::Headphones1,
        Self::Headphones2,
        Self::Headphones3,
        Self::Headphones4,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Stream => "Stream",
            Self::Chat => "Call",
            Self::Recording => "Recording",
            Self::Monitor => "Speakers",
            Self::Headphones1 => "Headphones 1",
            Self::Headphones2 => "Headphones 2",
            Self::Headphones3 => "Headphones 3",
            Self::Headphones4 => "Headphones 4",
        }
    }

    pub fn pipewire_name(self) -> Option<&'static str> {
        match self {
            Self::Stream => Some("unify_stream"),
            Self::Chat => Some("unify_chat_mic"),
            _ => None,
        }
    }

    pub fn pipewire_description(self) -> Option<&'static str> {
        match self {
            Self::Stream => Some("Mixer: Stream microphone"),
            Self::Chat => Some("Mixer: Call microphone"),
            _ => None,
        }
    }

    /// Mixes a person hears, which need a playback device.
    pub fn is_output(self) -> bool {
        self >= Self::Monitor
    }
}

/// How a channel's level in a mix relates to its fader.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Send {
    /// This many dB from the fader.
    Linked(f64),
    /// A level of its own in dB.
    Unlinked(f64),
    Off,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Channel {
    pub source: Source,
    /// Shown instead of the source's own name.
    pub name: Option<String>,
    pub colour: u8,
    /// dB before processing, for sources with no gain of their own.
    pub gain: f64,
    /// The fader, in dB.
    pub level: f64,
    pub muted: bool,
    /// Heard alone in the monitor and headphone mixes.
    pub listen: bool,
    /// Processing for microphones other than the XDM-100, whose sound is [`Settings::sound`].
    ///
    /// [`Settings::sound`]: crate::settings::Settings::sound
    pub sound: Sound,
    /// Sends the user has changed. See [`Channel::send`].
    pub sends: BTreeMap<Mix, Send>,
}

impl Default for Channel {
    fn default() -> Self {
        Self::new(Source::Xdm100)
    }
}

impl Channel {
    pub fn new(source: Source) -> Self {
        let colour = match &source {
            Source::Xdm100 => 0,
            Source::Mic(_) => 1,
            Source::Pads => 2,
            Source::Virtual(v) => 3 + *v as u8,
        };
        Self {
            source,
            name: None,
            colour,
            gain: 0.0,
            level: 0.0,
            muted: false,
            listen: false,
            sound: Sound::default(),
            sends: BTreeMap::new(),
        }
    }

    pub fn label(&self) -> String {
        self.name.clone().unwrap_or_else(|| match &self.source {
            Source::Xdm100 => "XDM-100".into(),
            Source::Mic(node) => node.clone(),
            Source::Virtual(v) => v.label().into(),
            Source::Pads => "Pads".into(),
        })
    }

    /// Callers do not get their own voices back, and mics stay out of the speakers, until asked for.
    /// A mic goes into the recording at 0 dB whatever its fader says.
    pub fn send(&self, mix: Mix) -> Send {
        self.sends.get(&mix).copied().unwrap_or({
            let callers_to_callers =
                mix == Mix::Chat && self.source == Source::Virtual(Virtual::Chat);
            if mix == Mix::Recording && self.source.is_mic() {
                Send::Unlinked(0.0)
            } else if callers_to_callers || (mix.is_output() && self.source.is_mic()) {
                Send::Off
            } else {
                Send::Linked(0.0)
            }
        })
    }

    /// The channel's level in a mix in dB, or `None` when it is silent there.
    pub fn level_in(&self, mix: Mix) -> Option<f64> {
        let level = match (mix, self.send(mix)) {
            (Mix::Stream, Send::Off) | (_, Send::Off) => return None,
            (Mix::Stream, _) => self.level,
            (_, Send::Linked(_)) if self.level <= FADER.min => return None,
            (_, Send::Linked(offset)) => self.level + offset,
            (_, Send::Unlinked(level)) => level,
        };
        (level > FADER.min).then_some(level.min(FADER.max))
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MixOutput {
    /// Whether the mix has a device. The Recording mix needs none.
    pub enabled: bool,
    pub level: f64,
    pub muted: bool,
    /// Playback device for [`Mix::is_output`] mixes. `None` is the headphone socket on the XDM-100
    /// for `Headphones1` and the default speakers for the rest.
    pub device: Option<String>,
}

impl Default for MixOutput {
    fn default() -> Self {
        Self {
            enabled: false,
            level: 0.0,
            muted: false,
            device: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Mixer {
    /// Whether the software virtual mixer and PipeWire virtual nodes are active.
    pub enabled: bool,
    /// In the order shown.
    pub channels: Vec<Channel>,
    pub outputs: BTreeMap<Mix, MixOutput>,
    /// Which mix each output plays, when it plays another one than its own.
    pub hears: BTreeMap<Mix, Mix>,
    /// Optional software voice effects applied to mic channels (outside pad triggers).
    pub voice: Voice,
    pub ultra_low_latency: bool,
    /// Bring a finished recording to a normal listening level.
    pub auto_level: bool,
}

impl Default for Mixer {
    fn default() -> Self {
        let on = || MixOutput {
            enabled: true,
            ..MixOutput::default()
        };
        Self {
            enabled: true,
            channels: vec![
                Channel::new(Source::Xdm100),
                Channel::new(Source::Virtual(Virtual::System)),
                Channel::new(Source::Virtual(Virtual::Game)),
                Channel::new(Source::Virtual(Virtual::Chat)),
                Channel::new(Source::Virtual(Virtual::Music)),
                Channel::new(Source::Virtual(Virtual::Browser)),
                Channel::new(Source::Pads),
            ],
            outputs: [
                (Mix::Stream, on()),
                (Mix::Chat, on()),
                (Mix::Recording, on()),
                (Mix::Monitor, on()),
            ]
            .into(),
            hears: BTreeMap::new(),
            voice: Voice::default(),
            ultra_low_latency: false,
            auto_level: true,
        }
    }
}

impl Mixer {
    pub fn channel(&self, source: &Source) -> Option<&Channel> {
        self.channels.iter().find(|c| &c.source == source)
    }

    pub fn output(&self, mix: Mix) -> MixOutput {
        self.outputs.get(&mix).cloned().unwrap_or_default()
    }

    /// One channel for each source, at most [`MAX_MICS`] microphones, every level in range.
    pub fn complete(mut self) -> Self {
        let mut seen = BTreeSet::new();
        let mut mics = 0;
        self.channels.retain(|c| {
            if !seen.insert(c.source.clone()) {
                return false;
            }
            if c.source.is_mic() {
                mics += 1;
                mics <= MAX_MICS
            } else {
                true
            }
        });
        for channel in &mut self.channels {
            channel.gain = within(channel.gain, 0.0, -24.0, 60.0);
            channel.level = fader(channel.level);
            channel.sound = std::mem::take(&mut channel.sound).complete();
            for send in channel.sends.values_mut() {
                match send {
                    Send::Linked(offset) => *offset = within(*offset, 0.0, -72.0, 72.0),
                    Send::Unlinked(level) => *level = fader(*level),
                    Send::Off => {}
                }
            }
        }
        for output in self.outputs.values_mut() {
            output.level = fader(output.level);
        }
        self
    }
}

fn within(value: f64, default: f64, min: f64, max: f64) -> f64 {
    if value.is_finite() {
        value.clamp(min, max)
    } else {
        default
    }
}

fn fader(value: f64) -> f64 {
    within(value, FADER.default, FADER.min, FADER.max)
}

/// Pads by number, 0 to 63: bank times eight plus the pad's place in the bank.
pub type Pads = BTreeMap<u8, Pad>;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pad {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub colour: u8,
    pub action: PadAction,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PadAction {
    Sound(Sample),
    /// Change the voice on every microphone.
    Voice { voice: Voice, latch: bool },
    Mixer { action: MixerAction, latch: bool },
    Midi(Midi),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Play {
    /// Press to start, press to stop.
    Toggle,
    /// Every press starts it from the beginning.
    #[default]
    OneShot,
    /// Plays while the pad is down.
    Hold,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Sample {
    pub file: PathBuf,
    /// dB
    pub gain: f64,
    pub play: Play,
    pub repeat: bool,
    /// Carry on from where it stopped.
    pub resume: bool,
    /// Seconds into the file.
    pub start: f64,
    pub stop: Option<f64>,
    /// Seconds.
    pub fade_in: f64,
    pub fade_out: f64,
}

impl Default for Sample {
    fn default() -> Self {
        Self {
            file: PathBuf::new(),
            gain: 0.0,
            play: Play::default(),
            repeat: false,
            resume: false,
            start: 0.0,
            stop: None,
            fade_in: 0.0,
            fade_out: 0.0,
        }
    }
}

/// What a sound pad's file holds.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PadSound {
    pub secs: f64,
    /// The loudest of each equal part of it, from 0 to 1.
    pub peaks: Vec<f32>,
    /// Why it cannot play.
    pub failed: Option<String>,
}

/// Voice effects, each `None` when it is off. Proportions are 0 to 1.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Voice {
    pub reverb: Option<Reverb>,
    pub echo: Option<Echo>,
    pub robot: Option<Robot>,
    pub megaphone: Option<Megaphone>,
    /// Semitones, -12 to 12, with hundredths.
    pub pitch: Option<f64>,
    pub disguise: bool,
}

impl Voice {
    pub fn is_active(&self) -> bool {
        self.reverb.is_some()
            || self.echo.is_some()
            || self.robot.is_some()
            || self.megaphone.is_some()
            || self.pitch.is_some_and(|p| p.abs() > 0.01)
            || self.disguise
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Megaphone {
    pub mix: f64,
    pub drive: f64,
}

impl Default for Megaphone {
    fn default() -> Self {
        Self {
            mix: 1.0,
            drive: 0.6,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PadStatus {
    pub active: bool,
    pub progress: f32,
    /// Only the user hears it. `active` is false then, and `progress` is that of the preview.
    pub preview: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ActiveActions {
    pub censor: bool,
    pub trash_talk: bool,
    pub faded: bool,
    pub backchannel: bool,
    pub ducking: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Room {
    SmallRoom,
    MediumRoom,
    #[default]
    LargeRoom,
    SmallHall,
    LargeHall,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Reverb {
    pub room: Room,
    pub mix: f64,
    /// Hz
    pub low_cut: f64,
    pub high_cut: f64,
}

impl Default for Reverb {
    fn default() -> Self {
        Self {
            room: Room::default(),
            mix: 0.35,
            low_cut: 120.0,
            high_cut: 8000.0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Echo {
    pub mix: f64,
    /// Seconds, up to 1.
    pub delay: f64,
    pub decay: f64,
    /// Hz
    pub low_cut: f64,
    pub high_cut: f64,
}

impl Default for Echo {
    fn default() -> Self {
        Self {
            mix: 0.35,
            delay: 0.3,
            decay: 0.4,
            low_cut: 120.0,
            high_cut: 8000.0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Robot {
    /// 1 to 3
    pub kind: u8,
    pub mix: f64,
}

impl Default for Robot {
    fn default() -> Self {
        Self { kind: 1, mix: 1.0 }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MixerAction {
    /// Silence every channel in every mix and play a tone, or a file, over it.
    Censor { file: Option<PathBuf> },
    /// Keep this side of a call from hearing the pads and playback, while the stream still does.
    TrashTalk,
    /// Fade every mix out, and back in at the next press.
    Fade {
        in_seconds: f64,
        out_seconds: f64,
        /// Leave the first microphone at its level.
        exclude_host: bool,
    },
    /// Talk to these sources and hear them without the stream or the recording hearing it.
    BackChannel { sources: BTreeSet<Source> },
    /// Lower everything but the first microphone while it hears speech.
    Ducking {
        /// dB, negative.
        depth: f64,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Midi {
    /// A note, or a control change.
    pub note: bool,
    /// 1 to 16
    pub channel: u8,
    pub number: u8,
    pub value: u8,
    pub on_press: bool,
    pub on_release: bool,
}

impl Default for Midi {
    fn default() -> Self {
        Self {
            note: false,
            channel: 1,
            number: 0,
            value: 127,
            on_press: true,
            on_release: false,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tracks {
    /// The Recording mix.
    #[default]
    Stereo,
    /// The Recording mix and each channel on its own.
    Multi,
}

/// Processing with every effect off, which costs nothing to skip.
pub fn is_plain(sound: &Sound) -> bool {
    sound.enabled.is_empty() && sound.high_pass == Default::default()
}

/// The values software processing needs, in the units of [`Param::spec`].
pub fn values(sound: &Sound) -> impl Fn(Param) -> f32 + '_ {
    |param| sound.get(param) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_linked_send_keeps_its_offset_and_goes_silent_with_the_fader() {
        let mut channel = Channel::new(Source::Virtual(Virtual::Music));
        channel.sends.insert(Mix::Chat, Send::Linked(-10.0));
        channel.level = -5.0;
        assert_eq!(channel.level_in(Mix::Stream), Some(-5.0));
        assert_eq!(channel.level_in(Mix::Chat), Some(-15.0));
        channel.level = FADER.min;
        assert_eq!(channel.level_in(Mix::Chat), None);
        channel.sends.insert(Mix::Chat, Send::Unlinked(-3.0));
        assert_eq!(channel.level_in(Mix::Chat), Some(-3.0));
    }

    #[test]
    fn defaults_keep_callers_from_hearing_themselves_and_mics_out_of_the_speakers() {
        let chat = Channel::new(Source::Virtual(Virtual::Chat));
        assert_eq!(chat.send(Mix::Chat), Send::Off);
        assert_eq!(chat.send(Mix::Monitor), Send::Linked(0.0));
        let mic = Channel::new(Source::Xdm100);
        assert_eq!(mic.send(Mix::Headphones1), Send::Off);
        assert_eq!(mic.level_in(Mix::Chat), Some(0.0));
    }

    #[test]
    fn a_mic_records_at_full_level_whatever_its_fader_says() {
        let mut mic = Channel::new(Source::Xdm100);
        mic.level = -25.0;
        assert_eq!(mic.level_in(Mix::Recording), Some(0.0));
        assert_eq!(mic.level_in(Mix::Stream), Some(-25.0));
        let music = Channel::new(Source::Virtual(Virtual::Music));
        assert_eq!(music.send(Mix::Recording), Send::Linked(0.0));
    }

    #[test]
    fn repairs_a_mixer_written_by_hand() {
        let mut mixer = Mixer::default();
        mixer.channels.clear();
        mixer.channels.push(Channel::new(Source::Xdm100));
        mixer.channels.push(Channel::new(Source::Xdm100));
        for i in 0..6 {
            mixer
                .channels
                .push(Channel::new(Source::Mic(format!("mic{i}"))));
        }
        mixer.channels[0].level = f64::NAN;
        let mixer = mixer.complete();
        assert_eq!(mixer.channels.len(), MAX_MICS);
        assert_eq!(mixer.channels[0].level, 0.0);
        let text = serde_json::to_string(&mixer).unwrap();
        assert_eq!(serde_json::from_str::<Mixer>(&text).unwrap(), mixer);
    }
}
