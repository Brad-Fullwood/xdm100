//! Everyone hears another sound for a while: the plain mic, or the one from before a set-up. The files keep the user's
//! own, so that a window that dies meanwhile leaves nothing behind.
use super::Service;
use xdm100_core::settings::{self, Preset, Settings, Sound};

/// New settings from a client: what the mic gets now, and what is saved.
#[derive(Debug, PartialEq)]
struct Split {
    now: Settings,
    saved: Settings,
}

/// The sound in `new` may be the one that is only `heard` for now, and then something beside the sound was changed.
fn split(new: Settings, heard: &Sound, own: &Sound, sound_waits: bool) -> Split {
    let meant = if new.sound == *heard { own } else { &new.sound };
    let saved = Settings { sound: meant.clone(), ..new.clone() };
    let now = if sound_waits { Settings { sound: heard.clone(), ..new } } else { new };
    Split { now, saved }
}

impl Service {
    pub(super) fn try_sound(&mut self, other: Option<Preset>) {
        match other {
            // The mic has to stay plain while it is listened to.
            Some(_) if self.setup.listening.is_some() => {}
            Some(other) => {
                let now = Preset { sound: self.state.settings.sound.clone(), studio: Some(self.state.studio.clone()) };
                self.state.own.get_or_insert(now);
                self.hear(other);
            }
            None => {
                if let Some(own) = self.state.own.take() {
                    self.hear(own);
                }
            }
        }
    }

    fn hear(&mut self, sound: Preset) {
        let settings = Settings { sound: sound.sound.complete(), ..self.state.settings.clone() };
        let old = std::mem::replace(&mut self.state.settings, settings);
        self.apply(Some(&old));
        if let Some(studio) = sound.studio {
            self.state.studio = studio.complete();
            if let Some(audio) = &self.audio {
                audio.set_studio(self.state.studio.clone());
            }
        }
    }

    /// New settings from a client.
    pub(super) fn set(&mut self, new: Settings) {
        let heard = &self.state.settings.sound;
        let Split { now, saved } = if let Some(before) = self.setup.waiting() {
            // The mic is plain while it is listened to, and a new sound counts afterwards.
            let split = split(new, heard, &before.sound, true);
            *before = split.saved.clone();
            split
        } else if let Some(own) = self.state.own.as_ref().filter(|_| new.sound == *heard) {
            split(new, heard, &own.sound, false)
        } else {
            self.try_sound(None);
            Split { now: new.clone(), saved: new }
        };
        let old = std::mem::replace(&mut self.state.settings, now);
        self.apply(Some(&old));
        if let Err(e) = settings::save(&saved) {
            self.request_error = Some(format!("{e:#}"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use xdm100_core::protocol::Effect;

    fn settings(effect: Option<Effect>, level: f64) -> Settings {
        let mut settings = Settings::default().complete();
        settings.sound.enabled = effect.into_iter().collect();
        settings.monitor_level = level;
        settings
    }

    #[test]
    fn a_sound_that_is_only_heard_for_now_is_never_saved() {
        let (own, plain) = (settings(Some(Effect::Gate), 1.0), settings(None, 1.0));
        // The level of the headphones is changed while everyone hears the plain mic.
        let wanted = settings(None, 0.5);
        for waits in [false, true] {
            let found = split(wanted.clone(), &plain.sound, &own.sound, waits);
            assert_eq!(found, Split { now: wanted.clone(), saved: settings(Some(Effect::Gate), 0.5) });
        }
        // A new sound during a take is saved, and heard when the take has ended.
        let new = settings(Some(Effect::Compressor), 1.0);
        let found = split(new.clone(), &plain.sound, &own.sound, true);
        assert_eq!(found, Split { now: plain, saved: new });
    }
}
