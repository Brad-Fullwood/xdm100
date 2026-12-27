//! One daemon owns the XDM-100 HID interface, PipeWire virtual mixer, SMART Pads and recorder.
mod aside;
mod compare;
mod trial;
mod tune;

use crate::calls::{self, Before, Do, Muted, News};
use crate::words::Words;
use anyhow::{Context, Result, bail, ensure};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use std::{
    io::{ErrorKind, Read, Write},
    net::Shutdown,
    os::unix::net::{UnixListener, UnixStream},
    path::PathBuf,
    sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel},
    thread,
    time::{Duration, Instant, SystemTime},
};
use xdm100_audio::{
    export::export_recording,
    pipewire_backend::{AudioHandle, list_audio_devices},
    study::{Part, Student},
};
use xdm100_core::{
    apps,
    device::Mic,
    gain,
    ipc::{self, AppStream, AudioDevices, CopySource, Event, Listener, ListenerStatus, MicState, Request, State},
    mixer::{Mix, Source, Virtual},
    protocol::{self, Command, DeviceParam, Effect, Refused, Stage},
    recording,
    settings::{self, ButtonMode, Settings},
    studio::Studio,
    study::{Study, StudyRequest},
};

/// How often to look for the mic, and to read the button.
const SLOW: Duration = Duration::from_millis(500);
const METER_INTERVAL: Duration = Duration::from_millis(50);
/// How often to look for PipeWire when it has gone.
const AUDIO_RETRY: Duration = Duration::from_secs(2);
/// How often the program list is read while a client has meters on.
const APPS_INTERVAL: Duration = Duration::from_secs(2);
/// The mic drops its effects 3 to 3.5 seconds after the last heartbeat. It does not bring them back
/// at the next one (firmware 1.0.0), so after a longer gap everything is sent again.
const HEARTBEAT_GAP: Duration = Duration::from_millis(2500);
const SESSION_END: Duration = Duration::from_secs(4);

#[derive(Clone, Copy, Debug, PartialEq)]
enum ButtonTick {
    Rearm,
    Heartbeat,
    ReadMute,
}

fn button_tick(mode: ButtonMode, heartbeat: bool, gap: Option<Duration>) -> ButtonTick {
    // On 1.1.0 an expired session can unmute the mic. Polling first would overwrite our
    // remembered mute with that temporary state. Wall-clock jumps also need a fresh session.
    match mode {
        ButtonMode::Mute if gap.is_none_or(|gap| gap > HEARTBEAT_GAP) => ButtonTick::Rearm,
        ButtonMode::Mute if heartbeat => ButtonTick::Heartbeat,
        _ => ButtonTick::ReadMute,
    }
}

/// The longest request by far is a set of 64 pads, some thousands of bytes.
const REQUEST_MAX: usize = 4 << 20;

struct Peer {
    stream: UnixStream,
    pending: Vec<u8>,
    /// Written by us and not yet taken by the client.
    unsent: Vec<u8>,
    meters: bool,
    spectrum: bool,
    /// It has asked about a recording.
    study: bool,
}

struct ExportDone {
    id: Option<ipc::RequestId>,
    output: Option<PathBuf>,
    error: Option<String>,
}

type LibraryRead = Result<(Vec<recording::RecordingEntry>, usize)>;

type Programs = (Vec<AppStream>, Vec<Listener>);

/// A route change and the regular reader can finish in either order.
struct ProgramRead {
    session: u64,
    began: Instant,
    result: Result<Programs>,
    route_error: Option<String>,
}

impl ProgramRead {
    fn new(session: u64, read: impl FnOnce() -> Result<Programs>) -> Self {
        Self { session, began: Instant::now(), result: read(), route_error: None }
    }

    fn after_route(session: u64, route: Result<()>) -> Self {
        let mut scan = Self::new(session, read_apps);
        scan.route_error = route.err().map(|e| format!("Could not move the app’s audio. {e:#}"));
        scan
    }

    fn current(&self, session: Option<u64>, last: Option<Instant>) -> bool {
        session == Some(self.session) && last.is_none_or(|at| self.began > at)
    }

    fn confirms_aside(&self, applied: Option<Instant>) -> bool {
        applied.is_some_and(|at| self.began >= at) && self.began.elapsed() <= APPS_INTERVAL * 3 && self.result.is_ok()
    }
}

struct Service {
    mic: Option<Mic>,
    audio: Option<AudioHandle>,
    state: State,
    /// Why the mic cannot be reached.
    mic_error: Option<String>,
    /// Why the last request failed. The next one clears it.
    request_error: Option<String>,
    /// Why there is no audio engine.
    audio_error: Option<String>,
    /// When to look for PipeWire again.
    audio_retry: Instant,
    peers: Vec<Peer>,
    heartbeat_next: bool,
    /// Wall clock, because `Instant` stands still while the laptop sleeps.
    last_heartbeat: SystemTime,
    /// When to send everything again because the mic has dropped it.
    reapply_at: Option<Instant>,
    export_tx: Sender<ExportDone>,
    export_rx: Receiver<ExportDone>,
    library: Option<Receiver<LibraryRead>>,
    library_again: bool,
    trash: Option<Receiver<Result<()>>>,
    /// One scan is enough for all windows. pw-dump can take longer than the mic's heartbeat.
    device_scan: Option<Receiver<Result<AudioDevices>>>,
    /// Last `AudioSnapshot::analysis_generation` seen. A new value means a recording was levelled.
    analysis_generation: u64,
    /// The same for `AudioHandle::pad_sounds`.
    pad_sounds: u64,
    /// Program lists read by other threads.
    apps_tx: Sender<ProgramRead>,
    apps_rx: Receiver<ProgramRead>,
    /// Set while a client has meters on, so the refresh thread reads the list.
    apps_wanted: Sender<Option<u64>>,
    apps_session: Option<u64>,
    apps_generation: u64,
    last_scan: Option<Instant>,
    /// A client shows the spectrum.
    watching: bool,
    setup: tune::Setup,
    compare: compare::Compare,
    /// Since when the programs should hear nothing, or when they last did.
    aside_since: Instant,
    privacy_generation: u64,
    /// Only a scan started after the engine has applied this request can confirm privacy.
    aside_applied: Option<Instant>,
    aside_error: Option<String>,
    tuned_tx: Sender<tune::Tuned>,
    tuned_rx: Receiver<tune::Tuned>,
    calls: Option<(Sender<Do>, Receiver<News>)>,
    /// What the calls thread knows about it.
    muted: Muted,
    /// The recording of the call going on. It is listed when it is finished.
    call_recording: Option<PathBuf>,
    words: Words,
    /// Recordings to look at, and what was found.
    study: (Sender<StudyRequest>, Receiver<Studied>),
}

/// What there is to see, and to play.
type Studied = (Study, Option<Part>);

/// Looks at recordings on a thread of its own, because it takes up to a second.
fn studies() -> (Sender<StudyRequest>, Receiver<Studied>) {
    let (tx, wanted) = channel::<StudyRequest>();
    let (found, rx) = channel();
    thread::spawn(move || {
        let mut student = Student::default();
        while let Ok(mut request) = wanted.recv() {
            // Only the last turn of a dial matters.
            while let Ok(newer) = wanted.try_recv() {
                request = newer;
            }
            if found.send(student.learn(&request)).is_err() {
                break;
            }
        }
    });
    (tx, rx)
}

// A new window must not inherit a slow read from the window that closed.
fn watch_apps(wanted: Receiver<Option<u64>>, send: Sender<ProgramRead>, read: impl Fn() -> Result<Programs>) {
    let mut active = None;
    loop {
        active = match active {
            None => match wanted.recv() {
                Ok(next) => next,
                Err(_) => break,
            },
            Some(_) => match wanted.recv_timeout(APPS_INTERVAL) {
                Ok(next) => next,
                Err(RecvTimeoutError::Timeout) => active,
                Err(RecvTimeoutError::Disconnected) => break,
            },
        };
        if let Some(session) = active && send.send(ProgramRead::new(session, &read)).is_err() {
            break;
        }
    }
}

pub fn run() -> Result<()> {
    let path = ipc::socket_path();
    if UnixStream::connect(&path).is_ok() {
        bail!("the service is already running");
    }
    let _ = std::fs::remove_file(&path);
    let listener =
        UnixListener::bind(&path).with_context(|| format!("listen on {}", path.display()))?;
    listener.set_nonblocking(true)?;

    let settings = settings::load()?;
    let mixer = settings::load_mixer()?;
    let pads = settings::load_pads()?;
    let studio = settings::load_studio()?;
    let (calls, words_settings) = (settings::load_calls()?, settings::load_words()?);

    let (audio, audio_err) = match AudioHandle::start(mixer.clone(), pads.clone(), studio.clone()) {
        Ok(handle) => (Some(handle), None),
        Err(e) => (None, Some(format!("audio engine: {e:#}"))),
    };
    let (export_tx, export_rx) = channel();
    let (apps_tx, apps_rx) = channel();
    let (tuned_tx, tuned_rx) = channel();
    let (apps_wanted, wanted) = channel();
    let send = apps_tx.clone();
    thread::spawn(move || watch_apps(wanted, send, read_apps));

    // Listen for completed recordings before a restarted call can finish its notes.
    let words = Words::start(&words_settings)?;
    let (calls_thread, calls_error) = match calls::start(calls.clone()) {
        Ok(started) => (Some(started), None),
        Err(e) => (None, Some(format!("calls: {e:#}"))),
    };

    let mut service = Service {
        mic: None,
        audio,
        state: State {
            library_version: ipc::CLIP_VERSION,
            settings,
            mixer,
            pads,
            studio,
            calls,
            words_settings,
            error: audio_err.clone(),
            ..State::default()
        },
        mic_error: None,
        request_error: calls_error,
        audio_error: audio_err,
        audio_retry: Instant::now(),
        peers: vec![],
        heartbeat_next: false,
        last_heartbeat: SystemTime::UNIX_EPOCH,
        reapply_at: None,
        export_tx,
        export_rx,
        library: None,
        library_again: false,
        trash: None,
        device_scan: None,
        analysis_generation: 0,
        pad_sounds: 0,
        apps_tx,
        apps_rx,
        apps_wanted,
        apps_session: None,
        apps_generation: 0,
        last_scan: None,
        watching: false,
        setup: tune::Setup::default(),
        compare: compare::Compare::default(),
        aside_since: Instant::now(),
        privacy_generation: 0,
        aside_applied: None,
        aside_error: None,
        tuned_tx,
        tuned_rx,
        calls: calls_thread,
        muted: Muted::default(),
        call_recording: None,
        words,
        study: studies(),
    };

    service.refresh_devices();
    let mut next_slow = Instant::now();
    loop {
        let now = Instant::now();
        if now >= next_slow {
            service.tick();
            next_slow = now + SLOW;
        }
        service.drain_exports();
        service.drain_trash();
        service.drain_library();
        service.drain_devices();
        service.drain_studies();
        service.drain_calls();
        service.sync_words();
        let metering = service.peers.iter().any(|p| p.meters);
        if metering != service.apps_session.is_some() {
            if !metering {
                service.end_aside("The XDM-100 window was closed.");
            }
            service.apps_generation += 1;
            service.apps_session = metering.then_some(service.apps_generation);
            service.last_scan = metering.then(Instant::now);
            service.set_apps(Programs::default(), ListenerStatus::Checking, service.state.aside);
            let _ = service.apps_wanted.send(service.apps_session);
        }
        if metering {
            service.read_meters();
        } else {
            // A request arriving without a window must not leave the mic in private mode.
            service.end_aside("The XDM-100 window was closed.");
            // The window that asked for it has closed.
            if service.state.own.is_some() {
                service.try_sound(None);
                service.broadcast(&Event::State(service.state.clone()), |_| true);
            }
            if let Some(audio) = &service.audio {
                if service.state.check.is_some() {
                    audio.mic_check(false);
                }
                if audio.snapshot().tasting {
                    audio.taste(None);
                }
                if audio.snapshot().comparing {
                    audio.compare(None);
                }
            }
        }
        // The window that asked for the voice set-up shows the meters too.
        if service.follow_tune(metering) | service.follow_compare(metering) {
            service.broadcast(&Event::State(service.state.clone()), |_| true);
        }
        let watching = service.peers.iter().any(|p| p.spectrum);
        if watching != service.watching {
            service.watching = watching;
            if let Some(audio) = &service.audio {
                audio.watch(watching);
            }
        }
        service.check_aside();
        service.drain_apps();
        let wait = next_slow
            .saturating_duration_since(Instant::now())
            .min(if metering { METER_INTERVAL } else { SLOW });
        service.wait(&listener, wait)?;
    }
}

impl Service {
    fn refresh_devices(&mut self) {
        if self.device_scan.is_none() {
            let (send, receive) = channel();
            self.device_scan = Some(receive);
            thread::spawn(move || {
                let _ = send.send(list_audio_devices());
            });
        }
    }

    fn drain_devices(&mut self) {
        let Some(scan) = &self.device_scan else { return };
        match scan.try_recv() {
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => self.request_error = Some("Could not read the audio devices.".into()),
            Ok(Err(e)) => self.request_error = Some(format!("Could not read the audio devices. {e:#}")),
            Ok(Ok(devices)) => {
                self.state.devices = devices;
                self.broadcast(&Event::State(self.state.clone()), |_| true);
            }
        }
        self.device_scan = None;
    }

    fn sync_audio_state(&mut self) {
        let Some(audio) = &self.audio else { return };
        let snap = audio.snapshot();
        let (sounds, keeping_up) = (audio.pad_sounds_generation(), audio.keeping_up());
        let changed = self.state.mixer_running != snap.running
            || self.state.pad_status != snap.pad_status
            || self.state.actions != snap.actions
            || self.state.recorder != snap.recorder
            || self.state.check != snap.check
            || self.state.keeping_up != keeping_up;
        if let Some(error) = audio.take_error() {
            self.request_error = Some(error);
        }
        if snap.failed.is_some() {
            self.audio_error = snap.failed;
        }
        let error = self.error();
        let changed = changed || self.state.error != error;
        if changed {
            self.state.mixer_running = snap.running;
            self.state.pad_status = snap.pad_status;
            self.state.actions = snap.actions;
            self.state.recorder = snap.recorder;
            self.state.check = snap.check;
            let before = std::mem::replace(&mut self.state.keeping_up, keeping_up);
            // The log says when, as the counts only keep the last time.
            if self.state.keeping_up.breaks > before.breaks {
                eprintln!("the voice was cut for a moment, as the computer was too busy");
            }
            if self.state.keeping_up.noisy > before.noisy {
                eprintln!("some noise got through, as the computer was too busy");
            }
            self.state.error = error;
            self.broadcast(&Event::State(self.state.clone()), |_| true);
        }
        if snap.analysis_generation != self.analysis_generation {
            self.analysis_generation = snap.analysis_generation;
            self.send_recordings();
        }
        if sounds != self.pad_sounds {
            self.send_pad_sounds();
        }
    }

    /// An update or a crash of PipeWire ends the engine, and a new one has to be made.
    fn keep_audio(&mut self) {
        if self.audio.as_ref().is_some_and(|audio| audio.snapshot().failed.is_none()) {
            self.audio_error = None;
            return;
        }
        if Instant::now() < self.audio_retry {
            return;
        }
        self.audio_retry = Instant::now() + AUDIO_RETRY;
        self.recheck_aside();
        self.tune_gives_way("PipeWire started again, so the listening stopped. Your sound is as it was.");
        self.compare_with(None);
        // Its thread has ended, or there was none.
        self.audio = None;
        let private = self.state.aside.map(|_| self.privacy_generation);
        match AudioHandle::start_with_privacy(self.state.mixer.clone(), self.state.pads.clone(), self.state.studio.clone(), private) {
            Ok(audio) => {
                audio.set_hardware(self.state.mic.as_ref().map(|m| m.firmware), self.state.settings.sound.clone());
                audio.watch(self.watching);
                self.audio = Some(audio);
            }
            Err(e) => self.audio_error = Some(format!("audio engine: {e:#}")),
        }
    }

    fn send_pad_sounds(&mut self) {
        let Some(audio) = &self.audio else { return };
        let (generation, sounds) = audio.pad_sounds();
        self.pad_sounds = generation;
        self.broadcast(&Event::PadSounds(sounds), |_| true);
    }

    fn error(&self) -> Option<String> {
        let errors = [&self.aside_error, &self.request_error, &self.mic_error, &self.audio_error];
        errors.into_iter().flatten().next().cloned()
    }

    /// Desktop storage may be slow. Keep one scan in flight and coalesce any refreshes.
    fn send_recordings(&mut self) {
        if self.library.is_some() {
            self.library_again = true;
            return;
        }
        let (tx, rx) = channel();
        self.library = Some(rx);
        thread::spawn(move || drop(tx.send(recording::library())));
    }

    fn drain_library(&mut self) {
        let Some(rx) = &self.library else { return };
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(anyhow::anyhow!("Library scan stopped")),
        };
        self.library = None;
        if std::mem::take(&mut self.library_again) {
            self.send_recordings();
            return;
        }
        let (mut list, unreadable) = match result {
            Ok(list) => list,
            Err(e) => {
                self.broadcast(&Event::RecordingsError(format!("Could not read the Library. {e:#}")), |_| true);
                return;
            }
        };
        let active = self.audio.as_ref().and_then(|a| a.snapshot().recorder.dir);
        list.retain(|r| Some(&r.dir) != self.call_recording.as_ref() && Some(&r.dir) != active.as_ref());
        self.call(Do::LibraryChanged);
        xdm100_audio::recorder::backfill_analysis(&list, self.state.recorder.recording);
        self.broadcast(&Event::Recordings(list), |_| true);
        if unreadable > 0 {
            self.broadcast(&Event::RecordingsError(format!("Some recordings could not be read ({unreadable}).")), |_| true);
        }
    }

    fn trash_recording(&mut self, dir: PathBuf) -> Result<()> {
        ensure!(self.trash.is_none(), "Wait for the previous move to the Trash to finish.");
        let active = self.audio.as_ref().and_then(|a| a.snapshot().recorder.dir);
        ensure!(
            self.call_recording.as_ref() != Some(&dir) && active.as_ref() != Some(&dir),
            "Stop the recording before moving it to the Trash."
        );
        let target = recording::TrashTarget::prepare(&dir)?;
        let (tx, rx) = channel();
        self.state.moving_to_trash = Some(dir);
        self.trash = Some(rx);
        thread::spawn(move || drop(tx.send(target.move_to_trash())));
        Ok(())
    }

    fn drain_trash(&mut self) {
        let Some(rx) = &self.trash else { return };
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(anyhow::anyhow!("The move to the Trash was interrupted. Refresh the Library.")),
        };
        self.trash = None;
        let Some(dir) = self.state.moving_to_trash.take() else { return };
        match result {
            Ok(()) if matches!(dir.try_exists(), Ok(false)) => {
                // Only stop work on this take. A different one may have started while gio ran.
                if let Some(audio) = &self.audio {
                    audio.stop_playback_in(dir.clone());
                }
                self.words.forget_recording(&dir);
                self.call(Do::LibraryChanged);
            }
            Ok(()) => {}
            Err(e) => self.request_error = Some(format!("{e:#}")),
        }
        self.state.error = self.error();
        self.broadcast(&Event::State(self.state.clone()), |_| true);
        self.send_recordings();
    }

    /// Store a new program list and tell the clients when it changed.
    fn set_apps(&mut self, (apps, listeners): Programs, status: ListenerStatus, aside: Option<ipc::Aside>) {
        let error = self.error();
        if apps != self.state.apps || listeners != self.state.listeners || status != self.state.listener_status
            || self.state.aside != aside || self.state.error != error
        {
            self.state.apps = apps;
            self.state.listeners = listeners;
            self.state.listener_status = status;
            self.state.aside = aside;
            self.state.error = error;
            self.broadcast(&Event::State(self.state.clone()), |_| true);
        }
    }

    fn drain_apps(&mut self) {
        while let Ok(mut scan) = self.apps_rx.try_recv() {
            if Some(scan.session) == self.apps_session && let Some(error) = scan.route_error.take() {
                self.request_error = Some(error);
            }
            if !scan.current(self.apps_session, self.last_scan) {
                continue;
            }
            self.last_scan = Some(scan.began);
            let applied = scan.confirms_aside(self.aside_applied);
            match scan.result {
                Ok(list) if scan.began.elapsed() <= APPS_INTERVAL * 3 => {
                    // Never publish a new privacy state with the previous list of listeners.
                    let aside = if applied { self.follow_aside(&list) } else { self.state.aside };
                    self.set_apps(list, ListenerStatus::Ready, aside);
                }
                Ok(_) => self.scan_failed(),
                Err(e) => {
                    self.scan_failed();
                    eprintln!("read programs: {e:#}");
                }
            }
        }
        // A stalled pw-dump cannot keep an old "nobody is listening" answer alive.
        if self.last_scan.is_some_and(|at| at.elapsed() > APPS_INTERVAL * 3) {
            self.scan_failed();
        }
    }

    fn scan_failed(&mut self) {
        if self.state.listener_status == ListenerStatus::Unavailable {
            return;
        }
        let aside = self.state.aside.map(|_| ipc::Aside::Starting);
        self.set_apps(Programs::default(), ListenerStatus::Unavailable, aside);
    }

    fn drain_studies(&mut self) {
        while let Ok((study, part)) = self.study.1.try_recv() {
            if let Some(audio) = &self.audio {
                audio.taste_part(part);
            }
            self.broadcast(&Event::Study(Box::new(study)), |p| p.study);
        }
    }

    fn drain_exports(&mut self) {
        while let Ok(done) = self.export_rx.try_recv() {
            self.broadcast(
                &Event::ExportResult {
                    id: done.id,
                    output: done.output,
                    error: done.error,
                },
                |_| true,
            );
        }
    }

    fn call(&self, what: Do) {
        if let Some((calls, _)) = &self.calls {
            let _ = calls.send(what);
        }
    }

    fn drain_calls(&mut self) {
        let own = |c: &xdm100_core::mixer::Channel| c.source == Source::Xdm100;
        let muted = Muted {
            // What is said to nobody does not belong in the notes of a call.
            knob: self.state.aside.is_some() || self.state.mic.as_ref().is_some_and(|m| m.muted),
            mixer: self.state.mixer.channels.iter().any(|c| own(c) && c.muted),
        };
        if muted != self.muted {
            self.muted = muted;
            self.call(Do::Muted(muted));
        }
        let news: Vec<News> = self.calls.iter().flat_map(|(_, news)| news.try_iter()).collect();
        for news in news {
            match news {
                News::Activity(activity) => {
                    self.state.call_activity = activity;
                    self.broadcast(&Event::State(self.state.clone()), |_| true);
                }
                News::Tell { event, often } => self.broadcast(&event, |p| p.meters || !often),
                News::Started => {
                    self.call_started();
                    self.broadcast(&Event::State(self.state.clone()), |_| true);
                }
                News::Ended => {
                    self.call_ended();
                    self.broadcast(&Event::State(self.state.clone()), |_| true);
                }
                News::Recording(dir) => {
                    self.call_recording = dir;
                    self.send_recordings();
                }
                News::Error(error) => self.request_error = Some(error),
            }
        }
    }

    fn call_started(&mut self) {
        // A call can reconnect while the user is still practising. Changes to
        // the call's preset or effects must never turn off the privacy gate.
        self.tune_gives_way("A call started, so the listening stopped. Your sound is as it was.");
        self.try_sound(None);
        let wanted = self.state.calls.clone();
        let mut missing = None;
        let preset = wanted.preset.and_then(|name| {
            let mut presets = settings::presets().unwrap_or_default();
            let own = settings::builtin_presets().into_iter().find(|(n, _)| *n == name);
            // As in the window: one without studio sound switches it off, and its dials stay as they are.
            let own = own.map(|(_, p)| {
                let studio = p.studio.filter(|s| s.on).unwrap_or_else(|| Studio { on: false, ..self.state.studio.clone() });
                settings::Preset { studio: Some(studio), ..p }
            });
            let found = presets.remove(&name).or(own);
            missing = found.is_none().then(|| format!("The sound {name} for calls is gone. Choose another."));
            found
        });
        let before = Before::new(&self.state, preset, wanted.no_pedals);
        if !before.is_empty() {
            match calls::save_before(&before) {
                Ok(()) => before.begin(&self.state).into_iter().for_each(|r| self.handle(r)),
                Err(e) => missing = Some(format!("{e:#}")),
            }
        }
        if missing.is_some() {
            self.request_error = missing;
        }
    }

    fn call_ended(&mut self) {
        self.tune_gives_way("The call ended while it listened. Your sound is as it was. Start again.");
        self.try_sound(None);
        match calls::load_before() {
            Ok(Some(before)) => before.end(&self.state).into_iter().for_each(|r| self.handle(r)),
            Ok(None) => return,
            Err(e) => self.request_error = Some(format!("{e:#}")),
        }
        if let Err(e) = calls::forget_before() {
            self.request_error = Some(format!("{e:#}"));
        }
    }

    /// Passes on what the speech threads did.
    fn sync_words(&mut self) {
        let muted = self.state.mic.as_ref().is_some_and(|m| m.muted);
        self.words.tick(muted);
        while let Some(event) = self.words.event() {
            self.broadcast(&event, |_| true);
        }
        let words = self.words.state();
        if self.state.words != words {
            self.state.words = words;
            self.broadcast(&Event::State(self.state.clone()), |_| true);
        }
    }

    /// Find the mic if it is missing, otherwise keep its session alive and read the button.
    fn tick(&mut self) {
        self.sync_audio_state();
        self.keep_audio();
        if self.mic.is_none() {
            match Mic::open() {
                Ok(None) => return self.update(None, None),
                Err(e) => return self.update(None, Some(format!("{e:#}"))),
                Ok(Some(mic)) => {
                    println!("connected, firmware {}", mic.firmware);
                    let fw = mic.firmware;
                    self.mic = Some(mic);
                    self.call(Do::Mic(true));
                    if let Some(audio) = &self.audio {
                        audio.set_hardware(Some(fw), self.state.settings.sound.clone());
                    }
                    self.apply(None);
                }
            }
        }
        if self.reapply_at.is_some_and(|at| at <= Instant::now()) {
            self.reapply_at = None;
            self.apply(None);
        }
        self.heartbeat_next = !self.heartbeat_next;
        let next = button_tick(self.state.settings.button, self.heartbeat_next, self.last_heartbeat.elapsed().ok());
        if next == ButtonTick::Rearm {
            return self.apply(None);
        }
        let Some(mic) = &mut self.mic else { return };
        if next == ButtonTick::Heartbeat {
            match mic.ask(&Command::heartbeat()) {
                Ok(_) => self.last_heartbeat = SystemTime::now(),
                Err(e) => self.lost(e),
            }
            return;
        }
        match mic.ask(&Command::poll_mute()) {
            Ok(data) => self.set_muted(data.first().is_some_and(|&b| b != 0)),
            Err(e) => self.lost(e),
        }
    }

    /// Send the settings that differ from `old`, or all of them.
    fn apply(&mut self, old: Option<&Settings>) {
        let Some(mic) = &mut self.mic else { return };
        let settings = &self.state.settings;
        let mut commands = vec![];
        let was_held = old.is_some_and(|o| o.button == ButtonMode::Mute);
        match settings.button {
            // The first heartbeat loads the mic's own switches, so ours follow it.
            ButtonMode::Mute if !was_held => {
                commands.push(Command::heartbeat());
                commands.extend(protocol::arm());
                commands.extend(settings.commands(mic.firmware));
                // Firmware 1.1.0 also unmutes when it drops the effects.
                if self.state.mic.as_ref().is_some_and(|m| m.muted) {
                    commands.push(Command::set_device(DeviceParam::Muted, 1));
                }
                self.last_heartbeat = SystemTime::now();
                self.reapply_at = None;
            }
            mode => {
                let sent = old.map_or(vec![], |o| o.commands(mic.firmware));
                commands.extend(
                    settings
                        .commands(mic.firmware)
                        .into_iter()
                        .filter(|c| !sent.contains(c)),
                );
                if mode == ButtonMode::Monitor && was_held {
                    self.reapply_at = Some(Instant::now() + SESSION_END);
                }
            }
        }
        let mut refused = None;
        for command in &commands {
            match mic.ask(command) {
                Ok(_) => {}
                // The mic answered, so it is still there.
                Err(e) if e.is::<Refused>() => {
                    refused = Some(format!("the mic refused {:02x?}", &command.bytes()[..8]))
                }
                Err(e) => return self.lost(e),
            }
        }
        let muted = self.state.mic.as_ref().is_some_and(|m| m.muted);
        let firmware = mic.firmware;
        if let Some(audio) = &self.audio {
            audio.set_hardware(Some(firmware), self.state.settings.sound.clone());
        }
        self.update(Some(MicState { firmware, muted }), refused);
    }

    fn lost(&mut self, error: anyhow::Error) {
        eprintln!("lost the mic: {error:#}");
        self.recheck_aside();
        self.mic = None;
        self.call(Do::Mic(false));
        self.reapply_at = None;
        if let Some(audio) = &self.audio {
            audio.set_hardware(None, self.state.settings.sound.clone());
        }
        self.update(None, Some(format!("{error:#}")));
    }

    fn set_muted(&mut self, muted: bool) {
        if let Some(mut mic) = self.state.mic.clone() {
            mic.muted = muted;
            self.update(Some(mic), self.mic_error.clone());
        }
    }

    fn update(&mut self, mic: Option<MicState>, error: Option<String>) {
        self.mic_error = error;
        let error = self.error();
        if self.state.mic != mic || self.state.error != error {
            self.state.mic = mic;
            self.state.error = error;
            self.broadcast(&Event::State(self.state.clone()), |_| true);
        }
    }

    fn broadcast(&mut self, event: &Event, to: impl Fn(&Peer) -> bool) {
        for peer in &mut self.peers {
            if to(peer) && !peer.send(event) {
                // `wait` still reads what it sent, and then sees the end.
                let _ = peer.stream.shutdown(Shutdown::Both);
            }
        }
    }

    fn read_meters(&mut self) {
        let mut meters = self
            .audio
            .as_ref()
            .map(|a| a.snapshot().meters)
            .unwrap_or_default();

        let on = &self.state.settings.sound.enabled;
        let (gate, compressor) = (on.contains(&Effect::Gate), on.contains(&Effect::Compressor));
        if let Some(mic) = &mut self.mic {
            let mut read = |stage| {
                let data = mic.ask(&Command::meter(stage))?;
                protocol::parse_meter(&data).context("short meter reply")
            };
            let hw = (|| {
                Ok((
                    read(Stage::Last)?[1],
                    gate.then(|| read(Stage::Gate)).transpose()?,
                    compressor.then(|| read(Stage::Compressor)).transpose()?,
                ))
            })();
            match hw {
                Ok((output, g, c)) => {
                    meters.output = output;
                    meters.gate = g;
                    meters.compressor = c;
                }
                Err(e) => {
                    self.lost(e);
                    return;
                }
            }
        }
        self.broadcast(&Event::Meters(meters), |p| p.meters);
        // The words on the mic check change as fast as the meters.
        if self.audio.as_ref().is_some_and(|a| a.snapshot().check != self.state.check) {
            self.sync_audio_state();
        }
    }

    /// Sleep until a client writes or connects, or `wait` ends.
    fn wait(&mut self, listener: &UnixListener, wait: Duration) -> Result<()> {
        let timeout = Timespec {
            tv_sec: wait.as_secs() as _,
            tv_nsec: wait.subsec_nanos() as _,
        };
        let mut fds = vec![PollFd::new(listener, PollFlags::IN)];
        fds.extend(
            self.peers
                .iter()
                .map(|p| {
                    let out = if p.unsent.is_empty() { PollFlags::empty() } else { PollFlags::OUT };
                    PollFd::new(&p.stream, PollFlags::IN | out)
                }),
        );
        match poll(&mut fds, Some(&timeout)) {
            Ok(_) | Err(rustix::io::Errno::INTR) => {}
            Err(e) => return Err(e.into()),
        }
        drop(fds);
        let mut requests = vec![];
        self.peers.retain_mut(|peer| peer.read(&mut requests) && peer.flush());
        for request in requests {
            self.handle(request);
        }
        while let Ok((stream, _)) = listener.accept() {
            stream.set_nonblocking(true)?;
            self.peers.push(Peer {
                stream,
                pending: vec![],
                unsent: vec![],
                meters: false,
                spectrum: false,
                study: false,
            });
        }
        Ok(())
    }

    fn handle(&mut self, request: Request) {
        if !matches!(
            request,
            Request::Get | Request::Meters(_) | Request::ListRecordings | Request::ListDevices | Request::ListCalls
                | Request::ListPadSounds
        ) {
            self.request_error = None;
        }
        match request {
            Request::Set(new) => self.set(new.complete()),
            Request::Try(other) => self.try_sound(other),
            Request::Mute(on) => {
                if let Some(mic) = &mut self.mic {
                    match mic.ask(&Command::set_device(DeviceParam::Muted, on as u8)) {
                        Ok(_) => self.set_muted(on),
                        Err(e) if e.is::<Refused>() => self.request_error = Some(format!("{e:#}")),
                        Err(e) => self.lost(e),
                    }
                }
            }
            Request::SetMixer(mixer) => {
                self.state.mixer = mixer.complete();
                if let Some(audio) = &self.audio {
                    audio.set_mixer(self.state.mixer.clone());
                }
                if let Err(e) = settings::save_mixer(&self.state.mixer) {
                    self.request_error = Some(format!("{e:#}"));
                }
            }
            Request::SetPads(pads) => {
                self.state.pads = pads;
                if let Some(audio) = &self.audio {
                    audio.set_pads(self.state.pads.clone());
                }
                if let Err(e) = settings::save_pads(&self.state.pads) {
                    self.request_error = Some(format!("{e:#}"));
                }
            }
            Request::ListPadSounds => {
                self.send_pad_sounds();
                return;
            }
            Request::PadPress(id) => {
                if let Some(audio) = &self.audio {
                    audio.pad_press(id);
                }
            }
            Request::PadRelease(id) => {
                if let Some(audio) = &self.audio {
                    audio.pad_release(id);
                }
            }
            Request::PadPreview(id) => {
                if let Some(audio) = &self.audio {
                    audio.pad_preview(id);
                }
            }
            Request::PadStop(id) => {
                if let Some(audio) = &self.audio {
                    audio.pad_stop(id);
                }
            }
            Request::PadStopAll => {
                if let Some(audio) = &self.audio {
                    audio.pad_stop_all();
                }
            }
            Request::RecordStart { tracks, name } => {
                if let Some(audio) = &self.audio {
                    audio.record_start(tracks, name);
                }
            }
            Request::RecordStop => {
                // The list goes out from sync_audio_state once levelling has saved the recording.
                if let Some(audio) = &self.audio {
                    audio.record_stop();
                }
            }
            Request::RecordMarker(label) => {
                if let Some(audio) = &self.audio {
                    audio.record_marker(label);
                }
            }
            Request::ListRecordings => {
                self.send_recordings();
                return;
            }
            Request::PlayRecording(path) => {
                if let Some(audio) = &self.audio {
                    audio.play_recording(path, None);
                }
            }
            Request::PlayClip { file, span } => {
                if let Some(audio) = &self.audio {
                    audio.play_recording(Some(file), Some(span));
                }
            }
            Request::TrashRecording(dir) | Request::DeleteRecording(dir) => {
                if let Err(e) = self.trash_recording(dir) {
                    self.request_error = Some(format!("{e:#}"));
                }
            }
            Request::SaveCopy { id, source, output, cuts } => {
                self.save_copy(Some(id), source, output, cuts);
                return;
            }
            Request::ExportRecording { source: file, output, preset, format, cuts } => {
                self.save_copy(None, CopySource::Audio { file, preset, format }, output, cuts);
                return;
            }
            Request::ListDevices => {
                self.refresh_devices();
                return;
            }
            Request::SeekRecording(seconds) => {
                if let Some(audio) = &self.audio {
                    audio.seek_recording(seconds);
                }
            }
            Request::PlaySpeed(speed) => {
                if let Some(audio) = &self.audio {
                    audio.play_speed(speed);
                }
            }
            Request::RenameRecording { dir, name } => {
                if let Err(e) = recording::rename_recording(&dir, &name) {
                    self.request_error = Some(format!("{e:#}"));
                }
                self.send_recordings();
            }
            Request::RouteApp { id, to } => {
                let tx = self.apps_tx.clone();
                let session = self.apps_generation;
                thread::spawn(move || {
                    let _ = tx.send(ProgramRead::after_route(session, route_app(id, to)));
                });
            }
            Request::RouteListener { id, to } => self.route_listener(id, to),
            Request::MicCheck(on) => {
                if let Some(audio) = &self.audio {
                    audio.mic_check(on);
                }
            }
            Request::Study(request) => {
                let _ = self.study.0.send(request);
                return;
            }
            Request::Taste(taste) => {
                if let Some(audio) = &self.audio {
                    audio.taste(taste);
                }
                return;
            }
            Request::SeekTaste(seconds) => {
                if let Some(audio) = &self.audio {
                    audio.seek_taste(seconds);
                }
                return;
            }
            Request::Take(on) => self.take(on),
            Request::Compare(wanted) => {
                self.compare_with(wanted);
                return;
            }
            Request::SeekCompare(seconds) => {
                if let Some(audio) = &self.audio {
                    audio.seek_compare(seconds);
                }
                return;
            }
            Request::MicCheckReplay => {
                if let Some(audio) = &self.audio {
                    audio.mic_check_replay();
                }
            }
            Request::MicCheckAsCall(on) => {
                if let Some(audio) = &self.audio {
                    audio.mic_check_as_call(on);
                }
            }
            Request::Solo(part) => {
                if let Some(audio) = &self.audio {
                    audio.solo(part);
                }
            }
            Request::SetStudio(studio) => {
                self.try_sound(None);
                self.state.studio = studio.complete();
                if let Some(audio) = &self.audio {
                    audio.set_studio(self.state.studio.clone());
                }
                if let Err(e) = settings::save_studio(&self.state.studio) {
                    self.request_error = Some(format!("{e:#}"));
                }
            }
            Request::Aside(on) => self.set_aside(on),
            Request::Tune(step) => self.tune(step),
            // Calls
            Request::SetCalls(calls) => {
                self.state.calls = calls;
                self.call(Do::Settings(self.state.calls.clone()));
                if let Err(e) = settings::save_calls(&self.state.calls) {
                    self.request_error = Some(format!("{e:#}"));
                }
            }
            Request::CallNotes(on) => self.call(Do::Notes(on)),
            Request::KeepCallNotes => self.call(Do::KeepNotes),
            Request::CallMark => self.call(Do::Mark),
            Request::ListCalls => {
                if !self.calls.as_ref().is_some_and(|(tx, _)| tx.send(Do::List).is_ok()) {
                    self.broadcast(&Event::CallHistoryError("Call detection is unavailable.".into()), |_| true);
                }
                return;
            }
            Request::ClearCalls => self.call(Do::Clear),
            Request::ForgetCall(started) => self.call(Do::Forget(started)),
            Request::NameCall { started, name } => self.call(Do::Name(started, name)),
            // Speech to text
            Request::SetWords(settings) => {
                if let Err(e) = settings::save_words(&settings) {
                    self.request_error = Some(format!("{e:#}"));
                }
                self.words.set(&settings);
                self.state.words_settings = settings;
            }
            request @ (Request::DownloadModel
            | Request::RemoveModel
            | Request::Dictate(_)
            | Request::ClearWords
            | Request::SetPassage { .. }
            | Request::Transcribe(_)
            | Request::StopTranscript(_)
            | Request::GetTranscript(_)
            | Request::SetCuts { .. }
            | Request::SaveTranscript { .. }
            | Request::FindSaid(_)) => {
                self.words.handle(request);
                self.state.words = self.words.state();
            }
            Request::Get | Request::Meters(_) | Request::Spectrum(_) => {}
        }
        self.sync_audio_state();
        self.state.error = self.error();
        self.broadcast(&Event::State(self.state.clone()), |_| true);
    }

    fn save_copy(&self, id: Option<ipc::RequestId>, source: CopySource, output: PathBuf, cuts: Vec<[f64; 2]>) {
        match source {
            CopySource::Text { dir, format } => self.words.save_copy(id, dir, output, format, Some(cuts)),
            CopySource::Audio { file, preset, format } => {
                let tx = self.export_tx.clone();
                thread::spawn(move || {
                    let result = match export_recording(&file, &output, preset, format, &cuts) {
                        Ok(path) => ExportDone { id, output: Some(path), error: None },
                        Err(e) => ExportDone { id, output: None, error: Some(format!("{e:#}")) },
                    };
                    let _ = tx.send(result);
                });
            }
        }
    }

    fn route_listener(&mut self, id: u32, to: Option<Mix>) {
        if let Some(mix) = to
            && !(self.state.mixer.enabled && self.state.mixer.output(mix).enabled)
        {
            let mut mixer = self.state.mixer.clone();
            mixer.enabled = true;
            mixer.outputs.entry(mix).or_default().enabled = true;
            self.handle(Request::SetMixer(mixer));
        }
        let tx = self.apps_tx.clone();
        let session = self.apps_generation;
        thread::spawn(move || {
            let _ = tx.send(ProgramRead::after_route(session, route_listener(id, to)));
        });
    }
}

/// A client that leaves this much unread has stopped reading.
const UNSENT_MAX: usize = 64 << 20;

impl Peer {
    /// Send an event, now or when the client has room for it. False when the client has gone.
    fn send(&mut self, event: &Event) -> bool {
        ipc::send(&mut self.unsent, event).is_ok() && self.unsent.len() < UNSENT_MAX && self.flush()
    }

    fn flush(&mut self) -> bool {
        while !self.unsent.is_empty() {
            match self.stream.write(&self.unsent) {
                Ok(0) => return false,
                Ok(n) => drop(self.unsent.drain(..n)),
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(_) => return false,
            }
        }
        true
    }

    /// Collect complete requests. False when the client has gone or sent something unreadable. A client
    /// may send something and leave at once, so what it sent counts.
    fn read(&mut self, requests: &mut Vec<Request>) -> bool {
        let mut buf = [0; 4096];
        let here = loop {
            match self.stream.read(&mut buf) {
                Ok(0) => break false,
                // Looked at after every piece: a client that never stops writing never lets this loop end.
                Ok(_) if self.pending.len() > REQUEST_MAX => break true,
                Ok(n) => self.pending.extend_from_slice(&buf[..n]),
                Err(e) if e.kind() == ErrorKind::WouldBlock => break true,
                Err(_) => break false,
            }
        };
        while let Some(end) = self.pending.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = self.pending.drain(..=end).collect();
            match serde_json::from_slice(&line) {
                Ok(Request::Meters(on)) => self.meters = on,
                Ok(Request::Spectrum(on)) => self.spectrum = on,
                Ok(request) => {
                    self.study |= matches!(request, Request::Study(_));
                    requests.push(request);
                }
                Err(e) => {
                    eprintln!("bad request: {e}");
                    return false;
                }
            }
        }
        // What is left is the start of one request. No request is near this long, so it is not one of ours, and
        // keeping it would fill the memory.
        if self.pending.len() > REQUEST_MAX {
            eprintln!("a request without an end, {} bytes: the client is dropped", self.pending.len());
            return false;
        }
        here
    }
}

/// Programs now playing or using a microphone, from `pw-dump`.
fn read_apps() -> Result<Programs> {
    Ok(apps::parse_programs(&pw_dump()?)?)
}

fn pw_dump() -> Result<String> {
    let out = apps::pipewire_command("pw-dump").output().context("run pw-dump")?;
    ensure!(out.status.success(), "pw-dump exited with {}", out.status);
    Ok(String::from_utf8(out.stdout)?)
}

/// Let a program record a mix, or the XDM-100 itself. WirePlumber remembers the choice.
fn route_listener(id: u32, to: Option<Mix>) -> Result<()> {
    let wanted = match to {
        None => gain::NODE,
        Some(mix) => mix.pipewire_name().context("this mix has no microphone")?,
    };
    // A mix that was off gets its device after the mixer has started.
    let deadline = Instant::now() + Duration::from_secs(4);
    let node = loop {
        if let Some(node) = apps::find_node(&pw_dump()?, wanted)? {
            break node;
        }
        ensure!(Instant::now() < deadline, "the microphone {wanted} did not appear");
        thread::sleep(Duration::from_millis(200));
    };
    let status = apps::pipewire_command("pw-metadata")
        .args([&id.to_string(), "target.object", &node, "Spa:String"])
        .stdout(std::process::Stdio::null())
        .status()
        .context("run pw-metadata")?;
    ensure!(status.success(), "pw-metadata exited with {status}");
    // Give WirePlumber time to move the stream before the list is read again.
    thread::sleep(Duration::from_millis(300));
    Ok(())
}

/// Send a program stream into a mixer channel, or back to the default output when `to` is `None`.
/// The target is set through the PipeWire metadata, which is how `pavucontrol` moves streams.
fn route_app(id: u32, to: Option<Virtual>) -> Result<()> {
    let id = id.to_string();
    let status = match to {
        Some(channel) => apps::pipewire_command("pw-metadata")
            .args([id.as_str(), "target.object", channel.pipewire_name(), "Spa:String"])
            .status(),
        None => apps::pipewire_command("pw-metadata")
            .args(["-d", id.as_str(), "target.object"])
            .status(),
    }
    .context("run pw-metadata")?;
    ensure!(status.success(), "pw-metadata exited with {status}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missed_heartbeat_rearms_before_either_kind_of_tick() {
        use ButtonTick::*;
        for heartbeat in [false, true] {
            for gap in [None, Some(Duration::from_secs(5))] {
                assert_eq!(button_tick(ButtonMode::Mute, heartbeat, gap), Rearm);
                assert_eq!(button_tick(ButtonMode::Monitor, heartbeat, gap), ReadMute);
            }
        }
        assert_eq!(button_tick(ButtonMode::Mute, true, Some(SLOW)), Heartbeat);
        assert_eq!(button_tick(ButtonMode::Mute, false, Some(SLOW)), ReadMute);
    }

    #[test]
    fn only_a_fresh_scan_after_engine_confirmation_can_establish_privacy() {
        let scan = ProgramRead::new(1, || Ok(Programs::default()));
        assert!(!scan.confirms_aside(None));
        assert!(!scan.confirms_aside(Some(scan.began + SLOW)));
        assert!(scan.confirms_aside(Some(scan.began)));
        let earlier = scan.began - APPS_INTERVAL * 4;
        let stale = ProgramRead { began: earlier, ..scan };
        assert!(!stale.confirms_aside(Some(earlier)));
        let failed = ProgramRead::new(1, || bail!("offline"));
        assert!(!failed.confirms_aside(Some(earlier)));
        assert!(!stale.current(Some(1), Some(failed.began)));
    }

    #[test]
    fn opening_and_reopening_wake_the_program_reader() {
        let (wanted, changes) = channel();
        let (send, lists) = channel();
        let worker = thread::spawn(move || watch_apps(changes, send, || Ok(Programs::default())));
        for session in [1, 3] {
            wanted.send(Some(session)).unwrap();
            assert_eq!(lists.recv_timeout(APPS_INTERVAL / 2).unwrap().session, session);
            wanted.send(None).unwrap();
        }
        drop(wanted);
        worker.join().unwrap();
    }

    #[test]
    fn listener_errors_reach_the_window_and_old_answers_never_win() {
        let (wanted, changes) = channel();
        let (send, lists) = channel();
        let worker = thread::spawn(move || watch_apps(changes, send, || bail!("no PipeWire")));
        wanted.send(Some(3)).unwrap();
        let scan = lists.recv_timeout(APPS_INTERVAL).unwrap();
        assert!(scan.result.is_err());
        assert!(scan.current(Some(3), None));
        assert!(!scan.current(None, None));
        assert!(!scan.current(Some(4), None));
        assert!(!scan.current(Some(3), Some(scan.began + SLOW)));
        drop(wanted);
        worker.join().unwrap();
    }

    #[test]
    fn a_request_counts_when_the_client_leaves_at_once() {
        let (stream, mut client) = UnixStream::pair().unwrap();
        stream.set_nonblocking(true).unwrap();
        let mut peer = Peer { stream, pending: vec![], unsent: vec![], meters: false, spectrum: false, study: false };
        client.write_all(b"\"get\"\n").unwrap();
        drop(client);
        assert!(!peer.send(&Event::Recordings(vec![])));
        peer.stream.shutdown(Shutdown::Both).unwrap();
        let mut requests = vec![];
        assert!(!peer.read(&mut requests));
        assert!(matches!(requests[..], [Request::Get]));
    }

    #[test]
    fn a_request_without_an_end_is_not_kept() {
        let (stream, mut client) = UnixStream::pair().unwrap();
        stream.set_nonblocking(true).unwrap();
        client.set_nonblocking(true).unwrap();
        let mut peer = Peer { stream, pending: vec![], unsent: vec![], meters: false, spectrum: false, study: false };
        let (piece, mut requests, mut kept) = (vec![b'x'; 1 << 16], vec![], true);
        for _ in 0..((3 * REQUEST_MAX) >> 16) {
            let _ = client.write(&piece);
            kept = kept && peer.read(&mut requests);
            assert!(peer.pending.len() <= REQUEST_MAX + (1 << 16), "{} bytes are held", peer.pending.len());
        }
        assert!(!kept, "the client stays for ever");
    }
}
