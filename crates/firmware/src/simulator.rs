//! High-fidelity simulated RØDE XDM-100 (normal + bootloader modes) with fault injection
//! and full HID wire transcript recording for pre-hardware testing.
use crate::{
    image::FirmwareImage,
    protocol::{
        APP_PID, BOOTLOADER_PID, CMD_ERASE, CMD_INFO, CMD_PROGRAM_ACK, CMD_REBOOT, REPORT_CMD,
        REPORT_DATA, REPORT_IN, STATUS_ACCEPTED,
    },
    transport::{Bus, DeviceHandle, DeviceInfo},
};
use anyhow::{Result, bail, ensure};
use std::{
    cell::RefCell,
    collections::VecDeque,
    path::PathBuf,
    rc::Rc,
    time::Duration,
};
use xdm100_core::protocol::Firmware;

/// The length of the 1.1.0 image. UNIFY writes nothing after it, so the simulated mic refuses to.
pub const APP_BYTES: usize = 37_888;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Mode {
    App,
    Bootloader,
    Disconnected,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fault {
    DisconnectOnErase(u16),
    DisconnectOnProgram(u16),
    RefuseInfo,
    RefuseErase(u16),
    RefuseProgram(u16),
    TimeoutOnCmd(u8),
    WrongSerialInBootloader(String),
    StallBootloaderReenum,
    StallAppReenum,
    ZeroBlockSize,
    /// Refuse an erase or program of `block`, or lose its reply, `times` times and then recover.
    Passing {
        cmd: u8,
        block: u16,
        times: u8,
        lost: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WireEvent {
    Out { pid: u16, report: Vec<u8> },
    In { pid: u16, report: Vec<u8> },
}

struct SimInner {
    serial: String,
    bootloader_serial: String,
    mode: Mode,
    app_version: Firmware,
    bootloader_version: Firmware,
    block_size: u16,
    max_blocks: u16,
    report3_payload_len: usize,
    flash: Vec<u8>,
    erased_block: Option<u16>,
    /// Delay ticks remaining before a rebooted device appears on the bus.
    reenum_ticks: u32,
    pending_mode: Option<Mode>,
    faults: Vec<Fault>,
    transcript: Vec<WireEvent>,
}

impl SimInner {
    fn current_info(&self) -> Option<DeviceInfo> {
        if self.reenum_ticks > 0 {
            return None;
        }
        match self.mode {
            Mode::App => Some(DeviceInfo {
                pid: APP_PID,
                serial: self.serial.clone(),
                firmware: self.app_version,
                report3_payload_len: 0,
                node: PathBuf::from("/dev/sim-xdm100-app"),
            }),
            Mode::Bootloader => Some(DeviceInfo {
                pid: BOOTLOADER_PID,
                serial: self.bootloader_serial.clone(),
                firmware: self.bootloader_version,
                report3_payload_len: self.report3_payload_len,
                node: PathBuf::from("/dev/sim-xdm100-bl"),
            }),
            Mode::Disconnected => None,
        }
    }

    fn has_fault(&self, target: &Fault) -> bool {
        self.faults.iter().any(|f| f == target)
    }

    /// Uses up one `Passing` fault. Returns whether the reply is lost.
    fn take_passing(&mut self, wanted_cmd: u8, wanted_block: u16) -> Option<bool> {
        self.faults.iter_mut().find_map(|f| match f {
            Fault::Passing {
                cmd,
                block,
                times,
                lost,
            } if *cmd == wanted_cmd && *block == wanted_block && *times > 0 => {
                *times -= 1;
                Some(*lost)
            }
            _ => None,
        })
    }

    fn try_boot_flash(&mut self) -> bool {
        // Trim trailing 0xFF flash padding only as far as needed for header validation:
        // STM32 bootloader verifies the Cortex-M vector table and header magic at 0x20.
        if self.flash.len() < 0x40 {
            return false;
        }
        // Validate SP, reset vector, and version magic at 0x20..0x24.
        let sp = u32::from_le_bytes(self.flash[0..4].try_into().unwrap());
        let reset = u32::from_le_bytes(self.flash[4..8].try_into().unwrap());
        let ver_word = u32::from_le_bytes(self.flash[0x20..0x24].try_into().unwrap());
        if !(0x2000_0000..=0x2008_0000).contains(&sp) || sp % 4 != 0 {
            return false;
        }
        if !(0x0800_4000..0x0810_0000).contains(&reset) || (reset & 1) == 0 {
            return false;
        }
        if (ver_word >> 16) as u16 != 0xfeef {
            return false;
        }
        self.app_version = Firmware((ver_word & 0xffff) as u16);
        true
    }
}

pub struct SimulatedXdm100 {
    inner: Rc<RefCell<SimInner>>,
}

impl SimulatedXdm100 {
    pub fn new(serial: &str, version: Firmware, block_size: u16, max_blocks: u16) -> Self {
        let flash_bytes = block_size as usize * max_blocks as usize;
        Self {
            inner: Rc::new(RefCell::new(SimInner {
                serial: serial.to_owned(),
                bootloader_serial: serial.to_owned(),
                mode: Mode::App,
                app_version: version,
                bootloader_version: Firmware(0x0100),
                block_size,
                max_blocks,
                report3_payload_len: block_size as usize,
                flash: vec![0xff; flash_bytes],
                erased_block: None,
                reenum_ticks: 0,
                pending_mode: None,
                faults: vec![],
                transcript: vec![],
            })),
        }
    }

    pub fn in_bootloader(self) -> Self {
        self.inner.borrow_mut().mode = Mode::Bootloader;
        self
    }

    pub fn with_fault(self, fault: Fault) -> Self {
        {
            let mut inner = self.inner.borrow_mut();
            if let Fault::WrongSerialInBootloader(ref s) = fault {
                inner.bootloader_serial = s.clone();
            }
            inner.faults.push(fault);
        }
        self
    }

    pub fn with_report3_len(self, len: usize) -> Self {
        self.inner.borrow_mut().report3_payload_len = len;
        self
    }

    pub fn clear_faults(&mut self) {
        let mut inner = self.inner.borrow_mut();
        inner.faults.clear();
        inner.bootloader_serial = inner.serial.clone();
    }

    pub fn reconnect_bootloader(&mut self) {
        let mut inner = self.inner.borrow_mut();
        inner.mode = Mode::Bootloader;
        inner.reenum_ticks = 0;
        inner.pending_mode = None;
    }

    pub fn mode(&self) -> Mode {
        self.inner.borrow().mode.clone()
    }

    pub fn flash_memory(&self) -> Vec<u8> {
        self.inner.borrow().flash.clone()
    }

    pub fn transcript(&self) -> Vec<WireEvent> {
        self.inner.borrow().transcript.clone()
    }
}

pub struct SimHandle {
    inner: Rc<RefCell<SimInner>>,
    info: DeviceInfo,
    inbox: VecDeque<Vec<u8>>,
}

impl DeviceHandle for SimHandle {
    fn info(&self) -> &DeviceInfo {
        &self.info
    }

    fn write_report(&mut self, report: &[u8]) -> Result<()> {
        let mut inner = self.inner.borrow_mut();
        ensure!(
            inner.mode != Mode::Disconnected && inner.reenum_ticks == 0,
            "simulated device is disconnected"
        );
        inner.transcript.push(WireEvent::Out {
            pid: self.info.pid,
            report: report.to_vec(),
        });

        let report_id = *report.first().unwrap_or(&0);
        match (self.info.pid, report_id) {
            (APP_PID, REPORT_CMD) => {
                let cmd = *report.get(1).unwrap_or(&0);
                if cmd == CMD_REBOOT {
                    inner.mode = Mode::Disconnected;
                    if !inner.has_fault(&Fault::StallBootloaderReenum) {
                        inner.pending_mode = Some(Mode::Bootloader);
                        inner.reenum_ticks = 2;
                    }
                    return Ok(());
                }
                bail!("unexpected app-mode report 2 command 0x{cmd:02x}");
            }
            (BOOTLOADER_PID, REPORT_CMD) => {
                let cmd = *report.get(1).unwrap_or(&0);
                if inner.has_fault(&Fault::TimeoutOnCmd(cmd)) {
                    return Ok(());
                }
                match cmd {
                    CMD_INFO => {
                        let mut reply = vec![0u8; 10];
                        reply[0] = REPORT_IN;
                        reply[1] = CMD_INFO;
                        if inner.has_fault(&Fault::RefuseInfo) {
                            reply[2] = b'N';
                        } else {
                            reply[2] = STATUS_ACCEPTED;
                            let v = inner.bootloader_version.0;
                            reply[3] = (v & 0xff) as u8;
                            reply[4] = (v >> 8) as u8;
                            let bs = if inner.has_fault(&Fault::ZeroBlockSize) {
                                0
                            } else {
                                inner.block_size
                            };
                            reply[5..7].copy_from_slice(&bs.to_le_bytes());
                            reply[7..9].copy_from_slice(&inner.max_blocks.to_le_bytes());
                        }
                        inner.transcript.push(WireEvent::In {
                            pid: BOOTLOADER_PID,
                            report: reply.clone(),
                        });
                        self.inbox.push_back(reply);
                    }
                    CMD_ERASE => {
                        let block = u16::from_le_bytes([report[2], report[3]]);
                        if inner.has_fault(&Fault::DisconnectOnErase(block)) {
                            inner.mode = Mode::Disconnected;
                            bail!("simulated USB disconnect during erase of block {block}");
                        }
                        let passing = inner.take_passing(CMD_ERASE, block);
                        if passing == Some(true) {
                            return Ok(());
                        }
                        let mut reply = vec![0u8; 10];
                        reply[0] = REPORT_IN;
                        reply[1] = CMD_ERASE;
                        if passing.is_some()
                            || inner.has_fault(&Fault::RefuseErase(block))
                            || block >= inner.max_blocks
                            || block as usize * inner.block_size as usize >= APP_BYTES
                        {
                            reply[2] = b'N';
                        } else {
                            let start = block as usize * inner.block_size as usize;
                            let end = start + inner.block_size as usize;
                            inner.flash[start..end].fill(0xff);
                            inner.erased_block = Some(block);
                            reply[2] = STATUS_ACCEPTED;
                        }
                        inner.transcript.push(WireEvent::In {
                            pid: BOOTLOADER_PID,
                            report: reply.clone(),
                        });
                        self.inbox.push_back(reply);
                    }
                    CMD_REBOOT => {
                        inner.mode = Mode::Disconnected;
                        if !inner.has_fault(&Fault::StallAppReenum) {
                            let next = if inner.try_boot_flash() {
                                Mode::App
                            } else {
                                Mode::Bootloader
                            };
                            inner.pending_mode = Some(next);
                            inner.reenum_ticks = 2;
                        }
                    }
                    other => bail!("unexpected bootloader report 2 command 0x{other:02x}"),
                }
            }
            (BOOTLOADER_PID, REPORT_DATA) => {
                if inner.has_fault(&Fault::TimeoutOnCmd(CMD_PROGRAM_ACK)) {
                    return Ok(());
                }
                let block = inner.erased_block;
                if let Some(b) = block
                    && inner.has_fault(&Fault::DisconnectOnProgram(b))
                {
                    inner.mode = Mode::Disconnected;
                    bail!("simulated USB disconnect during program of block {b}");
                }
                let passing = block.and_then(|b| inner.take_passing(CMD_PROGRAM_ACK, b));
                if passing == Some(true) {
                    return Ok(());
                }
                let mut reply = vec![0u8; 10];
                reply[0] = REPORT_IN;
                reply[1] = CMD_PROGRAM_ACK;
                let bs = inner.block_size as usize;
                match block {
                    Some(b)
                        if passing.is_none()
                            && !inner.has_fault(&Fault::RefuseProgram(b))
                            && report.len() > bs
                            && report[1..1 + bs]
                                .iter()
                                .skip(APP_BYTES.saturating_sub(b as usize * bs))
                                .all(|&byte| byte == 0xff) =>
                    {
                        let start = b as usize * bs;
                        inner.flash[start..start + bs].copy_from_slice(&report[1..1 + bs]);
                        inner.erased_block = None;
                        reply[2] = STATUS_ACCEPTED;
                    }
                    _ => reply[2] = b'N',
                }
                inner.transcript.push(WireEvent::In {
                    pid: BOOTLOADER_PID,
                    report: reply.clone(),
                });
                self.inbox.push_back(reply);
            }
            (pid, id) => bail!("unexpected report {id} for pid 0x{pid:04x}"),
        }
        Ok(())
    }

    fn read_report(&mut self, _timeout: Duration) -> Result<Option<Vec<u8>>> {
        Ok(self.inbox.pop_front())
    }
}

impl Bus for SimulatedXdm100 {
    type Handle = SimHandle;

    fn enumerate(&mut self) -> Result<Vec<DeviceInfo>> {
        let inner = self.inner.borrow();
        Ok(inner.current_info().into_iter().collect())
    }

    fn open(&mut self, info: &DeviceInfo) -> Result<Self::Handle> {
        let inner = self.inner.borrow();
        let current = inner
            .current_info()
            .filter(|c| c.pid == info.pid && c.serial == info.serial);
        ensure!(current.is_some(), "simulated device not present");
        drop(inner);
        Ok(SimHandle {
            inner: self.inner.clone(),
            info: info.clone(),
            inbox: VecDeque::new(),
        })
    }

    fn sleep(&mut self, _duration: Duration) {
        let mut inner = self.inner.borrow_mut();
        if inner.reenum_ticks > 0 {
            inner.reenum_ticks -= 1;
            if inner.reenum_ticks == 0
                && let Some(mode) = inner.pending_mode.take()
            {
                inner.mode = mode;
            }
        }
    }
}

/// The simulated mic at about the speed of a real one, for trying out the update window.
/// A 37 part update takes about 10 seconds.
pub struct PacedXdm100(pub SimulatedXdm100);

pub struct PacedHandle(SimHandle);

impl DeviceHandle for PacedHandle {
    fn info(&self) -> &DeviceInfo {
        self.0.info()
    }

    fn write_report(&mut self, report: &[u8]) -> Result<()> {
        if report.first() == Some(&REPORT_DATA) {
            std::thread::sleep(Duration::from_millis(150));
        }
        self.0.write_report(report)
    }

    fn read_report(&mut self, timeout: Duration) -> Result<Option<Vec<u8>>> {
        self.0.read_report(timeout)
    }
}

impl Bus for PacedXdm100 {
    type Handle = PacedHandle;

    fn enumerate(&mut self) -> Result<Vec<DeviceInfo>> {
        self.0.enumerate()
    }

    fn open(&mut self, info: &DeviceInfo) -> Result<Self::Handle> {
        std::thread::sleep(Duration::from_millis(400));
        self.0.open(info).map(PacedHandle)
    }

    fn sleep(&mut self, duration: Duration) {
        // The short sleeps are polls, and the simulated mic restarts after two of them.
        let short = duration < Duration::from_secs(1);
        std::thread::sleep(if short { duration * 4 } else { duration });
        self.0.sleep(duration);
    }
}

/// Build a synthetic valid XDM-100 firmware image for unit testing (no proprietary firmware bytes).
pub fn synthetic_image(version: Firmware, size: usize) -> FirmwareImage {
    assert!(size >= 0x40 && size.is_multiple_of(4));
    let mut bytes = vec![0u8; size];
    // Cortex-M initial stack pointer & Thumb reset vector
    bytes[0..4].copy_from_slice(&0x2000_2000u32.to_le_bytes());
    bytes[4..8].copy_from_slice(&0x0800_4101u32.to_le_bytes());
    let ver_word = ((0xfeefu32) << 16) | (version.0 as u32);
    bytes[0x20..0x24].copy_from_slice(&ver_word.to_le_bytes());
    for (i, b) in bytes[0x40..size - 4].iter_mut().enumerate() {
        *b = ((i * 37 + 13) & 0xff) as u8;
    }
    let crc = crc32fast::hash(&bytes[..size - 4]);
    bytes[size - 4..].copy_from_slice(&crc.to_le_bytes());
    FirmwareImage::parse(bytes).expect("synthetic image is valid")
}
