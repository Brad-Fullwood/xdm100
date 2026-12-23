//! One take of the voice through several sounds: make it, work the sounds out, and play them.
use super::{Service, tune::For};
use anyhow::{Context, Result, ensure};
use std::{
    path::PathBuf,
    sync::{Arc, mpsc::{Receiver, channel}},
    thread,
    time::SystemTime,
};
use xdm100_audio::compare::{self, Playing, Track};
use xdm100_core::{
    compare::{CompareState, Comparing, Contender, Take},
    recording,
};

/// Sounds are worked out this many at a time, so that the rest of the computer keeps going.
const AT_ONCE: usize = 3;

/// The last take stays, so that a sound made next week can be heard with the same words.
fn file() -> Result<PathBuf> {
    Ok(recording::data_dir()?.join("compare.f32"))
}

fn load() -> Result<Option<(Vec<f32>, u64)>> {
    let file = file()?;
    if !file.exists() {
        return Ok(None);
    }
    let at = file.metadata()?.modified()?.duration_since(SystemTime::UNIX_EPOCH)?.as_secs();
    let bytes = std::fs::read(&file).with_context(|| format!("read {}", file.display()))?;
    let sound = bytes.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect::<Vec<_>>();
    ensure!(sound.iter().all(|s| s.is_finite()), "{} is damaged", file.display());
    Ok((!sound.is_empty()).then_some((sound, at)))
}

fn save(sound: &[f32]) -> Result<()> {
    let file = file()?;
    std::fs::create_dir_all(file.parent().context("a folder for the take")?)?;
    let bytes: Vec<u8> = sound.iter().flat_map(|s| s.to_le_bytes()).collect();
    // A crash part way through leaves the old take whole.
    let part = file.with_extension("part");
    std::fs::write(&part, bytes)?;
    std::fs::rename(&part, &file).with_context(|| format!("write {}", file.display()))
}

struct Work {
    with: Contender,
    done: Receiver<Track>,
}

#[derive(Default)]
pub struct Compare {
    /// The folder has been looked at.
    looked: bool,
    take: Option<Arc<[f32]>>,
    tracks: Vec<(Contender, Track)>,
    work: Vec<Work>,
    wanted: Option<Comparing>,
}

impl Compare {
    fn track(&self, name: &str) -> Option<&Track> {
        let wanted = self.wanted.as_ref()?.sounds.iter().find(|s| s.name == name)?;
        self.tracks.iter().find(|(with, _)| same(with, wanted)).map(|(_, track)| track)
    }
}

/// The name of a sound does not change how it sounds.
fn same(a: &Contender, b: &Contender) -> bool {
    a.sound == b.sound && a.studio == b.studio
}

impl Service {
    fn show_take(&mut self, sound: Vec<f32>, at: u64) {
        let secs = sound.len() as f32 / xdm100_audio::dsp::SAMPLE_RATE;
        self.state.compare = CompareState {
            take: Some(Take { secs, at, heard: compare::look(&sound, &sound) }),
            ..CompareState::default()
        };
        self.compare.take = Some(sound.into());
        self.compare.tracks.clear();
        self.compare.work.clear();
    }

    pub(super) fn take(&mut self, on: bool) {
        let Some(audio) = &self.audio else {
            self.state.compare.failed = Some("The audio engine is not running.".into());
            return;
        };
        if !on {
            return audio.take(false);
        }
        audio.compare(None);
        self.state.compare.failed = None;
        match self.listen_plain(For::Take) {
            Ok(false) => {}
            Ok(true) => {
                if let Some(audio) = &self.audio {
                    audio.take(true);
                }
                self.state.compare.recording = Some(0.0);
            }
            Err(problem) => self.state.compare.failed = Some(problem.into()),
        }
    }

    /// Put the sound back. What was said until now is thrown away when there is a reason.
    pub(super) fn stop_take(&mut self, failed: Option<String>) {
        if let Some(audio) = &self.audio {
            audio.take(false);
        }
        self.listen_as_before();
        self.state.compare.recording = None;
        self.state.compare.failed = failed;
    }

    pub(super) fn compare_with(&mut self, wanted: Option<Comparing>) {
        if !self.compare.looked {
            self.compare.looked = true;
            match load() {
                Ok(Some((sound, at))) => self.show_take(sound, at),
                Ok(None) => {}
                Err(e) => self.state.compare.failed = Some(format!("{e:#}")),
            }
            self.broadcast(&super::Event::State(self.state.clone()), |_| true);
        }
        if wanted.is_none()
            && let Some(audio) = &self.audio
        {
            audio.compare(None);
        }
        self.compare.wanted = wanted.map(|mut wanted| {
            for sound in &mut wanted.sounds {
                sound.sound = std::mem::take(&mut sound.sound).complete();
                sound.studio = sound.studio.clone().complete();
            }
            wanted
        });
        self.play_wanted();
    }

    /// Tell the player what to play, when it has been worked out.
    fn play_wanted(&self) {
        let (Some(audio), Some(wanted)) = (&self.audio, &self.compare.wanted) else { return };
        if self.setup.listening.is_none()
            && let Some(track) = self.compare.track(&wanted.now)
        {
            audio.compare(Some(Playing {
                track: track.clone(),
                playing: wanted.playing,
                equal: wanted.equal,
                through: wanted.through,
            }));
        }
    }

    /// Follow the take and the work. True when clients should hear about a change.
    pub(super) fn follow_compare(&mut self, watched: bool) -> bool {
        let taken = self.setup.listening == Some(For::Take) && self.follow_take(watched);
        taken | self.follow_work()
    }

    fn follow_take(&mut self, watched: bool) -> bool {
        if !watched || self.mic.is_none() {
            self.stop_take(watched.then(|| "The mic was unplugged. Your sound is as it was.".into()));
            return true;
        }
        let Some(audio) = &self.audio else { return false };
        let snap = audio.snapshot();
        let Some(sound) = snap.taken else {
            let changed = snap.take.is_some() && snap.take != self.state.compare.recording;
            if changed {
                self.state.compare.recording = snap.take;
            }
            return changed;
        };
        self.stop_take(None);
        match compare::trim(&sound) {
            Ok(sound) => {
                let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default();
                let failed = save(sound).err().map(|e| format!("{e:#}"));
                self.show_take(sound.to_vec(), now.as_secs());
                self.state.compare.failed = failed;
            }
            Err(why) => self.state.compare.failed = Some(why.into()),
        }
        true
    }

    fn follow_work(&mut self) -> bool {
        let mut done = false;
        let compare = &mut self.compare;
        compare.work.retain(|work| match work.done.try_recv() {
            Ok(track) => {
                compare.tracks.push((work.with.clone(), track));
                done = true;
                false
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => true,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => false,
        });
        let (Some(take), Some(wanted)) = (&compare.take, &compare.wanted) else { return false };
        // Turning a dial leaves many sounds behind that nobody will ask for again.
        compare.tracks.retain(|(with, _)| wanted.sounds.iter().any(|s| same(s, with)));
        // The one that is listened to comes first.
        let mut sounds: Vec<&Contender> = wanted.sounds.iter().collect();
        sounds.sort_by_key(|s| s.name != wanted.now);
        for with in sounds {
            let known = compare.tracks.iter().map(|(w, _)| w).chain(compare.work.iter().map(|w| &w.with));
            if compare.work.len() >= AT_ONCE || known.into_iter().any(|w| same(w, with)) {
                continue;
            }
            let (tx, rx) = channel();
            let (take, sound, waited_for) = (take.clone(), with.clone(), with.name == wanted.now);
            thread::spawn(move || {
                if !waited_for {
                    xdm100_audio::priority::last();
                }
                let _ = tx.send(compare::through(&take, &sound));
            });
            compare.work.push(Work { with: with.clone(), done: rx });
        }
        let ready = wanted
            .sounds
            .iter()
            .filter_map(|s| Some((s.name.clone(), compare.track(&s.name)?.heard.clone())))
            .collect();
        let changed = self.state.compare.ready != ready;
        self.state.compare.ready = ready;
        if done {
            self.play_wanted();
        }
        changed
    }
}
