//! One thread owns the mic. It serves clients between reads of the button and the meters.
use anyhow::{Context, Result, bail};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use std::{
    io::{ErrorKind, Read},
    os::unix::net::{UnixListener, UnixStream},
    time::{Duration, Instant, SystemTime},
};
use xdm100_core::{
    device::Mic,
    ipc::{self, Event, Meters, MicState, Request, State},
    protocol::{self, Command, DeviceParam, Effect, Refused, Stage},
    settings::{self, ButtonMode, Settings},
};

/// How often to look for the mic, and to read the button.
const SLOW: Duration = Duration::from_millis(500);
const METER_INTERVAL: Duration = Duration::from_millis(50);
/// The mic drops its effects 3 to 3.5 seconds after the last heartbeat. It does not bring them back
/// at the next one (firmware 1.0.0), so after a longer gap everything is sent again.
const HEARTBEAT_GAP: Duration = Duration::from_millis(2500);
const SESSION_END: Duration = Duration::from_secs(4);

struct Peer {
    stream: UnixStream,
    pending: Vec<u8>,
    meters: bool,
}

struct Service {
    mic: Option<Mic>,
    state: State,
    peers: Vec<Peer>,
    heartbeat_next: bool,
    /// Wall clock, because `Instant` stands still while the laptop sleeps.
    last_heartbeat: SystemTime,
    /// When to send everything again because the mic has dropped it.
    reapply_at: Option<Instant>,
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
    let mut service = Service {
        mic: None,
        state: State {
            settings,
            ..State::default()
        },
        peers: vec![],
        heartbeat_next: false,
        last_heartbeat: SystemTime::UNIX_EPOCH,
        reapply_at: None,
    };
    let mut next_slow = Instant::now();
    loop {
        let now = Instant::now();
        if now >= next_slow {
            service.tick();
            next_slow = now + SLOW;
        }
        let metering = service.mic.is_some() && service.peers.iter().any(|p| p.meters);
        if metering {
            service.read_meters();
        }
        let wait = next_slow
            .saturating_duration_since(Instant::now())
            .min(if metering { METER_INTERVAL } else { SLOW });
        service.wait(&listener, wait)?;
    }
}

impl Service {
    /// Find the mic if it is missing, otherwise keep its session alive and read the button.
    fn tick(&mut self) {
        if self.mic.is_none() {
            match Mic::open() {
                Ok(None) => return self.update(None, None),
                Err(e) => return self.update(None, Some(format!("{e:#}"))),
                Ok(Some(mic)) => {
                    println!("connected, firmware {}", mic.firmware);
                    self.mic = Some(mic);
                    self.apply(None);
                }
            }
        }
        if self.reapply_at.is_some_and(|at| at <= Instant::now()) {
            self.reapply_at = None;
            self.apply(None);
        }
        self.heartbeat_next = !self.heartbeat_next;
        let heartbeat = self.heartbeat_next && self.state.settings.button == ButtonMode::Mute;
        let Some(mic) = &mut self.mic else { return };
        if heartbeat {
            // An error means the clock went back, which says nothing about the gap.
            if self
                .last_heartbeat
                .elapsed()
                .map_or(true, |gap| gap > HEARTBEAT_GAP)
            {
                return self.apply(None);
            }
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
        self.update(Some(MicState { firmware, muted }), refused);
    }

    fn lost(&mut self, error: anyhow::Error) {
        eprintln!("lost the mic: {error:#}");
        self.mic = None;
        self.reapply_at = None;
        self.update(None, Some(format!("{error:#}")));
    }

    fn set_muted(&mut self, muted: bool) {
        if let Some(mut mic) = self.state.mic.clone() {
            mic.muted = muted;
            self.update(Some(mic), self.state.error.clone());
        }
    }

    fn update(&mut self, mic: Option<MicState>, error: Option<String>) {
        if self.state.mic != mic || self.state.error != error {
            self.state.mic = mic;
            self.state.error = error;
            self.broadcast(&Event::State(self.state.clone()), |_| true);
        }
    }

    fn broadcast(&mut self, event: &Event, to: impl Fn(&Peer) -> bool) {
        self.peers
            .retain(|p| !to(p) || ipc::send(&p.stream, event).is_ok());
    }

    fn read_meters(&mut self) {
        let on = &self.state.settings.sound.enabled;
        let (gate, compressor) = (on.contains(&Effect::Gate), on.contains(&Effect::Compressor));
        let Some(mic) = &mut self.mic else { return };
        let mut read = |stage| {
            let data = mic.ask(&Command::meter(stage))?;
            protocol::parse_meter(&data).context("short meter reply")
        };
        let meters = (|| {
            Ok(Meters {
                output: read(Stage::Last)?[1],
                gate: gate.then(|| read(Stage::Gate)).transpose()?,
                compressor: compressor.then(|| read(Stage::Compressor)).transpose()?,
            })
        })();
        match meters {
            Ok(meters) => self.broadcast(&Event::Meters(meters), |p| p.meters),
            Err(e) => self.lost(e),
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
                .map(|p| PollFd::new(&p.stream, PollFlags::IN)),
        );
        match poll(&mut fds, Some(&timeout)) {
            Ok(_) | Err(rustix::io::Errno::INTR) => {}
            Err(e) => return Err(e.into()),
        }
        drop(fds);
        let mut requests = vec![];
        self.peers.retain_mut(|peer| peer.read(&mut requests));
        for request in requests {
            self.handle(request);
        }
        while let Ok((stream, _)) = listener.accept() {
            stream.set_nonblocking(true)?;
            self.peers.push(Peer {
                stream,
                pending: vec![],
                meters: false,
            });
        }
        Ok(())
    }

    fn handle(&mut self, request: Request) {
        match request {
            Request::Set(new) => {
                let old = std::mem::replace(&mut self.state.settings, new.complete());
                self.apply(Some(&old));
                if let Err(e) = settings::save(&self.state.settings) {
                    self.state.error = Some(format!("{e:#}"));
                }
            }
            Request::Mute(on) => {
                if let Some(mic) = &mut self.mic {
                    match mic.ask(&Command::set_device(DeviceParam::Muted, on as u8)) {
                        Ok(_) => self.set_muted(on),
                        Err(e) if e.is::<Refused>() => self.state.error = Some(format!("{e:#}")),
                        Err(e) => self.lost(e),
                    }
                }
            }
            Request::Get | Request::Meters(_) => {}
        }
        self.broadcast(&Event::State(self.state.clone()), |_| true);
    }
}

impl Peer {
    /// Collect complete requests. False when the client has gone or sent something unreadable.
    fn read(&mut self, requests: &mut Vec<Request>) -> bool {
        let mut buf = [0; 4096];
        loop {
            match self.stream.read(&mut buf) {
                Ok(0) => return false,
                Ok(n) => self.pending.extend_from_slice(&buf[..n]),
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(_) => return false,
            }
        }
        while let Some(end) = self.pending.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = self.pending.drain(..=end).collect();
            match serde_json::from_slice(&line) {
                Ok(Request::Meters(on)) => self.meters = on,
                Ok(request) => requests.push(request),
                Err(e) => {
                    eprintln!("bad request: {e}");
                    return false;
                }
            }
        }
        true
    }
}
