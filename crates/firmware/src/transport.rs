//! Transport abstraction for HID devices: real Linux `hidraw` or simulated XDM-100.
use crate::{
    image::FirmwareImage,
    protocol::{APP_PID, APP_VID, BOOTLOADER_PID, REPORT_DATA},
};
use anyhow::{Context, Result, bail, ensure};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use std::{
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use xdm100_core::protocol::Firmware;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceInfo {
    pub pid: u16,
    pub serial: String,
    pub firmware: Firmware,
    /// Payload size (excluding report ID) of output report 3 if present in the HID descriptor.
    pub report3_payload_len: usize,
    pub node: PathBuf,
}

pub trait DeviceHandle {
    fn info(&self) -> &DeviceInfo;
    fn write_report(&mut self, report: &[u8]) -> Result<()>;
    fn read_report(&mut self, timeout: Duration) -> Result<Option<Vec<u8>>>;
}

pub trait Bus {
    type Handle: DeviceHandle;

    fn enumerate(&mut self) -> Result<Vec<DeviceInfo>>;
    fn open(&mut self, info: &DeviceInfo) -> Result<Self::Handle>;
    fn sleep(&mut self, duration: Duration);

    /// Called before anything is sent. An error stops the update while the mic is untouched.
    fn check_ready(&self, _image: &FirmwareImage) -> Result<()> {
        Ok(())
    }
}

/// Another program has the mic open.
#[derive(Debug)]
pub struct DeviceBusy;

impl std::fmt::Display for DeviceBusy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("another program is using the mic (stop xdm100.service first)")
    }
}

/// Real Linux `hidraw` bus. Only constructed when performing a real confirmed hardware update.
pub struct HidrawBus;

pub struct HidrawHandle {
    file: File,
    info: DeviceInfo,
}

impl DeviceHandle for HidrawHandle {
    fn info(&self) -> &DeviceInfo {
        &self.info
    }

    fn write_report(&mut self, report: &[u8]) -> Result<()> {
        self.file
            .write_all(report)
            .context("write HID report to device")
    }

    fn read_report(&mut self, timeout: Duration) -> Result<Option<Vec<u8>>> {
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let ts = Timespec {
                tv_sec: left.as_secs() as _,
                tv_nsec: left.subsec_nanos() as _,
            };
            let mut fds = [PollFd::new(&self.file, PollFlags::IN)];
            match poll(&mut fds, Some(&ts)) {
                // A signal arrived. Wait again for the time that is left.
                Err(rustix::io::Errno::INTR) => continue,
                result => result?,
            };
            let mut buf = [0u8; 64];
            match self.file.read(&mut buf) {
                Ok(0) => bail!("device was disconnected"),
                Ok(n) => return Ok(Some(buf[..n].to_vec())),
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    if left.is_zero() {
                        return Ok(None);
                    }
                }
                Err(e) => return Err(e).context("read HID report from device"),
            }
        }
    }
}

impl Bus for HidrawBus {
    type Handle = HidrawHandle;

    fn enumerate(&mut self) -> Result<Vec<DeviceInfo>> {
        let mut found = vec![];
        let Ok(entries) = fs::read_dir("/sys/class/hidraw") else {
            return Ok(found);
        };
        for entry in entries.flatten() {
            let hid = entry.path().join("device");
            let Ok(uevent) = fs::read_to_string(hid.join("uevent")) else {
                continue;
            };
            let pid = if uevent
                .lines()
                .any(|l| l == format!("HID_ID=0003:{APP_VID:08X}:{APP_PID:08X}"))
            {
                APP_PID
            } else if uevent
                .lines()
                .any(|l| l == format!("HID_ID=0003:{APP_VID:08X}:{BOOTLOADER_PID:08X}"))
            {
                BOOTLOADER_PID
            } else {
                continue;
            };
            let Ok(canon) = fs::canonicalize(&hid) else {
                continue;
            };
            let Some(usb) = canon.parent().and_then(Path::parent) else {
                continue;
            };
            let serial = fs::read_to_string(usb.join("serial"))
                .unwrap_or_default()
                .trim()
                .to_owned();
            let bcd = fs::read_to_string(usb.join("bcdDevice")).unwrap_or_default();
            let firmware = Firmware(u16::from_str_radix(bcd.trim(), 16).unwrap_or(0));
            let report3_payload_len = fs::read(hid.join("report_descriptor"))
                .ok()
                .and_then(|desc| output_report_len(&desc, REPORT_DATA))
                .unwrap_or(0);
            found.push(DeviceInfo {
                pid,
                serial,
                firmware,
                report3_payload_len,
                node: Path::new("/dev").join(entry.file_name()),
            });
        }
        Ok(found)
    }

    fn open(&mut self, info: &DeviceInfo) -> Result<Self::Handle> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(rustix::fs::OFlags::NONBLOCK.bits() as i32)
            .open(&info.node)
            .with_context(|| format!("open {}", info.node.display()))?;
        rustix::fs::flock(&file, rustix::fs::FlockOperation::NonBlockingLockExclusive)
            .context(DeviceBusy)?;
        Ok(HidrawHandle {
            file,
            info: info.clone(),
        })
    }

    fn sleep(&mut self, duration: Duration) {
        std::thread::sleep(duration);
    }

    /// In update mode the mic is a different USB product. Without a udev rule for it the update
    /// would stop halfway, with the mic waiting and no permission to write to it.
    fn check_ready(&self, image: &FirmwareImage) -> Result<()> {
        ensure!(
            crate::download::is_known(image),
            "this is not a firmware file this app has been tested with, so it is not written to \
             the mic"
        );
        ensure!(
            crate::preflight::update_rule_installed(),
            "the system rule for update mode (19f7:0034) is missing. \
             Install udev/70-rode-xdm100.rules before updating"
        );
        Ok(())
    }
}

/// Minimal HID report descriptor scanner to find the byte size of an Output report by Report ID.
pub fn output_report_len(desc: &[u8], target_id: u8) -> Option<usize> {
    let mut i = 0;
    let mut report_size: usize = 0;
    let mut report_count: usize = 0;
    let mut current_id: u8 = 0;
    let mut bits_for_target: usize = 0;
    let mut saw_target = false;

    while i < desc.len() {
        let prefix = desc[i];
        i += 1;
        if prefix == 0xfe {
            // Long item
            let len = *desc.get(i)? as usize;
            i = i.checked_add(2 + len)?;
            continue;
        }
        let size = match prefix & 0x03 {
            3 => 4,
            n => n as usize,
        };
        let tag = prefix & 0xfc;
        let data = desc.get(i..i + size)?;
        i += size;
        let val = data
            .iter()
            .enumerate()
            .fold(0u32, |acc, (idx, &b)| acc | ((b as u32) << (idx * 8)));

        match tag {
            0x74 => report_size = val as usize,  // Report Size
            0x94 => report_count = val as usize, // Report Count
            0x84 => current_id = val as u8,      // Report ID
            0x90 => {
                // Output item
                if current_id == target_id {
                    saw_target = true;
                    bits_for_target += report_size * report_count;
                }
            }
            _ => {}
        }
    }
    saw_target.then_some(bits_for_target / 8)
}
