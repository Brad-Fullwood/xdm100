//! The mic's hidraw node.
use crate::protocol::{Command, Firmware, PRODUCT, VENDOR};
use anyhow::{Context, Result, bail};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use std::{
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const REPLY_TIMEOUT: Duration = Duration::from_millis(250);

pub struct Mic {
    file: File,
    pub firmware: Firmware,
}

/// The hidraw node and USB device folder of a connected XDM-100.
fn find() -> Option<(PathBuf, PathBuf)> {
    let id = format!("HID_ID=0003:{VENDOR:08X}:{PRODUCT:08X}");
    fs::read_dir("/sys/class/hidraw")
        .ok()?
        .flatten()
        .find_map(|entry| {
            let hid = entry.path().join("device");
            let uevent = fs::read_to_string(hid.join("uevent")).ok()?;
            if !uevent.lines().any(|line| line == id) {
                return None;
            }
            // <usb device>/<interface>/<hid device>
            let usb = fs::canonicalize(hid).ok()?.parent()?.parent()?.to_owned();
            Some((Path::new("/dev").join(entry.file_name()), usb))
        })
}

impl Mic {
    /// `None` when no XDM-100 is plugged in.
    pub fn open() -> Result<Option<Self>> {
        let Some((node, usb)) = find() else {
            return Ok(None);
        };
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(rustix::fs::OFlags::NONBLOCK.bits() as i32)
            .open(&node)
            .with_context(|| {
                format!(
                    "open {} (is udev/70-rode-xdm100.rules installed?)",
                    node.display()
                )
            })?;
        // Replies carry no request number, so a second program would take answers meant for this one.
        rustix::fs::flock(&file, rustix::fs::FlockOperation::NonBlockingLockExclusive)
            .context("another program is using the mic")?;
        let bcd = fs::read_to_string(usb.join("bcdDevice")).context("read the firmware version")?;
        let firmware =
            Firmware(u16::from_str_radix(bcd.trim(), 16).context("read the firmware version")?);
        Ok(Some(Self { file, firmware }))
    }

    fn read_report(&mut self, wait: Duration) -> Result<Option<Vec<u8>>> {
        let timeout = Timespec {
            tv_sec: wait.as_secs() as _,
            tv_nsec: wait.subsec_nanos() as _,
        };
        let mut fds = [PollFd::new(&self.file, PollFlags::IN)];
        poll(&mut fds, Some(&timeout))?;
        let mut buf = [0; 64];
        match self.file.read(&mut buf) {
            Ok(0) => bail!("the mic was unplugged"),
            Ok(n) => Ok(Some(buf[..n].to_vec())),
            Err(e) if e.kind() == ErrorKind::WouldBlock => Ok(None),
            Err(e) => Err(e).context("read from the mic"),
        }
    }

    /// Send a command and return its reply data.
    pub fn ask(&mut self, command: &Command) -> Result<Vec<u8>> {
        while self.read_report(Duration::ZERO)?.is_some() {}
        // Now and then the mic takes nothing for the five seconds the kernel waits, and takes the next one at once.
        // A busy computer can also miss the time for an answer. One silence is no reason to call the mic unplugged,
        // and asking or setting the same thing twice does no harm.
        for _ in 0..2 {
            match self.file.write_all(command.bytes()) {
                Err(e) if e.kind() == ErrorKind::TimedOut => self.file.write_all(command.bytes()),
                done => done,
            }
            .context("write to the mic")?;
            let end = Instant::now() + REPLY_TIMEOUT;
            loop {
                let left = end.saturating_duration_since(Instant::now());
                if let Some(report) = self.read_report(left)?
                    && let Some(reply) = command.reply(&report)
                {
                    return Ok(reply?.to_vec());
                }
                if left.is_zero() {
                    break;
                }
            }
        }
        bail!("no reply from the mic")
    }
}
