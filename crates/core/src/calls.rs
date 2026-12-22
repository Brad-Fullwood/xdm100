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
        let program = program.to_lowercase();
        self.apps.iter().any(|app| !app.is_empty() && program.contains(&app.to_lowercase()))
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

/// A call going on now.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Call {
    pub app: String,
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
}

/// A call that has ended.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PastCall {
    pub app: String,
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
    fn a_share_needs_some_talking() {
        let mut talk = Talk { you_secs: 3.0, them_secs: 1.0, ..Talk::default() };
        assert_eq!(talk.your_share(), None);
        talk.them_secs = 9.0;
        assert_eq!(talk.your_share(), Some(0.25));
    }
}
