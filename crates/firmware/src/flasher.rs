//! XDM-100 firmware update state machine.
use crate::{
    image::FirmwareImage,
    protocol::{
        APP_PID, BOOTLOADER_PID, BootloaderInfo, CMD_ERASE, CMD_INFO, CMD_PROGRAM_ACK, cmd_erase,
        cmd_info, cmd_program, cmd_reboot, parse_info, parse_reply,
    },
    transport::{Bus, DeviceHandle, DeviceInfo},
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::time::Duration;
use xdm100_core::protocol::Firmware;

const REPLY_TIMEOUT: Duration = Duration::from_millis(250);
const PROGRAM_TIMEOUT: Duration = Duration::from_millis(500);
/// How often a block is sent again after a refused or missing reply. This is our choice: RØDE UNIFY
/// gives up at the first one (its block loop ends when the erase or program result is false).
const BLOCK_RETRIES: u32 = 3;
/// Time for a late reply to arrive, so that it is thrown away before the block is sent again.
const RETRY_PAUSE: Duration = Duration::from_millis(100);
/// UNIFY sends its first command 2.8 s after the mic appears in update mode.
const BOOTLOADER_SETTLE: Duration = Duration::from_millis(2500);
/// udev gives the user access to the update mode node shortly after the node appears.
const PERMISSION_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, Debug)]
pub struct FlashOptions {
    pub allow_downgrade: bool,
    pub allow_reinstall: bool,
    pub reenum_timeout: Duration,
    pub poll_interval: Duration,
}

impl Default for FlashOptions {
    fn default() -> Self {
        Self {
            allow_downgrade: false,
            allow_reinstall: false,
            reenum_timeout: Duration::from_secs(20),
            poll_interval: Duration::from_millis(100),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    Validating,
    EnteringBootloader,
    WaitingForBootloader,
    QueryingBootloader,
    Flashing,
    Rebooting,
    Verifying,
    Done,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Progress {
    pub stage: Stage,
    pub block: u16,
    pub total_blocks: u16,
    pub percent: f32,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlashOutcome {
    pub serial: String,
    pub previous_version: Option<Firmware>,
    pub new_version: Firmware,
    pub bootloader_version: Firmware,
    pub block_size: u16,
    pub blocks_written: u16,
    pub recovered_from_bootloader: bool,
}

/// The bootloader refused a command or did not answer. The connection still works, so the command
/// can be sent again.
#[derive(Debug)]
struct NoAck(String);

impl std::fmt::Display for NoAck {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for NoAck {}

/// The image has more blocks than the bootloader reports.
#[derive(Debug)]
pub struct TooLarge {
    needed: u16,
    room: u16,
}

impl std::fmt::Display for TooLarge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "This firmware is too large for the microphone. It has {} parts and the microphone \
             reports room for {}. Nothing was erased",
            self.needed, self.room
        )
    }
}
impl std::error::Error for TooLarge {}

fn ask_ack(
    handle: &mut impl DeviceHandle,
    outgoing: &[u8],
    expected_cmd: u8,
    timeout: Duration,
) -> Result<Vec<u8>> {
    // Drain stale input reports before sending.
    while handle.read_report(Duration::ZERO)?.is_some() {}
    handle.write_report(outgoing)?;
    let mut remaining = timeout;
    let slice = Duration::from_millis(25);
    loop {
        let wait = remaining.min(slice);
        if let Some(report) = handle.read_report(wait)?
            && let Some(data) =
                parse_reply(&report, expected_cmd).map_err(|e| NoAck(e.to_string()))?
        {
            return Ok(data.to_vec());
        }
        if remaining <= wait {
            bail!(NoAck(format!(
                "timed out waiting for '{}' reply from bootloader",
                expected_cmd as char
            )));
        }
        remaining = remaining.saturating_sub(wait);
    }
}

/// Erase and program one block. The program report carries no block number, the bootloader writes to
/// the block it erased last, so a retry starts at the erase.
fn write_block(
    handle: &mut impl DeviceHandle,
    block_idx: u16,
    program_report: &[u8],
) -> Result<()> {
    ask_ack(handle, &cmd_erase(block_idx), CMD_ERASE, REPLY_TIMEOUT)
        .with_context(|| format!("erase block {block_idx}"))?;
    ask_ack(handle, program_report, CMD_PROGRAM_ACK, PROGRAM_TIMEOUT)
        .with_context(|| format!("program block {block_idx}"))?;
    Ok(())
}

fn open_bootloader<B: Bus>(
    bus: &mut B,
    device: &DeviceInfo,
    poll_interval: Duration,
) -> Result<B::Handle> {
    let mut waited = Duration::ZERO;
    loop {
        match bus.open(device) {
            Err(_) if waited < PERMISSION_TIMEOUT => {
                let step = poll_interval.max(Duration::from_millis(1));
                bus.sleep(step);
                waited += step;
            }
            result => return result.context("open XDM-100 bootloader"),
        }
    }
}

fn wait_for_device<B: Bus>(
    bus: &mut B,
    target_pid: u16,
    serial: &str,
    timeout: Duration,
    poll_interval: Duration,
) -> Result<DeviceInfo> {
    let mut waited = Duration::ZERO;
    loop {
        let devices = bus.enumerate()?;
        if let Some(dev) = devices
            .into_iter()
            .find(|d| d.pid == target_pid && (serial.is_empty() || d.serial == serial))
        {
            return Ok(dev);
        }
        if waited >= timeout {
            bail!(
                "timed out waiting for device 19f7:{target_pid:04x} (serial '{serial}') to appear"
            );
        }
        let step = poll_interval.min(timeout - waited);
        bus.sleep(step);
        waited += step;
    }
}

pub fn flash<B: Bus>(
    bus: &mut B,
    image: &FirmwareImage,
    options: &FlashOptions,
    mut on_progress: impl FnMut(Progress),
) -> Result<FlashOutcome> {
    let mut emit = |stage, block, total_blocks, message: String| {
        let percent = match stage {
            Stage::Done => 100.0,
            Stage::Flashing if total_blocks > 0 => {
                10.0 + 80.0 * (block as f32 / total_blocks as f32)
            }
            Stage::Validating => 0.0,
            Stage::EnteringBootloader => 3.0,
            Stage::WaitingForBootloader => 6.0,
            Stage::QueryingBootloader => 9.0,
            Stage::Rebooting => 92.0,
            Stage::Verifying => 96.0,
            _ => 0.0,
        };
        on_progress(Progress {
            stage,
            block,
            total_blocks,
            percent,
            message,
        });
    };

    emit(
        Stage::Validating,
        0,
        0,
        format!(
            "Validated image {} ({} bytes, sha256 {}..)",
            image.summary.version,
            image.summary.size,
            &image.summary.sha256[..12]
        ),
    );

    bus.check_ready(image)?;
    let devices = bus.enumerate()?;
    let bootloader_dev = devices.iter().find(|d| d.pid == BOOTLOADER_PID).cloned();
    let app_dev = devices.iter().find(|d| d.pid == APP_PID).cloned();

    let (serial, previous_version, recovered_from_bootloader, boot_dev) =
        if let Some(bl) = bootloader_dev {
            (bl.serial.clone(), None, true, bl)
        } else if let Some(app) = app_dev {
            let current = app.firmware;
            let target = image.summary.version;
            if target.0 < current.0 && !options.allow_downgrade {
                bail!(
                    "refusing to downgrade from {current} to {target} without allow_downgrade"
                );
            }
            if target.0 == current.0 && !options.allow_reinstall {
                bail!("mic is already on firmware {current} (pass allow_reinstall to force)");
            }
            let serial = app.serial.clone();
            emit(
                Stage::EnteringBootloader,
                0,
                0,
                format!("Rebooting XDM-100 ({current}) into bootloader"),
            );
            {
                let mut handle = bus.open(&app).context("open XDM-100 in application mode")?;
                handle
                    .write_report(&cmd_reboot())
                    .context("send reboot-to-bootloader command")?;
            }
            emit(
                Stage::WaitingForBootloader,
                0,
                0,
                "Waiting for bootloader (19f7:0034)".into(),
            );
            let bl = wait_for_device(
                bus,
                BOOTLOADER_PID,
                &serial,
                options.reenum_timeout,
                options.poll_interval,
            )?;
            (serial, Some(current), false, bl)
        } else {
            bail!("no XDM-100 found in normal mode (19f7:0033) or bootloader mode (19f7:0034)");
        };

    bus.sleep(BOOTLOADER_SETTLE);
    emit(
        Stage::QueryingBootloader,
        0,
        0,
        "Querying bootloader info".into(),
    );
    let mut handle = open_bootloader(bus, &boot_dev, options.poll_interval)?;
    let info_data = ask_ack(&mut handle, &cmd_info(), CMD_INFO, REPLY_TIMEOUT)
        .context("query bootloader info ('I')")?;
    let bl_info: BootloaderInfo = parse_info(&info_data)?;

    let block_size = bl_info.block_size as usize;
    let total_blocks = image.block_count(block_size)?;
    // UNIFY ignores this field. Stopping here is our choice, while the old firmware is still whole.
    if bl_info.max_blocks > 0 && total_blocks > bl_info.max_blocks {
        bail!(TooLarge {
            needed: total_blocks,
            room: bl_info.max_blocks,
        });
    }
    let report3_len = if boot_dev.report3_payload_len > 0 {
        ensure!(
            boot_dev.report3_payload_len >= block_size,
            "HID report 3 size ({}) is smaller than bootloader block size ({block_size})",
            boot_dev.report3_payload_len
        );
        boot_dev.report3_payload_len
    } else {
        block_size
    };

    for block_idx in 0..total_blocks {
        emit(
            Stage::Flashing,
            block_idx,
            total_blocks,
            format!("Writing part {} of {total_blocks}", block_idx + 1),
        );
        let block_data = image.block(block_idx, block_size);
        let program_report = cmd_program(&block_data, report3_len)?;
        let mut retries = 0;
        while let Err(error) = write_block(&mut handle, block_idx, &program_report) {
            if retries == BLOCK_RETRIES || !error.is::<NoAck>() {
                return Err(error);
            }
            retries += 1;
            bus.sleep(RETRY_PAUSE);
        }
    }

    emit(
        Stage::Rebooting,
        total_blocks,
        total_blocks,
        "Rebooting XDM-100 into new firmware".into(),
    );
    // The mic can leave USB before it has confirmed this command, which looks like a failed write.
    // Whether the restart worked is decided below by the version the mic comes back with.
    let _ = handle.write_report(&cmd_reboot());
    drop(handle);

    emit(
        Stage::Verifying,
        total_blocks,
        total_blocks,
        "Waiting for XDM-100 to return and verifying version".into(),
    );
    let returned = wait_for_device(
        bus,
        APP_PID,
        &serial,
        options.reenum_timeout,
        options.poll_interval,
    )?;
    ensure!(
        returned.firmware == image.summary.version,
        "mic returned on firmware {}, expected {}",
        returned.firmware,
        image.summary.version
    );

    emit(
        Stage::Done,
        total_blocks,
        total_blocks,
        format!("Firmware updated to {}", returned.firmware),
    );

    Ok(FlashOutcome {
        serial,
        previous_version,
        new_version: returned.firmware,
        bootloader_version: bl_info.version,
        block_size: bl_info.block_size,
        blocks_written: total_blocks,
        recovered_from_bootloader,
    })
}
