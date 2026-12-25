//! Calls: which programs count, what happens when one starts, and who talked how much.
//!
//! Only levels are looked at. No sound is kept unless the user asks for notes in that call.
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, path::PathBuf};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CallSettings {
    /// Programs whose use of the mic is a call, by the name PipeWire has for them. Compared without
    /// case, as part of the name.
    pub apps: BTreeSet<String>,
    /// Use this preset during calls, and go back to the sound from before afterwards.
    pub preset: Option<String>,
    /// Pause music players when a call starts, and let them go on when it ends.
    pub pause_music: bool,
    /// Turn the voice pedals off when a call starts.
    pub no_pedals: bool,
    /// Show the small strip above other windows during a call.
    pub strip: bool,
    /// Say so after this many minutes of talking without a break.
    pub nudge_minutes: Option<u32>,
}

impl Default for CallSettings {
    fn default() -> Self {
        Self {
            apps: ["teams", "zoom", "webex", "slack", "discord", "signal", "skype", "element"]
                .map(String::from)
                .into(),
            preset: None,
            pause_music: false,
            no_pedals: true,
            strip: false,
            nudge_minutes: None,
        }
    }
}

impl CallSettings {
    pub fn is_call_app(&self, program: &str) -> bool {
        self.call_app(program).is_some()
    }

    /// The entry of [`Self::apps`] this program goes by.
    pub fn call_app(&self, program: &str) -> Option<&str> {
        let program = program.to_lowercase();
        let known = |app: &&String| !app.is_empty() && program.contains(&app.to_lowercase());
        self.apps.iter().find(known).map(String::as_str)
    }
}

/// Most pairs in [`Talk::lane`].
pub const LANE: usize = 240;

/// Who talked in a call.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Talk {
    pub you_secs: f64,
    pub them_secs: f64,
    /// Both at once. Also counted in the two above.
    pub both_secs: f64,
    pub longest_you_secs: f64,
    /// The call from start to end in up to [`LANE`] equal parts: percent of each part in which you
    /// and they talked.
    pub lane: Vec<[u8; 2]>,
}

impl Talk {
    /// Your part of the talking, from 0 to 1. `None` before anybody has said much.
    pub fn your_share(&self) -> Option<f64> {
        let all = self.you_secs + self.them_secs;
        (all >= 5.0).then(|| self.you_secs / all)
    }
}

/// Seconds in one step of a [`TalkLog`].
pub const SLOT: f64 = 0.1;
/// Slots of silence that end your turn.
const PAUSE: u64 = 30;
/// Slots of only them talking that end your turn. A short "yes" does not.
const THEIR_TURN: u32 = 15;

/// Adds up who talks, one [`SLOT`] at a time.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TalkLog {
    slots: u64,
    you: u64,
    them: u64,
    both: u64,
    longest: u64,
    /// Slots in each of `parts`.
    part: u64,
    parts: Vec<[u32; 2]>,
    /// First slot of your turn, and the one after your last word in it.
    turn: Option<[u64; 2]>,
    their_run: u32,
}

impl Default for TalkLog {
    fn default() -> Self {
        Self {
            slots: 0,
            you: 0,
            them: 0,
            both: 0,
            longest: 0,
            part: 10,
            parts: vec![],
            turn: None,
            their_run: 0,
        }
    }
}

impl TalkLog {
    pub fn add(&mut self, you: bool, them: bool) {
        if self.slots.is_multiple_of(self.part) {
            if self.parts.len() == LANE {
                self.part *= 2;
                self.parts = self.parts.chunks(2).map(|p| [p[0][0] + p[1][0], p[0][1] + p[1][1]]).collect();
            }
            self.parts.push([0; 2]);
        }
        let part = self.parts.last_mut().expect("a part was added");
        part[0] += u32::from(you);
        part[1] += u32::from(them);
        self.you += u64::from(you);
        self.them += u64::from(them);
        self.both += u64::from(you && them);
        self.slots += 1;
        if you {
            let start = self.turn.map_or(self.slots - 1, |t| t[0]);
            self.turn = Some([start, self.slots]);
            self.longest = self.longest.max(self.slots - start);
            self.their_run = 0;
        } else if let Some([_, end]) = self.turn {
            self.their_run += u32::from(them);
            if self.slots - end >= PAUSE || self.their_run >= THEIR_TURN {
                self.turn = None;
                self.their_run = 0;
            }
        }
    }

    pub fn secs(&self) -> f64 {
        self.slots as f64 * SLOT
    }

    /// How long you have been talking without a break. 0 when it is not your turn.
    pub fn turn_secs(&self) -> f64 {
        self.turn.map_or(0.0, |[start, end]| (end - start) as f64 * SLOT)
    }

    pub fn talk(&self) -> Talk {
        let secs = |slots: u64| slots as f64 * SLOT;
        let filled = |i: usize| (self.slots - i as u64 * self.part).min(self.part);
        Talk {
            you_secs: secs(self.you),
            them_secs: secs(self.them),
            both_secs: secs(self.both),
            longest_you_secs: secs(self.longest),
            lane: self
                .parts
                .iter()
                .enumerate()
                .map(|(i, part)| part.map(|n| (u64::from(n) * 100 / filled(i)) as u8))
                .collect(),
        }
    }
}

/// A call going on now.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Call {
    pub app: String,
    /// Its [`Listener::id`](crate::ipc::Listener::id). `None` while it does not use a microphone.
    pub listener: Option<u32>,
    pub started_unix: u64,
    pub secs: f64,
    pub talk: Talk,
    pub you_talking: bool,
    pub them_talking: bool,
    /// How long you have been talking without a break.
    pub your_turn_secs: f64,
    /// Peaks from 0.0 to 1.0.
    pub you_level: f32,
    pub them_level: f32,
    /// The sound is being kept for notes.
    pub notes: bool,
    /// How many moments of it are marked, and when the last one was.
    pub marks: usize,
    pub last_mark_unix: Option<u64>,
    /// Where they are, in seconds from the start of the call.
    pub mark_secs: Vec<f64>,
    /// When the notes began, in the same seconds.
    pub notes_from: Option<f64>,
    /// Notes of this call were stopped and kept: how long they are.
    pub kept_secs: Option<f64>,
    /// The call has used this microphone for a while although the XDM-100 is there. Empty when it has
    /// no name.
    pub other_mic: Option<String>,
}

/// A call that has ended.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PastCall {
    pub app: String,
    /// Given by the user. Empty until then.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    pub started_unix: u64,
    pub secs: f64,
    pub talk: Talk,
    /// The recording with its notes, when they were asked for.
    pub recording: Option<PathBuf>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_browser_is_not_a_call_until_it_is_added() {
        let mut settings = CallSettings::default();
        assert!(settings.is_call_app("Teams for Linux"));
        assert!(settings.is_call_app("ZOOM VoiceEngine"));
        assert!(!settings.is_call_app("Brave"));
        settings.apps.insert("Brave".into());
        assert!(settings.is_call_app("Brave"));
        settings.apps = ["".to_owned()].into();
        assert!(!settings.is_call_app("Brave"));
    }

    #[test]
    fn a_call_from_before_there_were_marks_has_none() {
        let call: Call = serde_json::from_str(r#"{"app":"Teams","started_unix":5,"notes":true}"#).unwrap();
        assert_eq!(call, Call { app: "Teams".into(), started_unix: 5, notes: true, ..Call::default() });
        assert_eq!((call.marks, call.last_mark_unix), (0, None));
    }

    #[test]
    fn a_call_from_an_older_service_says_nothing_of_another_mic() {
        let call: Call = serde_json::from_str(r#"{"app":"Teams","listener":7,"marks":2,"last_mark_unix":9}"#).unwrap();
        assert_eq!((call.listener, call.marks, call.other_mic), (Some(7), 2, None));
    }

    #[test]
    fn a_share_needs_some_talking() {
        let mut talk = Talk { you_secs: 3.0, them_secs: 1.0, ..Talk::default() };
        assert_eq!(talk.your_share(), None);
        talk.them_secs = 9.0;
        assert_eq!(talk.your_share(), Some(0.25));
    }

    fn log(turns: &[(u32, bool, bool)]) -> TalkLog {
        let mut log = TalkLog::default();
        for (slots, you, them) in turns {
            (0..*slots).for_each(|_| log.add(*you, *them));
        }
        log
    }

    #[test]
    fn a_long_call_keeps_its_shape_in_a_short_lane() {
        // You talk in the first half, they in the second, for two hours.
        let log = log(&[(36_000, true, false), (36_000, false, true)]);
        let talk = log.talk();
        assert_eq!(log.secs().round(), 7200.0);
        assert!(talk.lane.len() <= LANE && talk.lane.len() > LANE / 2);
        assert_eq!((talk.lane[0], *talk.lane.last().unwrap()), ([100, 0], [0, 100]));
        assert!((talk.you_secs - 3600.0).abs() < 0.01 && (talk.them_secs - 3600.0).abs() < 0.01);
        assert!((talk.longest_you_secs - 3600.0).abs() < 0.01);
    }

    #[test]
    fn a_turn_goes_on_through_a_breath_and_a_yes_but_not_through_an_answer() {
        assert_eq!(log(&[(100, true, false), (20, false, false), (100, true, false)]).turn_secs(), 22.0);
        assert_eq!(log(&[(100, true, false), (8, false, true), (100, true, false)]).turn_secs(), 20.8);
        assert_eq!(log(&[(100, true, false), (30, false, false)]).turn_secs(), 0.0);
        let answered = log(&[(100, true, false), (15, false, true), (50, true, false)]);
        assert_eq!((answered.turn_secs(), answered.talk().longest_you_secs), (5.0, 10.0));
    }

    #[test]
    fn talking_at_once_counts_for_both() {
        let talk = log(&[(50, true, false), (10, true, true), (40, false, true)]).talk();
        assert_eq!((talk.you_secs, talk.them_secs, talk.both_secs), (6.0, 5.0, 1.0));
    }
}
