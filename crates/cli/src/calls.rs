//! Knows when a call is on and who talks in it. One thread owns the call. It hears of programs from
//! PipeWire, and tells the service what happens.
mod before;
mod find;
mod hear;
mod other;

use crate::desktop::{self, Ask};
use anyhow::{Context, Result};
pub use before::Before;
use find::{Found, data_folder, find};
use hear::{Ear, Echo, FRAMES, SILENCE, Slot, Unhold, follow};
use other::OtherMic;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
    sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use xdm100_audio::{
    programs::{self, Programs},
    recorder::{Recorder, default_recording_name},
};
use xdm100_core::{
    calls::{Call, CallSettings, PastCall, SLOT, Talk, TalkLog},
    ipc::{CallActivity, Event},
    mixer::Tracks,
    recording::data_dir,
    settings,
};

const SLOT_TIME: Duration = Duration::from_millis((SLOT * 1000.0) as u64);
/// A program that has recorded for this long is in a call. Setup pages open the mic for a moment.
const START: Duration = Duration::from_secs(3);
/// A call goes on when its program records again within this time.
const PAUSE: Duration = Duration::from_secs(6);
/// The same, for a program that waits for a microphone or after a restart of the service.
const LONG_PAUSE: Duration = Duration::from_secs(30);
/// A call that was last saved longer ago than this is over. The service is back within seconds after a fault, and a
/// call is saved every 5 seconds, so only a computer that was switched off in a call comes here.
const STALE: Duration = Duration::from_secs(120);
/// Shorter calls are not worth a place in the history.
const SHORTEST: f64 = 60.0;
const SHOWN: usize = 200;

/// Your mic is off: at its knob, or in the mixer.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Muted {
    pub knob: bool,
    pub mixer: bool,
}

pub enum Do {
    Settings(CallSettings),
    Muted(Muted),
    /// The XDM-100 is connected, or its connection was lost.
    Mic(bool),
    Notes(bool),
    /// Stop the notes and keep them.
    KeepNotes,
    Mark,
    /// Show a notification.
    Tell { title: String, text: String },
    List,
    /// Kept notes can leave the Library or be restored from desktop Trash during a call.
    LibraryChanged,
    Clear,
    /// The past call that started then.
    Forget(u64),
    /// Name the past call that started then.
    Name(u64, String),
    Programs(Programs),
    /// Music players waiting for the end.
    Paused(Vec<String>),
}

pub enum News {
    Activity(CallActivity),
    /// `often` comes ten times a second.
    Tell { event: Box<Event>, often: bool },
    Started,
    Ended,
    /// The recording being made for notes.
    Recording(Option<PathBuf>),
    Error(String),
}

pub fn start(settings: CallSettings) -> Result<(Sender<Do>, Receiver<News>)> {
    let (tx, rx) = channel();
    let (news, told) = channel();
    let (seen, programs) = channel();
    programs::follow(seen)?;
    let desktop = desktop::start({
        let tx = tx.clone();
        move |paused| drop(tx.send(Do::Paused(paused)))
    })?;
    thread::spawn({
        let tx = tx.clone();
        move || {
            for snapshot in programs {
                if tx.send(Do::Programs(snapshot)).is_err() {
                    return;
                }
            }
            // Losing the watcher thread must invalidate its last good snapshot.
            let _ = tx.send(Do::Programs(Programs::default()));
        }
    });
    thread::Builder::new()
        .name("xdm100-calls".into())
        .spawn(move || Calls::new(settings, news, desktop).run(&rx))
        .context("start a thread")?;
    Ok((tx, told))
}

/// The call on disk, for the service to go on with after a restart.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    app: String,
    started_unix: u64,
    saved_unix: u64,
    log: TalkLog,
    /// How loud you and they are, in dB.
    usual: [Option<f32>; 2],
    paused: Vec<String>,
    notes: Option<PathBuf>,
    /// Notes that were stopped and kept, and how long they are. Not in `notes`, which a restart goes on recording.
    kept: Option<(PathBuf, f64)>,
    /// The user knows that it uses another microphone.
    told_other_mic: bool,
}

struct Live {
    saved: Saved,
    kept_available: bool,
    found: Option<Found>,
    /// Since when it does not record, and what was heard since. That counts if it goes on.
    lost: Option<Instant>,
    meanwhile: Vec<[bool; 2]>,
    since: Instant,
    /// It has gone on long enough to be a call.
    is_call: bool,
    next_slot: Instant,
    slots: u64,
    you: Option<Ear>,
    them: Vec<Ear>,
    retry: Instant,
    unhold: [Unhold; 2],
    echo: Echo,
    recorder: Option<Recorder>,
    nudged: bool,
    other: OtherMic,
    /// The call has heard the XDM-100, and was not seen on another microphone since.
    on_ours: bool,
    /// The user was told that the XDM-100 is gone.
    told_gone: bool,
    now: [Slot; 2],
    /// Taken up after a restart, and its program not seen since.
    restarted: bool,
}

impl Live {
    fn new(saved: Saved) -> Self {
        let now = Instant::now();
        Self {
            echo: Echo::new(saved.usual[0]),
            kept_available: Self::has_kept_notes(&saved),
            saved,
            found: None,
            lost: None,
            meanwhile: vec![],
            since: now,
            is_call: false,
            next_slot: now + SLOT_TIME,
            slots: 0,
            you: None,
            them: vec![],
            retry: now,
            unhold: Default::default(),
            recorder: None,
            nudged: false,
            other: OtherMic::default(),
            on_ours: false,
            told_gone: false,
            now: [SILENCE; 2],
            restarted: false,
        }
    }

    fn has_kept_notes(saved: &Saved) -> bool {
        saved.kept.as_ref().is_some_and(|(dir, _)| dir.join("recording.json").is_file())
    }

    fn resume_notes(&mut self, missed: usize) -> Result<Option<PathBuf>> {
        let Some(dir) = self.saved.notes.take() else { return Ok(None) };
        let mut recorder = Recorder::new();
        recorder.voices = true;
        let mut previous = None;
        let resumed = recorder.resume_with_duration(&dir, |secs| previous = Some(secs))
            .and_then(|()| recorder.restart_gap(missed * FRAMES));
        if let Err(e) = resumed {
            if let Some(secs) = previous {
                self.saved.kept = Some((dir, secs));
                self.kept_available = Self::has_kept_notes(&self.saved);
            }
            return Err(e);
        }
        self.saved.notes = Some(dir.clone());
        self.recorder = Some(recorder);
        Ok(Some(dir))
    }

    fn is_over(&self) -> bool {
        let pause = if self.found.is_some() || self.restarted { LONG_PAUSE } else { PAUSE };
        self.lost.is_some_and(|since| !self.is_call || since.elapsed() >= pause)
    }

    fn event(&self) -> Event {
        let [you, them] = self.now;
        let started = self.saved.started_unix;
        let (notes_from, mark_secs) = self.recorder.as_ref().and_then(Recorder::marked).map_or((None, vec![]), |(from, marks)| {
            let from = from.saturating_sub(started) as f64;
            (Some(from), marks.into_iter().map(|at| from + at).collect())
        });
        let (marks, last_mark_unix) = self.recorder.as_ref().map_or((0, None), Recorder::marks);
        Event::Call(Some(Call {
            app: title(&self.saved.app),
            listener: self.found.as_ref().map(|f| f.stream),
            started_unix: self.saved.started_unix,
            secs: self.saved.log.secs(),
            talk: self.saved.log.talk(),
            you_talking: you.talking,
            them_talking: them.talking,
            your_turn_secs: self.saved.log.turn_secs(),
            you_level: you.peak.min(1.0),
            them_level: them.peak.min(1.0),
            notes: self.recorder.is_some(),
            marks,
            last_mark_unix,
            mark_secs,
            notes_from,
            kept_secs: self.saved.kept.as_ref().filter(|_| self.kept_available).map(|(_, secs)| *secs),
            other_mic: self.other.name(),
        }))
    }

    /// Listen to what the program is linked to now.
    fn listen(&mut self) {
        let Some(found) = &self.found else {
            self.you = None;
            self.them.clear();
            return;
        };
        self.you.take_if(|ear| ear.ended() || Some(&ear.target) != found.mic.as_ref());
        self.them.retain(|ear| !ear.ended() && found.playback.contains(&ear.target));
        if Instant::now() < self.retry {
            return;
        }
        let mut open = |target: &str, channels| {
            Ear::open(target, channels)
                .inspect_err(|e| {
                    eprintln!("listen to a call: {e:#}");
                    self.retry = Instant::now() + Duration::from_secs(1);
                })
                .ok()
        };
        if self.you.is_none()
            && let Some(mic) = &found.mic
        {
            self.you = open(mic, 1);
        }
        for playback in &found.playback {
            if !self.them.iter().any(|ear| ear.target == *playback) {
                self.them.extend(open(playback, 2));
            }
        }
    }

    fn slot(&mut self, muted: Muted) {
        let keep = self.recorder.is_some();
        let silent = || (SILENCE, vec![]);
        let is_muted = self.found.as_ref().is_some_and(|f| f.xdm100 && (muted.knob || f.mixed && muted.mixer));
        let (you, mut your_sound) = self.you.as_ref().map_or_else(silent, |ear| ear.slot(keep));
        let you = if is_muted { SILENCE } else { you };
        if is_muted {
            your_sound.clear();
        }
        let (mut them, mut their_sound) = (SILENCE, vec![]);
        for ear in &self.them {
            let (slot, sound) = ear.slot(keep);
            them = them.with(slot);
            add(&mut their_sound, &sound, 1.0);
        }
        self.slots += 1;
        if let Some(recorder) = &mut self.recorder && your_sound.is_empty() && their_sound.is_empty() {
            recorder.push_padding(FRAMES);
        } else if let Some(recorder) = &mut self.recorder {
            let gain = match self.saved.usual {
                [Some(you), Some(them)] => 10f32.powf((them - you) / 20.0).clamp(1.0, 16.0),
                _ => 1.0,
            };
            let mut tracks = [vec![0.0; FRAMES], vec![0.0; FRAMES]];
            add(&mut tracks[0], &your_sound, gain);
            add(&mut tracks[1], &their_sound, 1.0);
            write(recorder, &tracks);
        }
        let (Some(you), Some(them)) = (self.unhold[0].add(you), self.unhold[1].add(them)) else { return };
        let is_you = self.echo.is_you(you, them.talking);
        self.now = [Slot { talking: is_you, ..you }, them];
        self.saved.usual[0] = self.echo.usual;
        if them.talking {
            self.saved.usual[1] = Some(follow(self.saved.usual[1], them.level));
        }
        self.meanwhile.push([is_you, them.talking]);
        if self.lost.is_none() {
            self.meanwhile.drain(..).for_each(|[you, them]| self.saved.log.add(you, them));
        }
    }
}

/// The call from before a restart, and how many slots of silence stand for the time away. An old one gets none:
/// it ended at some time nobody knows.
fn taken_up(saved: Saved, away: Duration) -> (Live, usize) {
    let mut live = Live::new(saved);
    live.is_call = true;
    live.lost = Some(Instant::now());
    live.restarted = true;
    let missed = if away > STALE { 0 } else { (away.min(LONG_PAUSE).as_secs_f64() / SLOT) as usize };
    live.meanwhile = vec![[false; 2]; missed];
    (live, missed)
}

fn add(to: &mut Vec<f32>, sound: &[f32], gain: f32) {
    if to.len() < sound.len() {
        to.resize(sound.len(), 0.0);
    }
    to.iter_mut().zip(sound).for_each(|(a, b)| *a += b * gain);
}

fn write(recorder: &mut Recorder, tracks: &[Vec<f32>; 2]) {
    let stereo = |sound: &[f32]| sound.iter().map(|s| [*s; 2]).collect::<Vec<_>>();
    // Half of each, so that both at once fit. The finished mix is levelled.
    let mix: Vec<f32> = tracks[0].iter().zip(&tracks[1]).map(|(a, b)| (a + b) / 2.0).collect();
    recorder.push_track("you", &stereo(&tracks[0]));
    recorder.push_track("them", &stereo(&tracks[1]));
    recorder.push_mix(&stereo(&mix));
}

struct Calls {
    settings: CallSettings,
    muted: Muted,
    programs: Programs,
    live: Option<Live>,
    news: Sender<News>,
    desktop: Sender<Ask>,
    /// Your level from the last call.
    usual: Option<f32>,
}

impl Calls {
    fn new(settings: CallSettings, news: Sender<News>, desktop: Sender<Ask>) -> Self {
        Self {
            settings,
            muted: Muted::default(),
            programs: Programs::default(),
            live: None,
            news,
            desktop,
            usual: None,
        }
    }

    fn activity(&self) -> CallActivity {
        match &self.live {
            Some(live) if live.is_call => CallActivity::Active,
            Some(_) => CallActivity::Pending,
            None if self.programs.checked => CallActivity::Idle,
            None => CallActivity::Unavailable,
        }
    }

    fn run(mut self, todo: &Receiver<Do>) {
        self.go_on();
        let mut last = CallActivity::Unavailable;
        loop {
            let activity = self.activity();
            if activity != last {
                self.tell(News::Activity(activity));
                last = activity;
            }
            let wait = self.live.as_ref().map_or(Duration::from_secs(3600), |live| {
                live.next_slot.saturating_duration_since(Instant::now())
            });
            match todo.recv_timeout(wait) {
                Ok(what) => self.handle(what),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            self.pass_time();
        }
    }

    /// Take up the call that a restart cut off.
    fn go_on(&mut self) {
        let saved = file("call.json").and_then(|f| settings::read::<Saved>(&f)).unwrap_or_else(|e| {
            eprintln!("read the call from before: {e:#}");
            None
        });
        let Some(saved) = saved else { return self.tell(News::Ended) };
        let _ = self.desktop.send(Ask::Paused(saved.paused.clone()));
        let away = Duration::from_secs(now_unix().saturating_sub(saved.saved_unix));
        let (mut live, missed) = taken_up(saved, away);
        match live.resume_notes(missed) {
            Ok(Some(dir)) => self.tell(News::Recording(Some(dir))),
            Ok(None) => {}
            Err(e) => self.tell(News::Error(format!("The notes of this call stopped: {e:#}"))),
        }
        self.live = Some(live);
        if away > STALE {
            // Stored with the length it had, and its notes get their length. The call that is on now starts as a new one.
            self.end();
        }
    }

    fn tell(&self, news: News) {
        let _ = self.news.send(news);
    }

    fn handle(&mut self, what: Do) {
        match what {
            Do::Settings(settings) => {
                self.settings = settings;
                self.look();
            }
            Do::Programs(programs) => {
                self.programs = programs;
                self.look();
            }
            Do::Muted(muted) => self.muted = muted,
            Do::Tell { title, text } => {
                let _ = self.desktop.send(Ask::Notify { title, text });
            }
            Do::Mic(there) => self.tell_of_connection(there),
            Do::Paused(players) => {
                if let Some(live) = self.live.as_mut().filter(|l| l.is_call) {
                    live.saved.paused = players;
                    self.save();
                }
            }
            Do::Notes(on) => {
                if let Err(e) = self.notes(on) {
                    self.tell(News::Error(format!("{e:#}")));
                }
                self.tell_call();
            }
            Do::KeepNotes => {
                if let Err(e) = self.keep_notes() {
                    self.tell(News::Error(format!("{e:#}")));
                }
                self.tell_call();
            }
            Do::Mark => {
                if let Err(e) = self.mark() {
                    self.tell(News::Error(format!("{e:#}")));
                }
                self.tell_call();
            }
            Do::List => {
                self.tell_call();
                self.tell_past();
            }
            Do::LibraryChanged => {
                if let Some(live) = &mut self.live {
                    // Keep the saved path for history and restoration, without polling disk on every meter tick.
                    let available = Live::has_kept_notes(&live.saved);
                    if available != live.kept_available {
                        live.kept_available = available;
                        self.tell_call();
                    }
                }
            }
            Do::Clear => {
                if let Err(e) = clear() {
                    self.tell(News::Error(format!("{e:#}")));
                }
                self.tell_past();
            }
            Do::Forget(started) => {
                if let Err(e) = change(|text| without(text, started)) {
                    self.tell(News::Error(format!("{e:#}")));
                }
                self.tell_past();
            }
            Do::Name(started, name) => {
                if let Err(e) = change(|text| named(text, started, name.trim())) {
                    self.tell(News::Error(format!("{e:#}")));
                }
                self.tell_past();
            }
        }
    }

    /// See whether a call starts, changes or stops.
    fn look(&mut self) {
        let app = self.live.as_ref().map(|l| l.saved.app.as_str());
        let found = find(&self.programs, &self.settings, app, data_folder);
        let Some(live) = &mut self.live else {
            if let Some(found) = found.filter(|f| f.recording) {
                let saved = Saved {
                    app: found.app.clone(),
                    started_unix: now_unix(),
                    usual: [self.usual, None],
                    ..Default::default()
                };
                let mut live = Live::new(saved);
                live.on_ours = found.xdm100;
                live.found = Some(found);
                live.listen();
                self.live = Some(live);
            }
            return;
        };
        if found.as_ref().is_some_and(|f| f.recording) {
            live.lost = None;
            live.restarted = false;
        } else {
            live.lost.get_or_insert(Instant::now());
        }
        if let Some(found) = &found {
            live.on_ours = found.xdm100 || (live.on_ours && found.other_mic.is_none());
        }
        live.found = found;
        live.listen();
    }

    fn pass_time(&mut self) {
        loop {
            let Some(live) = &mut self.live else { return };
            let now = Instant::now();
            if live.is_over() {
                self.end();
                // Another program may be in a call too.
                self.look();
                continue;
            }
            if live.next_slot > now {
                return;
            }
            live.next_slot += SLOT_TIME;
            live.slot(self.muted);
            let (slots, second) = (live.slots, live.slots.is_multiple_of(10));
            if second {
                live.listen();
                if live.recorder.as_ref().is_some_and(Recorder::is_full)
                    && let Err(e) = self.next_notes()
                {
                    self.tell(News::Error(format!("The notes of this call stopped: {e:#}")));
                }
            }
            let Some(live) = &mut self.live else { return };
            if !live.is_call && now - live.since >= START {
                live.is_call = true;
                self.begin();
            }
            if self.live.as_ref().is_some_and(|l| l.is_call) {
                self.nudge();
                self.warn_of_other_mic(now);
                let event = self.live.as_ref().expect("a call").event();
                self.tell(News::Tell { event: Box::new(event), often: !second });
                if slots.is_multiple_of(50) {
                    self.save();
                }
            }
        }
    }

    fn begin(&mut self) {
        // Before the sound changes, so that a restart knows there is something to put back.
        self.save();
        self.tell(News::Started);
        let Some(live) = &self.live else { return };
        println!("{} call started", title(&live.saved.app));
        if self.settings.pause_music {
            let settings = self.settings.clone();
            let _ = self.desktop.send(Ask::Pause {
                pids: live.found.as_ref().map_or(vec![], |f| f.pids.clone()),
                is_call: Box::new(move |player| settings.is_call_app(player)),
            });
        }
    }

    fn end(&mut self) {
        let Some(mut live) = self.live.take() else { return };
        self.usual = live.saved.usual[0].or(self.usual);
        if !live.is_call {
            return;
        }
        let _ = self.desktop.send(Ask::Resume);
        let recorded = live.recorder.as_mut().map(|r| r.stop(true));
        let recording = match recorded {
            Some(Ok(entry)) => entry.map(|e| e.dir),
            // What was saved of them is still there, so the call keeps its link to them.
            Some(Err(e)) => {
                self.tell(News::Error(format!("The notes of this call: {e:#}")));
                live.saved.notes.clone().filter(|dir| dir.join("recording.json").exists())
            }
            None => None,
        };
        // Notes that were started again after a part was kept: the call opens the later ones.
        let recording = recording.or_else(|| live.saved.kept.take().map(|(dir, _)| dir));
        let secs = live.saved.log.secs();
        println!("{} call ended after {:.0} min", title(&live.saved.app), secs / 60.0);
        if secs >= SHORTEST {
            let past = PastCall {
                app: title(&live.saved.app),
                name: String::new(),
                started_unix: live.saved.started_unix,
                secs,
                talk: live.saved.log.talk(),
                recording,
            };
            if let Err(e) = remember(&past) {
                self.tell(News::Error(format!("{e:#}")));
            }
        }
        if let Err(e) = file("call.json").and_then(remove) {
            eprintln!("{e:#}");
        }
        self.tell(News::Recording(None));
        self.tell(News::Ended);
        self.tell_call();
        self.tell_past();
    }

    fn notes(&mut self, on: bool) -> Result<()> {
        let live = self.live.as_mut().filter(|l| l.is_call).context("There is no call to take notes of.")?;
        if on && live.recorder.is_none() {
            let mut recorder = Recorder::new();
            recorder.voices = true;
            let name = format!("{} call, {}", title(&live.saved.app), default_recording_name(now_unix()));
            recorder.start(Tracks::Multi, Some(name), &["you".into(), "them".into()])?;
            live.saved.notes = recorder.dir().map(Into::into);
            live.recorder = Some(recorder);
        } else if !on && let Some(mut recorder) = live.recorder.take() {
            live.saved.notes = None;
            recorder.discard()?;
        }
        let dir = live.saved.notes.clone();
        self.save();
        self.tell(News::Recording(dir));
        Ok(())
    }

    /// The call goes on without them. They are linked to it when it ends.
    fn keep_notes(&mut self) -> Result<()> {
        let live = self.live.as_mut().filter(|l| l.recorder.is_some()).context("There are no notes to stop.")?;
        let Some(mut recorder) = live.recorder.take() else { return Ok(()) };
        let dir = live.saved.notes.take();
        let stopped = recorder.stop(true);
        live.saved.kept = match &stopped {
            Ok(entry) => entry.as_ref().map(|e| (e.dir.clone(), e.duration_secs)).or(live.saved.kept.take()),
            // What was saved of them is still there.
            Err(_) => dir.filter(|dir| dir.join("recording.json").exists()).map(|dir| (dir, 0.0)),
        };
        live.kept_available = Live::has_kept_notes(&live.saved);
        self.save();
        self.tell(News::Recording(None));
        stopped.map(drop)
    }

    /// Eight hours of notes fill a file. The call then keeps the link to the last of them.
    fn next_notes(&mut self) -> Result<()> {
        let Some(live) = &mut self.live else { return Ok(()) };
        let Some(recorder) = &mut live.recorder else { return Ok(()) };
        let next = recorder.next_part(true, true);
        live.saved.notes = recorder.dir().map(Into::into);
        live.recorder.take_if(|_| next.is_err());
        let dir = live.saved.notes.clone();
        self.save();
        self.tell(News::Recording(dir));
        next
    }

    fn mark(&mut self) -> Result<()> {
        let recorder = self.live.as_mut().and_then(|l| l.recorder.as_mut());
        recorder.context("Nothing was marked, because no notes are being taken. Press Take notes in a call first.")?.mark()
    }

    /// Once in each long turn.
    fn nudge(&mut self) {
        let Some(live) = &mut self.live else { return };
        let turn = live.saved.log.turn_secs();
        live.nudged &= turn > 0.0;
        let Some(minutes) = self.settings.nudge_minutes.filter(|m| *m > 0) else { return };
        if !live.nudged && turn >= f64::from(minutes) * 60.0 {
            live.nudged = true;
            let minutes = if minutes == 1 { "a minute".into() } else { format!("{minutes} minutes") };
            let _ = self.desktop.send(Ask::Notify {
                title: format!("You have talked for {minutes}"),
                text: "A pause or a question gives the others a turn.".into(),
            });
        }
    }

    /// A call goes quiet without a word when the cable comes loose, and the window of this app may be closed.
    fn tell_of_connection(&mut self, there: bool) {
        let Some(live) = self.live.as_mut().filter(|l| l.is_call && l.on_ours && l.told_gone == there) else { return };
        live.told_gone = !there;
        let app = title(&live.saved.app);
        let (title, text) = if there {
            ("The XDM-100 is back".into(), format!("Say something in {app} to check that they hear you."))
        } else {
            ("The XDM-100 lost its connection".into(), format!("{app} may hear nothing, or another microphone. Check the USB cable."))
        };
        let _ = self.desktop.send(Ask::Notify { title, text });
    }

    /// Once in each call.
    fn warn_of_other_mic(&mut self, now: Instant) {
        let Some(live) = &mut self.live else { return };
        live.other.look(live.found.as_ref().and_then(|f| f.other_mic.as_deref()), now);
        if let Some(mic) = live.other.name()
            && !live.saved.told_other_mic
        {
            live.saved.told_other_mic = true;
            let _ = self.desktop.send(other::notice(&title(&live.saved.app), &mic));
        }
    }

    fn save(&mut self) {
        let Some(live) = &mut self.live else { return };
        live.saved.saved_unix = now_unix();
        if let Err(e) = file("call.json").and_then(|f| settings::write(&f, &live.saved)) {
            eprintln!("save the call: {e:#}");
        }
    }

    fn tell_call(&self) {
        let event = self.live.as_ref().filter(|l| l.is_call).map_or(Event::Call(None), Live::event);
        self.tell(News::Tell { event: Box::new(event), often: false });
    }

    fn tell_past(&self) {
        let event = match past() {
            Ok(past) => Event::PastCalls(past),
            Err(e) => Event::CallHistoryError(format!("{e:#}")),
        };
        self.tell(News::Tell { event: Box::new(event), often: false });
    }
}

fn now_unix() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

/// "teams" to "Teams".
fn title(app: &str) -> String {
    let mut chars = app.chars();
    chars.next().map_or(String::new(), |first| first.to_uppercase().chain(chars).collect())
}

fn file(name: &str) -> Result<PathBuf> {
    Ok(data_dir()?.join(name))
}

fn remove(path: PathBuf) -> Result<()> {
    match fs::remove_file(&path) {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(e).with_context(|| format!("delete {}", path.display())),
        _ => Ok(()),
    }
}

/// Add a call to the history: one line of JSON.
fn remember(call: &PastCall) -> Result<()> {
    fs::create_dir_all(data_dir()?)?;
    remember_in(&file("calls.jsonl")?, call)
}

fn remember_in(path: &Path, call: &PastCall) -> Result<()> {
    // A crash can cut the last line off. This call must not be joined to it, or both are lost.
    let cut_off = fs::read(path).is_ok_and(|old| old.last().is_some_and(|b| *b != b'\n'));
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .with_context(|| format!("write {}", path.display()))?;
    let line = serde_json::to_string(call)? + "\n";
    file.write_all((if cut_off { "\n".to_owned() + &line } else { line }).as_bytes())?;
    Ok(())
}

fn past() -> Result<Vec<PastCall>> {
    let path = file("calls.jsonl")?;
    match fs::read_to_string(&path) {
        // A line cut off by a crash is left out.
        Ok(text) => Ok(text.lines().rev().filter_map(|l| serde_json::from_str(l).ok()).take(SHOWN).collect()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(vec![]),
        Err(e) => Err(e).with_context(|| format!("read {}", path.display())),
    }
}

/// Everything but the call that started then. Lines that cannot be read stay as they are.
fn without(text: &str, started: u64) -> String {
    let stays = |line: &&str| serde_json::from_str::<PastCall>(line).map_or(true, |call| call.started_unix != started);
    text.lines().filter(stays).flat_map(|line| [line, "\n"]).collect()
}

/// The same calls, with this name for the one that started then.
fn named(text: &str, started: u64, name: &str) -> String {
    let line = |line: &str| match serde_json::from_str::<PastCall>(line) {
        Ok(call) if call.started_unix == started => {
            serde_json::to_string(&PastCall { name: name.to_owned(), ..call }).unwrap_or_else(|_| line.to_owned())
        }
        _ => line.to_owned(),
    };
    text.lines().flat_map(|old| [line(old), "\n".to_owned()]).collect()
}

fn change(edit: impl FnOnce(&str) -> String) -> Result<()> {
    let path = file("calls.jsonl")?;
    let text = fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
    // Written beside it first, so that a crash leaves one of the two whole.
    let part = path.with_extension("part");
    fs::write(&part, edit(&text)).with_context(|| format!("write {}", part.display()))?;
    fs::rename(&part, &path).with_context(|| format!("write {}", path.display()))
}

fn clear() -> Result<()> {
    file("calls.jsonl").and_then(remove)
}

/// One line for the terminal.
pub fn describe(app: &str, started_unix: u64, secs: f64, talk: &Talk) -> String {
    let time = |secs: f64| {
        let secs = secs.round() as u64;
        format!("{}:{:02}", secs / 60, secs % 60)
    };
    let share = talk.your_share().map_or("not much said".into(), |s| format!("{:.0}% you", s * 100.0));
    format!(
        "{}  {app}  {} long, {share}, you {}, them {}, both {}, longest turn {}",
        default_recording_name(started_unix),
        time(secs),
        time(talk.you_secs),
        time(talk.them_secs),
        time(talk.both_secs),
        time(talk.longest_you_secs),
    )
}

/// The sound from before the call going on now.
pub fn load_before() -> Result<Option<Before>> {
    settings::read(&file("before-call.json")?)
}

pub fn save_before(before: &Before) -> Result<()> {
    settings::write(&file("before-call.json")?, before)
}

pub fn forget_before() -> Result<()> {
    file("before-call.json").and_then(remove)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_activity_requires_a_checked_graph_and_counts_pending_calls() {
        let ((news, told), (desktop, _asked)) = (channel(), channel());
        let mut calls = Calls::new(CallSettings::default(), news, desktop);
        let activity = |calls: &Calls| serde_json::to_value(calls.activity()).unwrap();
        assert_eq!(activity(&calls), "unavailable");
        calls.handle(Do::Programs(Programs { checked: true, ..Programs::default() }));
        assert_eq!(activity(&calls), "idle");
        calls.handle(Do::Programs(Programs::default()));
        assert_eq!(activity(&calls), "unavailable");
        calls.handle(Do::Programs(Programs { checked: true, ..Programs::default() }));
        assert_eq!(activity(&calls), "idle");

        // The UI deliberately hides a candidate for three seconds.
        calls.live = Some(Live::new(Saved::default()));
        calls.tell_call();
        assert!(matches!(told.try_recv(), Ok(News::Tell { event, .. }) if matches!(*event, Event::Call(None))));
        assert_eq!(activity(&calls), "pending");
        calls.live.as_mut().unwrap().is_call = true;
        calls.programs.checked = false;
        assert_eq!(activity(&calls), "active");

        let legacy: xdm100_core::ipc::State = serde_json::from_str(r#"{"listener_status":"ready"}"#).unwrap();
        assert_eq!(legacy.call_activity, CallActivity::Unavailable);
    }

    #[test]
    fn a_call_after_a_line_that_was_cut_off_is_kept() {
        let path = std::env::temp_dir().join(format!("xdm100-calls-cut-{}.jsonl", std::process::id()));
        fs::write(&path, "{\"app\":\"Teams\",\"started_un").unwrap();
        let call = PastCall { app: "Zoom".into(), started_unix: 7, secs: 60.0, ..PastCall::default() };
        remember_in(&path, &call).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        fs::remove_file(&path).unwrap();
        let read: Vec<PastCall> = text.lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
        assert_eq!(read.iter().map(|c| c.started_unix).collect::<Vec<_>>(), [7]);
    }

    fn synthetic_notes(dir: &Path) -> Result<[PathBuf; 3]> {
        use hound::{SampleFormat, WavSpec, WavWriter};
        let files = ["mix.wav", "you.wav", "them.wav"].map(|name| dir.join(name));
        for file in &files {
            let spec = WavSpec { channels: 1, sample_rate: 48000, bits_per_sample: 16, sample_format: SampleFormat::Int };
            let mut wav = WavWriter::create(file, spec)?;
            for _ in 0..FRAMES {
                wav.write_sample(123i16)?;
            }
            wav.finalize()?;
        }
        let meta = serde_json::json!({
            "id": "rec-1", "name": "Synthetic", "dir": dir, "mix_file": files[0], "track_files": files[1..],
            "created_unix": 1, "duration_secs": 0.0, "tracks": "multi", "sample_rate": 48000,
        });
        fs::write(dir.join("recording.json"), meta.to_string())?;
        Ok(files)
    }

    #[test]
    fn read_only_notes_keep_one_history_link() -> Result<()> {
        use std::os::unix::fs::PermissionsExt;

        // Run the real go_on/end path with private history and a private transcription queue.
        let Some(name) = std::env::var_os("XDM_READ_ONLY_TRACK") else {
            let mut failed = vec![];
            // The writers open the mix first, then the tracks in key order.
            for name in ["mix.wav", "you.wav"] {
                let root = tempfile::tempdir()?;
                let status = std::process::Command::new(std::env::current_exe()?)
                    .args(["--exact", "calls::tests::read_only_notes_keep_one_history_link"])
                    .current_dir(root.path())
                    .env("XDG_DATA_HOME", root.path())
                    .env("XDM_READ_ONLY_TRACK", name)
                    .status()?;
                if !status.success() || !root.path().join("xdm100/calls.jsonl").is_file() {
                    failed.push(name);
                }
            }
            assert!(failed.is_empty(), "failed read-only cases: {failed:?}");
            return Ok(());
        };
        assert_eq!(data_dir()?, std::env::current_dir()?.join("xdm100"));
        fs::create_dir(data_dir()?)?;
        let dir = tempfile::tempdir_in(data_dir()?)?;
        let files = synthetic_notes(dir.path())?;
        // Detect even identical header rewrites when a later track refuses append.
        for path in &files {
            fs::File::open(path)?.set_modified(UNIX_EPOCH)?;
        }
        let protected = files.iter().find(|path| path.file_name() == Some(&name)).unwrap();
        fs::set_permissions(protected, fs::Permissions::from_mode(0o444))?;
        let denied = fs::OpenOptions::new().write(true).open(protected).unwrap_err();
        assert_eq!(denied.kind(), ErrorKind::PermissionDenied);
        let snapshot = || {
            let wavs = files.each_ref().map(|path| (fs::read(path).unwrap(), fs::metadata(path).unwrap().modified().unwrap()));
            (wavs, fs::read(dir.path().join("recording.json")).unwrap())
        };
        let before = snapshot();
        let mut saved = Saved { notes: Some(dir.path().into()), saved_unix: now_unix(), ..Saved::default() };
        for _ in 0..600 {
            saved.log.add(false, false);
        }
        settings::write(&file("call.json")?, &saved)?;
        let finished = xdm100_audio::recorder::finished_recordings();
        let (news, told) = channel();
        let mut calls = Calls::new(CallSettings::default(), news, channel().0);
        calls.go_on();
        assert!(matches!(told.try_recv(), Ok(News::Error(_))));
        let live = calls.live.as_ref().unwrap();
        assert!(live.recorder.is_none() && live.saved.notes.is_none());
        let kept = live.saved.kept.clone();
        calls.end();
        calls.end();
        assert!(snapshot() == before);
        assert!(finished.try_recv().is_err());
        let history = past()?;
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].recording.as_deref(), Some(dir.path()));
        assert_eq!(kept, Some((dir.path().into(), 0.1)));
        Ok(())
    }

    #[test]
    fn failed_restart_keeps_only_validated_notes() -> Result<()> {
        let root = tempfile::tempdir()?;
        let dir = root.path();
        synthetic_notes(dir)?;
        let locked = tempfile::tempdir()?;
        synthetic_notes(locked.path())?;
        let _lock = xdm100_core::recording::lock_recording(locked.path())?;
        let damaged = tempfile::tempdir()?;
        let tracks = synthetic_notes(damaged.path())?;
        fs::write(&tracks[1], b"broken")?;
        let copy = tempfile::tempdir()?;
        fs::copy(dir.join("recording.json"), copy.path().join("recording.json"))?;
        fs::create_dir(dir.join("recording.part"))?;
        for path in [copy.path(), locked.path(), damaged.path(), dir] {
            let mut live = Live::new(Saved { notes: Some(path.into()), ..Saved::default() });
            assert!(live.resume_notes(10).is_err());
            assert!(live.recorder.is_none() && live.saved.notes.is_none());
            assert_eq!(live.kept_available, path == dir);
            assert_eq!(live.saved.kept, (path == dir).then(|| (dir.into(), 0.1)));
        }
        Ok(())
    }

    #[test]
    fn restart_marks_the_gap_and_keeps_the_tracks_in_step() -> Result<()> {
        use hound::WavReader;
        let root = tempfile::tempdir()?;
        let dir = root.path();
        let files = synthetic_notes(dir)?;
        let (mut live, missed) = taken_up(Saved { notes: Some(dir.into()), ..Saved::default() }, Duration::from_secs(90));
        assert_eq!(live.resume_notes(missed)?.as_deref(), Some(dir));
        // One more slot waiting for the call sources, then one real slot.
        live.slot(Muted::default());
        let mut rec = live.recorder.take().unwrap();
        let saved = xdm100_audio::recorder::load(dir)?;
        write(&mut rec, &[vec![0.5; FRAMES], vec![0.5; FRAMES]]);
        let entry = rec.stop(false)?.unwrap();
        let lengths = files.each_ref().map(|f| WavReader::open(f).unwrap().duration() as usize);
        eprintln!("reported {} s, saved {lengths:?} frames, marks {:?}", entry.duration_secs, saved.markers);
        assert_eq!(lengths, [303 * FRAMES; 3]);
        assert_eq!(entry.duration_secs, 30.3);
        assert_eq!(saved.markers[0].time_secs, 0.1);
        assert!(saved.markers[0].label.contains("30 s") && saved.markers[0].label.contains("missing"));
        for file in files {
            let mut wav = WavReader::open(file)?;
            let mut samples = wav.samples::<i16>();
            assert!(samples.by_ref().take(FRAMES).all(|s| s.unwrap() == 123));
            assert!(samples.by_ref().take(301 * FRAMES).all(|s| s.unwrap() == 0));
            assert!(samples.all(|s| s.unwrap() > 0));
        }
        Ok(())
    }

    #[test]
    fn a_call_from_long_ago_is_not_gone_on_with() {
        let saved = || Saved { app: "teams".into(), started_unix: 5, ..Saved::default() };
        let (live, missed) = taken_up(saved(), Duration::from_secs(8));
        assert_eq!((missed, live.meanwhile.len(), live.restarted), (80, 80, true), "a restart: the gap is silence");
        let (live, missed) = taken_up(saved(), Duration::from_secs(3600));
        assert_eq!((missed, live.meanwhile.len()), (0, 0), "an hour later it gets no silence added");
        assert!(Duration::from_secs(3600) > STALE && Duration::from_secs(8) < STALE);
    }

    #[test]
    fn a_mark_without_notes_does_nothing_and_says_so() {
        let ((news, told), (desktop, _asked)) = (channel(), channel());
        let mut calls = Calls::new(CallSettings::default(), news, desktop);
        let mut said = || {
            calls.handle(Do::Mark);
            told.try_iter().collect::<Vec<_>>()
        };
        let is_refused = |news: &[News]| {
            matches!(news, [News::Error(why), News::Tell { event, .. }]
                if why.contains("Take notes") && matches!(**event, Event::Call(None)))
        };
        assert!(is_refused(&said()));
        assert!(is_refused(&said()), "and again");
    }

    #[test]
    fn a_call_is_told_once_that_the_mic_is_gone_and_once_that_it_is_back() {
        let ((news, _told), (desktop, asked)) = (channel(), channel());
        let mut calls = Calls::new(CallSettings::default(), news, desktop);
        let titles = |calls: &mut Calls, there: &[bool]| {
            there.iter().for_each(|there| calls.handle(Do::Mic(*there)));
            let titles = asked.try_iter().map(|ask| if let Ask::Notify { title, .. } = ask { title } else { String::new() });
            titles.collect::<Vec<_>>()
        };
        assert!(titles(&mut calls, &[true, false, true]).is_empty(), "no call, so nobody misses it");
        let mut live = Live::new(Saved { app: "teams".into(), ..Saved::default() });
        live.is_call = true;
        calls.live = Some(live);
        assert!(titles(&mut calls, &[false, true]).is_empty(), "the call is on another mic");
        calls.live.as_mut().unwrap().on_ours = true;
        assert_eq!(titles(&mut calls, &[true, false, false, true, true]), ["The XDM-100 lost its connection", "The XDM-100 is back"]);
    }

    #[test]
    fn kept_notes_are_not_recorded_on_after_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_owned();
        let metadata = path.join("recording.json");
        fs::write(&metadata, "{}").unwrap();
        let saved = Saved { kept: Some((path.clone(), 60.0)), ..Saved::default() };
        let text = serde_json::to_string(&saved).unwrap();
        let back: Saved = serde_json::from_str(&text).unwrap();
        assert_eq!((back.notes.clone(), back.kept.clone()), (None, Some((path.clone(), 60.0))));
        let Event::Call(Some(call)) = Live::new(back).event() else { panic!("a call") };
        assert_eq!((call.notes, call.kept_secs), (false, Some(60.0)));
        let ((news, _), (desktop, _)) = (channel(), channel());
        let mut calls = Calls::new(CallSettings::default(), news, desktop);
        calls.live = Some(Live::new(saved));
        let trash = path.join("in-trash");
        fs::rename(&metadata, &trash).unwrap();
        calls.handle(Do::LibraryChanged);
        let live = calls.live.as_ref().unwrap();
        assert_eq!(live.saved.kept.as_ref().unwrap().0, path);
        assert!(matches!(live.event(), Event::Call(Some(call)) if call.kept_secs.is_none()));
        let restarted = Live::new(serde_json::from_str(&text).unwrap());
        assert!(matches!(restarted.event(), Event::Call(Some(call)) if call.kept_secs.is_none()));
        fs::rename(&trash, &metadata).unwrap();
        calls.handle(Do::LibraryChanged);
        assert!(matches!(calls.live.unwrap().event(), Event::Call(Some(call)) if call.kept_secs == Some(60.0)));
        // From a service that knew nothing of kept notes.
        assert_eq!(serde_json::from_str::<Saved>(r#"{"app":"teams"}"#).unwrap().kept, None);
    }

    #[test]
    fn keeping_needs_notes() {
        let ((news, told), (desktop, _asked)) = (channel(), channel());
        let mut calls = Calls::new(CallSettings::default(), news, desktop);
        calls.handle(Do::KeepNotes);
        assert!(matches!(told.try_iter().next(), Some(News::Error(why)) if why.contains("no notes")));
    }

    #[test]
    fn one_call_is_left_out_and_the_rest_stays_as_it_was() {
        let line = |started_unix| serde_json::to_string(&PastCall { started_unix, ..PastCall::default() }).unwrap();
        let text = format!("{}\nfrom a newer version\n{}\n", line(5), line(9));
        assert_eq!(without(&text, 5), format!("from a newer version\n{}\n", line(9)));
        assert_eq!(without(&text, 7), text);
    }

    #[test]
    fn one_call_gets_a_name_and_the_rest_stays_as_it_was() {
        let line = |started_unix, name: &str| {
            serde_json::to_string(&PastCall { started_unix, name: name.into(), ..PastCall::default() }).unwrap()
        };
        let text = format!("{}\nfrom a newer version\n{}\n", line(5, ""), line(9, ""));
        assert_eq!(named(&text, 5, "Go live"), format!("{}\nfrom a newer version\n{}\n", line(5, "Go live"), line(9, "")));
        assert_eq!(named(&named(&text, 5, "Go live"), 5, ""), text);
        assert_eq!(named(&text, 7, "Nobody"), text);
    }
}
