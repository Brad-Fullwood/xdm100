//! Voice set-up: switch the modules in the mic off, listen, then put what fits the voice in use.
use super::Service;
use std::thread;
use xdm100_audio::tune::{Advice, Heard, advise};
use xdm100_core::{
    gain,
    settings::{self, Settings, Sound},
    studio::{Studio, Tune, TuneReport, TuneStep},
};

/// How it was before.
struct Before {
    settings: Settings,
    studio: Studio,
    /// Known once the new settings are worked out.
    gain_db: Option<f32>,
}

#[derive(Default)]
pub struct Setup {
    before: Option<Before>,
    listening: bool,
    /// A set-up that was stopped can still send its result.
    turn: u64,
}

pub struct Tuned {
    turn: u64,
    /// The gain from before, and the new settings.
    result: Result<(f32, Advice), String>,
}

fn work_out(heard: &Heard) -> Result<(f32, Advice), String> {
    let source = gain::source().map_err(|e| format!("{e:#}"))?.ok_or("The mic is not connected.")?;
    let advice = advise(heard, source.gain_db)?;
    gain::set(&source, advice.gain_db).map_err(|e| format!("{e:#}"))?;
    Ok((source.gain_db, advice))
}

impl Service {
    pub(super) fn tune(&mut self, step: TuneStep) {
        match step {
            TuneStep::Start => self.start_tune(),
            TuneStep::Close => {
                if self.setup.listening {
                    self.stop_tune(None);
                }
                self.setup.before = None;
                self.state.tune = None;
            }
            TuneStep::Undo => {
                self.state.tune = None;
                let Some(before) = self.setup.before.take() else { return };
                self.use_sound(before.settings, before.studio);
                if let Some(db) = before.gain_db {
                    thread::spawn(move || {
                        let result = gain::source().and_then(|s| s.map_or(Ok(()), |s| gain::set(&s, db)));
                        if let Err(e) = result {
                            eprintln!("set the gain back: {e:#}");
                        }
                    });
                }
            }
        }
    }

    fn start_tune(&mut self) {
        if self.setup.listening {
            return;
        }
        let problem = match (&self.state.mic, &self.audio) {
            (None, _) => Some("Connect the XDM-100 first."),
            (Some(mic), _) if mic.muted => Some("The mic is muted. Unmute it and start again."),
            (_, None) => Some("The audio engine is not running."),
            _ => None,
        };
        if let Some(problem) = problem {
            self.state.tune = Some(Tune::Failed(problem.into()));
            return;
        }
        let settings = self.state.settings.clone();
        self.setup.before = Some(Before { settings, studio: self.state.studio.clone(), gain_db: None });
        self.setup.listening = true;
        self.setup.turn += 1;
        // The voice is judged as the capsule hears it. This is not saved, so a restart brings the
        // settings back.
        let mut plain = self.state.settings.clone();
        plain.sound.enabled.clear();
        plain.sound.high_pass = Sound::default().high_pass;
        let old = std::mem::replace(&mut self.state.settings, plain);
        self.apply(Some(&old));
        if let Some(audio) = &self.audio {
            audio.tune(true);
        }
        self.state.tune = Some(Tune::Quiet { left: 3.0 });
    }

    /// End the listening and put the settings from before back.
    /// A call swaps the sound, and must find the real one and not the plain one used to listen.
    pub(super) fn tune_gives_way(&mut self, why: &str) {
        if self.setup.listening {
            self.stop_tune(Some(why.into()));
        }
    }

    fn stop_tune(&mut self, failed: Option<String>) {
        self.setup.listening = false;
        self.setup.turn += 1;
        if let Some(audio) = &self.audio {
            audio.tune(false);
        }
        if let Some(before) = self.setup.before.take() {
            let old = std::mem::replace(&mut self.state.settings, before.settings);
            self.apply(Some(&old));
        }
        self.state.tune = failed.map(Tune::Failed);
    }

    fn use_sound(&mut self, new: Settings, studio: Studio) {
        let old = std::mem::replace(&mut self.state.settings, new);
        self.apply(Some(&old));
        self.state.studio = studio;
        if let Some(audio) = &self.audio {
            audio.set_studio(self.state.studio.clone());
        }
        let saved = settings::save(&self.state.settings).and_then(|()| settings::save_studio(&self.state.studio));
        if let Err(e) = saved {
            self.request_error = Some(format!("{e:#}"));
        }
    }

    /// Follow the listening. True when clients should hear about a change.
    pub(super) fn follow_tune(&mut self, watched: bool) -> bool {
        if !self.setup.listening {
            return false;
        }
        while let Ok(tuned) = self.tuned_rx.try_recv() {
            if tuned.turn == self.setup.turn {
                self.finish_tune(tuned.result);
                return true;
            }
        }
        if !watched || self.mic.is_none() {
            let why = watched.then(|| "The mic was unplugged. Your settings are as they were.".into());
            self.stop_tune(why);
            return true;
        }
        let Some(audio) = &self.audio else { return false };
        let snap = audio.snapshot();
        if let Some(heard) = snap.heard {
            audio.tune(false);
            let (tx, turn) = (self.tuned_tx.clone(), self.setup.turn);
            thread::spawn(move || {
                let _ = tx.send(Tuned { turn, result: work_out(&heard) });
            });
            return false;
        }
        match snap.tune {
            Some(Tune::Failed(why)) => self.stop_tune(Some(why)),
            Some(now) if self.state.tune.as_ref() != Some(&now) => self.state.tune = Some(now),
            _ => return false,
        }
        true
    }

    fn finish_tune(&mut self, result: Result<(f32, Advice), String>) {
        let (gain_db, advice) = match result {
            Ok(result) => result,
            Err(why) => return self.stop_tune(Some(why)),
        };
        self.setup.listening = false;
        let Some(before) = &mut self.setup.before else { return };
        before.gain_db = Some(gain_db);
        let settings = Settings { sound: advice.sound, ..before.settings.clone() };
        self.use_sound(settings, advice.studio);
        self.state.tune = Some(Tune::Done(TuneReport { findings: advice.findings, can_undo: true }));
    }
}
