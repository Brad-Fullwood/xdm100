//! The sound from before a call, to go back to afterwards.
use serde::{Deserialize, Serialize};
use xdm100_core::{
    ipc::{Request, State},
    mixer::Voice,
    settings::{Preset, Sound},
    studio::Studio,
};

/// Each pair is what was set before the call, and what the call set. Kept in a file, so a restart
/// in a call does not lose it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Before {
    sound: Option<[Sound; 2]>,
    studio: Option<[Studio; 2]>,
    voice: Option<[Voice; 2]>,
}

fn change<T: PartialEq + Clone>(now: &T, new: T) -> Option<[T; 2]> {
    (*now != new).then(|| [now.clone(), new])
}

impl Before {
    pub fn new(state: &State, preset: Option<Preset>, no_pedals: bool) -> Self {
        let voice = &state.mixer.voice;
        let (sound, studio) = preset.map_or((None, None), |p| (Some(p.sound), p.studio));
        Self {
            sound: sound.and_then(|new| change(&state.settings.sound, new.complete())),
            studio: studio.and_then(|new| change(&state.studio, new.complete())),
            voice: (no_pedals && voice.is_active()).then(|| [voice.clone(), Voice::default()]),
        }
    }

    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// What to change for the call.
    pub fn begin(&self, state: &State) -> Vec<Request> {
        let [sound, studio, voice] = [true; 3];
        self.requests(state, 1, sound, studio, voice)
    }

    /// What to change back. What you changed yourself in the call stays.
    pub fn end(&self, state: &State) -> Vec<Request> {
        self.requests(
            state,
            0,
            self.sound.as_ref().is_some_and(|s| s[1] == state.settings.sound),
            self.studio.as_ref().is_some_and(|s| s[1] == state.studio),
            self.voice.as_ref().is_some_and(|v| v[1] == state.mixer.voice),
        )
    }

    fn requests(&self, state: &State, to: usize, sound: bool, studio: bool, voice: bool) -> Vec<Request> {
        let mut out = vec![];
        if let Some(pair) = self.sound.as_ref().filter(|_| sound) {
            let mut settings = state.settings.clone();
            settings.sound = pair[to].clone();
            out.push(Request::Set(settings));
        }
        if let Some(pair) = self.studio.as_ref().filter(|_| studio) {
            out.push(Request::SetStudio(pair[to].clone()));
        }
        if let Some(pair) = self.voice.as_ref().filter(|_| voice) {
            let mut mixer = state.mixer.clone();
            mixer.voice = pair[to].clone();
            out.push(Request::SetMixer(mixer));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use xdm100_core::{protocol::Effect, settings::HighPass};

    fn apply(state: &mut State, requests: Vec<Request>) {
        for request in requests {
            match request {
                Request::Set(new) => state.settings = new,
                Request::SetStudio(new) => state.studio = new,
                Request::SetMixer(new) => state.mixer = new,
                other => panic!("{other:?}"),
            }
        }
    }

    fn start() -> (State, Before) {
        let mut state = State::default();
        state.settings.sound = Sound::default().complete();
        state.mixer.voice.pitch = Some(-3.0);
        let mut preset = Preset { studio: Some(Studio::default()), ..Default::default() };
        preset.sound.high_pass = HighPass::High;
        preset.studio.as_mut().unwrap().on = !state.studio.on;
        let before = Before::new(&state, Some(preset), true);
        (state, before)
    }

    #[test]
    fn a_call_changes_the_sound_and_puts_it_back_after_a_restart_too() {
        let (mut state, before) = start();
        let old = state.clone();
        apply(&mut state, before.begin(&old));
        assert_eq!(state.settings.sound.high_pass, HighPass::High);
        assert!(!state.mixer.voice.is_active() && state.studio != old.studio);
        let saved = serde_json::to_string(&before).unwrap();
        let before: Before = serde_json::from_str(&saved).unwrap();
        let back = before.end(&state);
        apply(&mut state, back);
        assert_eq!(state, old);
    }

    #[test]
    fn what_you_change_in_the_call_stays() {
        let (mut state, before) = start();
        let old = state.clone();
        apply(&mut state, before.begin(&old));
        state.settings.sound.toggle(Effect::Gate);
        let mine = state.settings.sound.clone();
        let back = before.end(&state);
        apply(&mut state, back);
        assert_eq!(state.settings.sound, mine);
        assert_eq!((state.studio, state.mixer.voice), (old.studio, old.mixer.voice));
    }

    #[test]
    fn nothing_to_change_needs_nothing_kept() {
        let state = State::default();
        assert!(Before::new(&state, None, true).is_empty());
    }
}
