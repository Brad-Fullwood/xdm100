//! The one button update: download, check, stop the service, write the firmware, start the service.
//!
//! The command runs as two processes. The first downloads and checks. It then starts the second one
//! under `systemd-inhibit`, which keeps the computer awake while the second one writes to the mic.
//! Neither stops when the window that started them is closed.
use crate::{
    download::{self, FetchProgress, LATEST},
    flasher::{self, FlashOptions, FlashOutcome, Stage, TooLarge, flash},
    image::FirmwareImage,
    preflight::{self, Check, preflight},
    protocol::{APP_PID, BOOTLOADER_PID},
    simulator::{PacedXdm100, SimulatedXdm100, synthetic_image},
    transport::{Bus, DeviceBusy, HidrawBus},
};
use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use std::{
    fs::File,
    io::Write,
    os::unix::process::CommandExt,
    path::PathBuf,
    process::{Command, Stdio},
    time::Duration,
};
use xdm100_core::protocol::Firmware;

const SERVICE: &str = "xdm100.service";
/// The worker printed its last line and it was an error. Other codes mean that it did not get so far.
const EXIT_REPORTED: i32 = 3;
const DOWNLOAD_SHARE: u32 = 30;
/// The lid has a lock of its own: logind suspends on a closed lid in spite of a sleep lock.
const INHIBIT: [&str; 4] = [
    "--what=sleep:shutdown:idle:handle-lid-switch",
    "--mode=block",
    "--who=XDM-100",
    "--why=The microphone is being updated",
];

#[derive(Debug, Serialize)]
struct Line<'a> {
    stage: &'a str,
    percent: u8,
    message: &'a str,
    done: bool,
    error: Option<&'a str>,
}

/// Prints progress. Write errors are ignored, because the reader may be gone.
struct Output {
    json: bool,
    stage: &'static str,
    percent: u8,
}

impl Output {
    fn new(json: bool) -> Self {
        Self {
            json,
            stage: "check",
            percent: 0,
        }
    }

    fn print(&self, message: &str, done: bool, error: Option<&str>) {
        let line = Line {
            stage: self.stage,
            percent: self.percent,
            message,
            done,
            error,
        };
        let text = if self.json {
            serde_json::to_string(&line).unwrap_or_default()
        } else {
            format!("[{:3}%] {}", line.percent, error.unwrap_or(message))
        };
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "{text}");
        let _ = out.flush();
    }

    fn step(&mut self, stage: &'static str, percent: u8, message: &str) {
        self.stage = stage;
        self.percent = percent;
        self.print(message, false, None);
    }

    /// Print the last line. Returns whether the work succeeded.
    fn finish(&mut self, result: Result<String>) -> bool {
        match result {
            Ok(message) => {
                self.stage = "done";
                self.percent = 100;
                self.print(&message, true, None);
                true
            }
            Err(error) => {
                // The window gets the sentence, the log gets the causes.
                let _ = writeln!(std::io::stderr(), "{error:#}");
                self.print("The update did not finish", true, Some(&error.to_string()));
                false
            }
        }
    }
}

#[derive(Serialize)]
struct Status {
    connected: Option<String>,
    update_mode: bool,
    latest: String,
    cached: bool,
    newer_untested: bool,
    checks: Vec<Check>,
}

/// `firmware check`: prints one line and does not use the network.
pub fn check(json: bool) {
    let devices = HidrawBus.enumerate().unwrap_or_default();
    let status = Status {
        connected: devices
            .iter()
            .find(|d| d.pid == APP_PID)
            .map(|d| d.firmware.to_string()),
        update_mode: devices.iter().any(|d| d.pid == BOOTLOADER_PID),
        latest: LATEST.to_string(),
        cached: download::cached().is_some(),
        // Only a download can tell. `fetch` reports it as its error.
        newer_untested: false,
        checks: preflight(),
    };
    let text = if json {
        serde_json::to_string(&status)
    } else {
        serde_json::to_string_pretty(&status)
    };
    let _ = writeln!(std::io::stdout(), "{}", text.unwrap_or_default());
}

/// `firmware fetch`. Returns whether it succeeded.
pub fn fetch(json: bool) -> bool {
    let mut out = Output::new(json);
    let result = fetch_with(&mut out, 100);
    out.finish(result.map(|_| format!("Firmware {LATEST} is ready to install")))
}

/// `firmware install-rules`. Returns whether it succeeded.
pub fn install_rules(json: bool) -> bool {
    let mut out = Output::new(json);
    out.stage = "permission";
    let result = preflight::install_rules();
    out.finish(result.map(|()| "This computer can now update the microphone".into()))
}

fn fetch_with(out: &mut Output, share: u32) -> Result<PathBuf> {
    out.step("download", 0, "Getting the firmware from RØDE");
    download::fetch(&mut |p: FetchProgress| {
        let percent = u32::from(p.percent) * share / 100;
        out.step("download", percent as u8, &p.message);
    })
}

/// `firmware update`. Returns whether it succeeded.
pub fn run(json: bool, simulate: bool, yes: bool) -> bool {
    let mut out = Output::new(json);
    let command = match prepare(&mut out, simulate, yes) {
        Ok(Next::Install(command)) => command,
        Ok(Next::Nothing(message)) => return out.finish(Ok(message)),
        Err(error) => return out.finish(Err(error)),
    };
    let mut command = *command;
    ignore_signals();
    // Its own process group, so that Ctrl-C and a closed terminal do not reach it.
    let status = command.process_group(0).stdin(Stdio::null()).status();
    match status.as_ref().map(|s| s.code()) {
        Ok(Some(0)) => true,
        Ok(Some(EXIT_REPORTED)) => false,
        _ => {
            if !simulate {
                systemctl("start");
            }
            out.finish(Err(anyhow::anyhow!(
                "The update stopped unexpectedly, so leave the microphone plugged in and start the \
                 update again"
            )))
        }
    }
}

enum Next {
    Install(Box<Command>),
    Nothing(String),
}

fn prepare(out: &mut Output, simulate: bool, yes: bool) -> Result<Next> {
    ensure!(
        simulate || yes,
        "Nothing was changed, because updating the microphone needs a confirmation (--yes)"
    );
    if simulate {
        for step in 0..=5u8 {
            out.step(
                "download",
                step * 6,
                &format!("Downloading from RØDE, {} of 59 MB", step * 11),
            );
            std::thread::sleep(Duration::from_millis(150));
        }
    } else {
        if let Some(message) = already_current(&HidrawBus.enumerate()?) {
            return Ok(Next::Nothing(message));
        }
        fetch_with(out, DOWNLOAD_SHARE)?;
    }

    out.step("check", 32, "Checking the microphone and this computer");
    if !simulate {
        let failed: Vec<String> = preflight()
            .into_iter()
            .filter(|c| !c.ok)
            .map(|c| c.detail)
            .collect();
        ensure!(failed.is_empty(), "{}", failed.join(" "));
    }

    let exe = std::env::current_exe().context("find this program's own file")?;
    let can_inhibit = Command::new("systemd-inhibit")
        .args(INHIBIT)
        .arg("true")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    let mut command = if can_inhibit {
        let mut command = Command::new("systemd-inhibit");
        command.args(INHIBIT).arg(exe);
        command
    } else if simulate {
        Command::new(exe)
    } else {
        bail!("Nothing was changed, because this computer could not be kept awake for the update");
    };
    command.args(["firmware", "update-worker"]);
    if out.json {
        command.arg("--json");
    }
    command.arg(if simulate { "--simulate" } else { "--yes" });
    Ok(Next::Install(Box::new(command)))
}

fn already_current(devices: &[crate::transport::DeviceInfo]) -> Option<String> {
    match devices {
        [mic] if mic.pid == APP_PID && mic.firmware >= LATEST => Some(format!(
            "The microphone already has version {}, so there is nothing to update",
            mic.firmware
        )),
        _ => None,
    }
}

/// The second process. Started by [`run`]. Returns the exit code.
pub fn worker(json: bool, simulate: bool, yes: bool) -> i32 {
    ignore_signals();
    // systemd-inhibit asks the kernel to end its child when it ends itself. The write must go on.
    let _ = rustix::process::set_parent_process_death_signal(None);
    let mut out = Output::new(json);
    out.stage = "prepare";
    out.percent = 35;
    let result = if simulate {
        simulated_update(&mut out)
    } else if yes {
        real_update(&mut out)
    } else {
        Err(anyhow::anyhow!("Updating the microphone needs --yes"))
    };
    if out.finish(result) { 0 } else { EXIT_REPORTED }
}

fn simulated_update(out: &mut Output) -> Result<String> {
    let image = match download::cached() {
        Some(path) => download::load(&path)?,
        None => synthetic_image(LATEST, 37_888),
    };
    let mic = SimulatedXdm100::new("SIMULATED", Firmware(0x0100), 1024, 46);
    let outcome = install(&mut PacedXdm100(mic), &image, out, || Ok(()))?;
    Ok(updated(&outcome))
}

fn real_update(out: &mut Output) -> Result<String> {
    let _lock = update_lock()?;
    let path = download::cached().context("The downloaded firmware is missing")?;
    let image = download::load(&path).context("The downloaded firmware is damaged")?;
    let mut started = true;
    let result = with_service_stopped(
        |action| {
            let ok = systemctl(action);
            if action == "start" {
                started = ok;
            }
            ok
        },
        |stop| install(&mut HidrawBus, &image, out, stop),
    );
    let mut message = updated(&result?);
    if !started {
        message += ", but the XDM-100 service did not start, so log out and in again";
    }
    Ok(message)
}

fn updated(outcome: &FlashOutcome) -> String {
    format!("The microphone now has version {}", outcome.new_version)
}

/// Two updates at the same time would each restart the mic under the other one.
fn update_lock() -> Result<File> {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").context("XDG_RUNTIME_DIR is not set")?;
    let file = File::create(PathBuf::from(dir).join("xdm100-firmware.lock"))
        .context("create the update lock")?;
    rustix::fs::flock(&file, rustix::fs::FlockOperation::NonBlockingLockExclusive)
        .context("Another update is already running")?;
    Ok(file)
}

fn systemctl(action: &str) -> bool {
    Command::new("systemctl")
        .args(["--user", action, SERVICE])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .status()
        // 5: this unit is not installed, so there is nothing to stop.
        .is_ok_and(|s| s.success() || (action == "stop" && s.code() == Some(5)))
}

/// Runs `work`, which stops the service through its argument, and starts the service again however
/// `work` ends, a panic included.
fn with_service_stopped<T>(
    mut control: impl FnMut(&str) -> bool,
    work: impl FnOnce(&mut dyn FnMut() -> Result<()>) -> Result<T>,
) -> Result<T> {
    struct StartAgain<F: FnMut(&str) -> bool>(F);
    impl<F: FnMut(&str) -> bool> Drop for StartAgain<F> {
        fn drop(&mut self) {
            (self.0)("start");
        }
    }
    let service = StartAgain(&mut control);
    work(&mut || {
        ensure!(
            (service.0)("stop"),
            "Nothing was changed, because the XDM-100 service could not be stopped"
        );
        Ok(())
    })
}

fn install<B: Bus>(
    bus: &mut B,
    image: &FirmwareImage,
    out: &mut Output,
    mut stop_service: impl FnMut() -> Result<()>,
) -> Result<FlashOutcome> {
    out.step("prepare", 35, "Getting the microphone ready");
    let mut tries = 0;
    loop {
        stop_service()?;
        match flash(bus, image, &FlashOptions::default(), |p| report(out, &p)) {
            // The window starts the service when it finds it stopped. If the service got to the mic
            // first, nothing has been sent yet and it can be stopped again.
            Err(error) if error.is::<DeviceBusy>() && tries < 5 => {
                tries += 1;
                bus.sleep(Duration::from_millis(200));
            }
            Err(error) => {
                let message = explain(bus, &error);
                return Err(error.context(message));
            }
            Ok(outcome) => return Ok(outcome),
        }
    }
}

fn report(out: &mut Output, p: &flasher::Progress) {
    match p.stage {
        // The last line is printed once the service runs again.
        Stage::Validating | Stage::Done => {}
        Stage::EnteringBootloader | Stage::WaitingForBootloader => {
            out.step("prepare", 37, "Restarting the microphone in update mode");
        }
        Stage::QueryingBootloader => out.step("prepare", 39, "Talking to the microphone"),
        Stage::Flashing => {
            let part = u32::from(p.block) + 1;
            let percent = 40 + 50 * u32::from(p.block) / u32::from(p.total_blocks.max(1));
            out.step(
                "write",
                percent as u8,
                &format!("Writing part {part} of {}", p.total_blocks),
            );
        }
        Stage::Rebooting => out.step("restart", 92, "Restarting the microphone"),
        Stage::Verifying => out.step("verify", 96, "Checking the new version"),
    }
}

/// Say what state the mic is in and what to do about it.
fn explain<B: Bus>(bus: &mut B, error: &anyhow::Error) -> String {
    if error.is::<DeviceBusy>() {
        return "Another program is using the microphone, so close it and try again".into();
    }
    if let Some(too_large) = error.downcast_ref::<TooLarge>() {
        return too_large.to_string();
    }
    let devices = bus.enumerate().unwrap_or_default();
    if devices.iter().any(|d| d.pid == BOOTLOADER_PID) {
        "The update stopped before it finished and the microphone is waiting in update mode, so \
         leave it plugged in and start the update again"
            .into()
    } else if let Some(mic) = devices.iter().find(|d| d.pid == APP_PID) {
        format!(
            "The update did not go through and the microphone still has version {}, so try again",
            mic.firmware
        )
    } else {
        "The computer lost contact with the microphone, so unplug it, plug it in again and start \
         the update again"
            .into()
    }
}

/// Closing the window or the terminal must not end the program while it writes to the mic. Rust
/// already ignores SIGPIPE.
fn ignore_signals() {
    for signal in [libc::SIGHUP, libc::SIGINT, libc::SIGTERM] {
        // SAFETY: SIG_IGN installs no handler, so no code of ours runs in signal context.
        unsafe { libc::signal(signal, libc::SIG_IGN) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::simulator::{Fault, Mode};
    use std::cell::RefCell;

    #[test]
    fn the_service_starts_again_after_success_error_and_panic() {
        let calls = RefCell::new(vec![]);
        let control = |action: &str| {
            calls.borrow_mut().push(action.to_owned());
            true
        };
        with_service_stopped(control, |stop| stop()).unwrap();
        assert_eq!(calls.take(), ["stop", "start"]);

        let failed: Result<()> = with_service_stopped(control, |stop| {
            stop()?;
            bail!("the write failed")
        });
        assert!(failed.is_err());
        assert_eq!(calls.take(), ["stop", "start"]);

        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            with_service_stopped(control, |stop| -> Result<()> {
                stop()?;
                panic!("expected by this test")
            })
        }));
        assert!(panicked.is_err());
        assert_eq!(calls.take(), ["stop", "start"]);

        let refused: Result<()> = with_service_stopped(
            |action| {
                calls.borrow_mut().push(action.to_owned());
                action != "stop"
            },
            |stop| stop(),
        );
        assert!(refused.unwrap_err().to_string().contains("could not be stopped"));
        assert_eq!(calls.take(), ["stop", "start"]);
    }

    #[test]
    fn an_interrupted_update_is_explained_and_then_finished() {
        let image = synthetic_image(LATEST, 4096);
        let mut mic = SimulatedXdm100::new("SIM", Firmware(0x0100), 1024, 64)
            .with_fault(Fault::RefuseProgram(2));
        let mut out = Output::new(true);
        let error = install(&mut mic, &image, &mut out, || Ok(())).unwrap_err();
        assert!(error.to_string().contains("waiting in update mode"));
        assert_eq!((out.stage, mic.mode()), ("write", Mode::Bootloader));

        mic.clear_faults();
        let outcome = install(&mut mic, &image, &mut out, || Ok(())).unwrap();
        assert!(outcome.recovered_from_bootloader);
        assert_eq!(outcome.new_version, LATEST);
    }

    /// A bus on which the service has the mic open for the first `busy` tries.
    struct Contended {
        mic: SimulatedXdm100,
        busy: u32,
    }

    impl Bus for Contended {
        type Handle = <SimulatedXdm100 as Bus>::Handle;

        fn enumerate(&mut self) -> Result<Vec<crate::transport::DeviceInfo>> {
            self.mic.enumerate()
        }

        fn open(&mut self, info: &crate::transport::DeviceInfo) -> Result<Self::Handle> {
            if self.busy > 0 {
                self.busy -= 1;
                return Err(std::io::Error::other("lock is held")).context(DeviceBusy);
            }
            self.mic.open(info)
        }

        fn sleep(&mut self, duration: Duration) {
            self.mic.sleep(duration);
        }
    }

    #[test]
    fn a_service_that_was_started_again_is_stopped_again() {
        let image = synthetic_image(LATEST, 4096);
        let mut stops = 0;
        let mut bus = Contended {
            mic: SimulatedXdm100::new("SIM", Firmware(0x0100), 1024, 64),
            busy: 2,
        };
        let mut out = Output::new(true);
        install(&mut bus, &image, &mut out, || {
            stops += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!(stops, 3);

        bus.busy = 100;
        bus.mic = SimulatedXdm100::new("SIM", Firmware(0x0100), 1024, 64);
        let error = install(&mut bus, &image, &mut out, || Ok(())).unwrap_err();
        assert!(error.to_string().contains("Another program"));
        assert!(bus.mic.transcript().is_empty());
    }

    #[test]
    fn a_real_update_needs_a_confirmation() {
        let mut out = Output::new(true);
        let refused = prepare(&mut out, false, false);
        assert!(refused.is_err_and(|e| e.to_string().contains("--yes")));
        assert_eq!(out.percent, 0);
    }
}
