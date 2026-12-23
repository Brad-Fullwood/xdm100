//! Background threads: the service's socket, the mic's gain, and the firmware command.
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use std::{
    io::{BufRead, BufReader},
    os::unix::{net::UnixStream, process::CommandExt},
    path::PathBuf,
    process::{Command, Stdio},
    sync::{
        Arc, Mutex,
        mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    },
    thread,
    time::{Duration, Instant},
};
use serde::Deserialize;
use xdm100_core::{
    gain,
    ipc::{self, Client, Event, Meters, Request},
};

pub const LISTEN: Duration = Duration::from_secs(8);

/// What `xdm100d firmware check --json` prints.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct FirmwareCheck {
    pub connected: Option<String>,
    /// The mic was left part way through an update.
    pub update_mode: bool,
    pub latest: String,
    /// The new version is already downloaded.
    pub cached: bool,
    pub checks: Vec<Check>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Check {
    pub name: String,
    pub ok: bool,
    pub detail: String,
}

/// One line of progress from the firmware command.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Progress {
    pub percent: f32,
    pub message: String,
    pub done: bool,
    pub error: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FirmwareTask {
    Fetch,
    /// The whole update against a simulated mic.
    Rehearse,
    /// Writes to the real mic.
    Install,
    /// Let this user write to a mic in update mode.
    AllowAccess,
}

impl FirmwareTask {
    fn arguments(self) -> &'static [&'static str] {
        match self {
            Self::Fetch => &["fetch"],
            Self::Rehearse => &["update", "--simulate"],
            Self::Install => &["update", "--yes"],
            Self::AllowAccess => &["install-rules"],
        }
    }
}

#[allow(clippy::large_enum_variant)]
pub enum Update {
    /// The service connection opened or closed.
    Connected(bool),
    Service(Event),
    /// The meters, with when they came. A busy window takes several at once, and their pictures need the true times.
    Meters(Box<Meters>, Instant),
    /// `None` when PipeWire has no XDM-100.
    Gain(Option<f32>),
    Assist(Result<f32, String>),
    FirmwareCheck(Result<FirmwareCheck, String>),
    FirmwareProgress(FirmwareTask, Progress),
}

pub enum GainRequest {
    Set(f32),
    Assist,
}

pub enum FirmwareRequest {
    Check,
    Run(FirmwareTask),
}

pub struct Workers {
    pub service: Sender<Request>,
    pub gain: Sender<GainRequest>,
    pub firmware: Sender<FirmwareRequest>,
}

pub fn start() -> (Workers, UnboundedReceiver<Update>) {
    let (updates, received) = unbounded();
    let (service, service_rx) = channel();
    let (gain, gain_rx) = channel();
    let (firmware, firmware_rx) = channel();
    let socket = Arc::new(Mutex::new(None));
    thread::spawn({
        let (updates, socket) = (updates.clone(), socket.clone());
        move || read_service(&updates, &socket)
    });
    thread::spawn(move || write_requests(&service_rx, &socket));
    thread::spawn({
        let updates = updates.clone();
        move || control_gain(&gain_rx, &updates)
    });
    thread::spawn(move || run_firmware_tasks(&firmware_rx, &updates));
    (
        Workers {
            service,
            gain,
            firmware,
        },
        received,
    )
}

fn read_service(updates: &UnboundedSender<Update>, socket: &Mutex<Option<UnixStream>>) {
    let mut started = false;
    loop {
        if let Ok(client) = Client::connect() {
            let ready = client
                .send(&Request::Meters(true))
                .and_then(|()| client.send(&Request::Get))
                .and_then(|()| client.send(&Request::ListRecordings))
                .and_then(|()| client.send(&Request::ListCalls))
                .and_then(|()| client.send(&Request::ListDevices))
                .and_then(|()| client.send(&Request::ListPadSounds));
            let (writer, mut next) = client.split();
            *socket.lock().unwrap() = Some(writer);
            let _ = updates.unbounded_send(Update::Connected(ready.is_ok()));
            while let Ok(event) = next() {
                let _ = updates.unbounded_send(match event {
                    Event::Meters(meters) => Update::Meters(Box::new(meters), Instant::now()),
                    event => Update::Service(event),
                });
            }
            *socket.lock().unwrap() = None;
        } else if !started {
            started = true;
            let _ = Command::new("systemctl")
                .args(["--user", "start", "xdm100.service"])
                .status();
            continue;
        }
        let _ = updates.unbounded_send(Update::Connected(false));
        thread::sleep(Duration::from_secs(1));
    }
}

/// Coalesce rapid slider/fader updates (`Set`, `SetMixer`) to at most 25 Hz while sending discrete
/// actions immediately.
fn write_requests(requests: &Receiver<Request>, socket: &Mutex<Option<UnixStream>>) {
    let mut held = None;
    while let Some(mut request) = held.take().or_else(|| requests.recv().ok()) {
        if matches!(request, Request::Set(_)) {
            while let Ok(next) = requests.try_recv() {
                if !matches!(next, Request::Set(_)) {
                    held = Some(next);
                    break;
                }
                request = next;
            }
        } else if matches!(request, Request::SetMixer(_)) {
            while let Ok(next) = requests.try_recv() {
                if !matches!(next, Request::SetMixer(_)) {
                    held = Some(next);
                    break;
                }
                request = next;
            }
        }
        let throttle = matches!(request, Request::Set(_) | Request::SetMixer(_));
        if let Some(socket) = &*socket.lock().unwrap() {
            let _ = ipc::send(socket, &request);
        }
        if throttle {
            thread::sleep(Duration::from_millis(40));
        }
    }
}

fn control_gain(requests: &Receiver<GainRequest>, updates: &UnboundedSender<Update>) {
    let mut wait = Duration::ZERO;
    loop {
        let mut request =
            match requests.recv_timeout(std::mem::replace(&mut wait, Duration::from_secs(2))) {
                Ok(request) => Some(request),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            };
        while let Some(GainRequest::Set(_)) = request
            && let Ok(newer) = requests.try_recv()
        {
            request = Some(newer);
        }
        let source = gain::source().ok().flatten();
        let update = match (&source, request) {
            (None, Some(GainRequest::Assist)) => {
                Update::Assist(Err("the mic is not connected".into()))
            }
            (None, _) => Update::Gain(None),
            (Some(source), None) => Update::Gain(Some(source.gain_db)),
            // The next poll reports the gain PipeWire settled on.
            (Some(source), Some(GainRequest::Set(db))) => match gain::set(source, db) {
                Ok(()) => continue,
                Err(_) => Update::Gain(Some(source.gain_db)),
            },
            (Some(source), Some(GainRequest::Assist)) => Update::Assist(
                gain::assist(source, LISTEN)
                    .and_then(|db| gain::set(source, db).map(|()| db))
                    .map_err(|e| format!("{e:#}")),
            ),
        };
        if updates.unbounded_send(update).is_err() {
            return;
        }
    }
}

/// The service program next to this one, or the one on the path.
fn firmware_command(arguments: &[&str]) -> Command {
    let beside = std::env::current_exe()
        .map(|exe| exe.with_file_name("xdm100d"))
        .ok()
        .filter(|path| path.is_file());
    let mut command = Command::new(beside.unwrap_or_else(|| PathBuf::from("xdm100d")));
    command
        .arg("firmware")
        .args(arguments)
        .arg("--json")
        .stdin(Stdio::null())
        // Its own group, so closing the window does not stop an update.
        .process_group(0);
    command
}

fn run_firmware_tasks(requests: &Receiver<FirmwareRequest>, updates: &UnboundedSender<Update>) {
    while let Ok(request) = requests.recv() {
        let alive = match request {
            FirmwareRequest::Check => updates.unbounded_send(Update::FirmwareCheck(check())),
            FirmwareRequest::Run(task) => {
                let end = run(task, |line| {
                    let _ = updates.unbounded_send(Update::FirmwareProgress(task, line));
                });
                if let Err(error) = end {
                    let _ = updates.unbounded_send(Update::FirmwareProgress(
                        task,
                        Progress {
                            done: true,
                            error: Some(error),
                            ..Progress::default()
                        },
                    ));
                }
                updates.unbounded_send(Update::FirmwareCheck(check()))
            }
        };
        if alive.is_err() {
            return;
        }
    }
}

fn check() -> Result<FirmwareCheck, String> {
    let output = firmware_command(&["check"])
        .output()
        .map_err(|e| format!("could not start xdm100d: {e}"))?;
    serde_json::from_slice(&output.stdout).map_err(|_| {
        "The background program xdm100d is from another version than this window. Install both \
         again with install.sh."
            .into()
    })
}

/// Passes on each line of progress. An error means the command ended without a last line.
fn run(task: FirmwareTask, mut progress: impl FnMut(Progress)) -> Result<(), String> {
    let mut child = firmware_command(task.arguments())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("could not start xdm100d: {e}"))?;
    let output = child.stdout.take().expect("piped above");
    let mut finished = false;
    for line in BufReader::new(output).lines().map_while(Result::ok) {
        if let Ok(line) = serde_json::from_str::<Progress>(&line) {
            finished |= line.done;
            progress(line);
        }
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    if finished {
        Ok(())
    } else {
        Err(format!("the firmware command stopped early ({status})"))
    }
}
