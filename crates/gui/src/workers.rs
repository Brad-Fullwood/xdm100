//! Background threads for IPC, WirePlumber gain, and offline firmware simulation.
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use std::{
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc, Mutex,
        mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    },
    thread,
    time::Duration,
};
use xdm100_core::{
    gain,
    ipc::{self, Client, Event, Request},
    protocol::Firmware,
};
use xdm100_firmware::{
    flasher::{FlashOptions, flash},
    image::{FirmwareImage, ImageSummary},
    simulator::{Fault, SimulatedXdm100},
};

pub const LISTEN: Duration = Duration::from_secs(8);

#[derive(Clone, Debug)]
pub struct FirmwareReport {
    pub path: PathBuf,
    pub summary: ImageSummary,
    pub simulation_lines: Vec<String>,
    pub simulated_ok: bool,
}

#[allow(clippy::large_enum_variant)]
pub enum Update {
    /// The service connection opened or closed.
    Connected(bool),
    Service(Event),
    /// `None` when PipeWire has no XDM-100.
    Gain(Option<f32>),
    Assist(Result<f32, String>),
    Firmware(Result<FirmwareReport, String>),
}

pub enum GainRequest {
    Set(f32),
    Assist,
}

pub enum FirmwareRequest {
    Inspect(PathBuf),
    Simulate(PathBuf),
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
                .and_then(|()| client.send(&Request::ListDevices));
            let (writer, mut next) = client.split();
            *socket.lock().unwrap() = Some(writer);
            let _ = updates.unbounded_send(Update::Connected(ready.is_ok()));
            while let Ok(event) = next() {
                let _ = updates.unbounded_send(Update::Service(event));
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

fn run_firmware_tasks(requests: &Receiver<FirmwareRequest>, updates: &UnboundedSender<Update>) {
    while let Ok(req) = requests.recv() {
        let result = match req {
            FirmwareRequest::Inspect(path) => inspect_only(&path),
            FirmwareRequest::Simulate(path) => simulate_suite(&path),
        };
        if updates.unbounded_send(Update::Firmware(result)).is_err() {
            return;
        }
    }
}

fn inspect_only(path: &Path) -> Result<FirmwareReport, String> {
    let img = FirmwareImage::from_file(path).map_err(|e| format!("{e:#}"))?;
    Ok(FirmwareReport {
        path: path.to_path_buf(),
        summary: img.summary,
        simulation_lines: Vec::new(),
        simulated_ok: false,
    })
}

/// Runs the full offline bootloader simulation suite against `SimulatedXdm100`.
/// Never opens `/dev/hidraw*` or sends packets to real hardware.
fn simulate_suite(path: &Path) -> Result<FirmwareReport, String> {
    let img = FirmwareImage::from_file(path).map_err(|e| format!("{e:#}"))?;
    let opts = FlashOptions {
        allow_downgrade: true,
        allow_reinstall: true,
        reenum_timeout: Duration::from_secs(2),
        poll_interval: Duration::from_millis(5),
    };
    let mut lines = Vec::new();

    for bs in [512u16, 1024u16] {
        let mut sim = SimulatedXdm100::new("SIM-XDM100", Firmware(0x0100), bs, 256);
        let outcome = flash(&mut sim, &img, &opts, |_| {}).map_err(|e| format!("{e:#}"))?;
        if &sim.flash_memory()[..img.bytes().len()] != img.bytes() {
            return Err(format!("flash memory mismatch at block size {bs}"));
        }
        lines.push(format!(
            "PASS clean upgrade (block_size={bs}): {} -> {} ({} blocks, verified byte-for-byte)",
            outcome.previous_version.unwrap_or(Firmware(0x0100)),
            outcome.new_version,
            outcome.blocks_written
        ));
    }

    let mut sim = SimulatedXdm100::new("SIM-RECOVER", Firmware(0x0100), 512, 256)
        .with_fault(Fault::DisconnectOnProgram(7));
    if flash(&mut sim, &img, &opts, |_| {}).is_ok() {
        return Err("mid-flash disconnect did not trigger an error".into());
    }
    sim.clear_faults();
    sim.reconnect_bootloader();
    let rec = flash(&mut sim, &img, &opts, |_| {}).map_err(|e| format!("{e:#}"))?;
    if !rec.recovered_from_bootloader || &sim.flash_memory()[..img.bytes().len()] != img.bytes() {
        return Err("bootloader recovery verification failed".into());
    }
    lines.push(format!(
        "PASS mid-flash USB disconnect + bootloader recovery -> {}",
        rec.new_version
    ));

    let mut wrong = SimulatedXdm100::new("SIM-A", Firmware(0x0100), 512, 256)
        .with_fault(Fault::WrongSerialInBootloader("SIM-B".into()));
    if flash(&mut wrong, &img, &opts, |_| {}).is_ok() {
        return Err("serial mismatch was not rejected".into());
    }
    lines.push("PASS serial-number mismatch rejection (zero hardware touched)".into());

    Ok(FirmwareReport {
        path: path.to_path_buf(),
        summary: img.summary,
        simulation_lines: lines,
        simulated_ok: true,
    })
}
