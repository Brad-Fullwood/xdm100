//! Exact HID bootloader wire format for the RØDE XDM-100, verified against RØDE UNIFY.
use anyhow::{Result, bail, ensure};
use xdm100_core::protocol::{Firmware, PRODUCT, VENDOR};

pub const APP_VID: u16 = VENDOR;
pub const APP_PID: u16 = PRODUCT; // 0x0033
pub const BOOTLOADER_PID: u16 = 0x0034;

pub const REPORT_IN: u8 = 0x01;
pub const REPORT_CMD: u8 = 0x02;
pub const REPORT_DATA: u8 = 0x03;

/// Report 2 payload length (excluding report ID byte).
pub const CMD_PAYLOAD_LEN: usize = 9;

pub const CMD_REBOOT: u8 = b'R'; // 0x52
pub const CMD_INFO: u8 = b'I'; // 0x49
pub const CMD_ERASE: u8 = b'E'; // 0x45
pub const CMD_PROGRAM_ACK: u8 = b'P'; // 0x50
pub const STATUS_ACCEPTED: u8 = b'A'; // 0x41

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BootloaderInfo {
    pub version: Firmware,
    pub block_size: u16,
    pub max_blocks: u16,
}

fn build_cmd(payload: &[u8]) -> [u8; 1 + CMD_PAYLOAD_LEN] {
    let mut out = [0u8; 1 + CMD_PAYLOAD_LEN];
    out[0] = REPORT_CMD;
    out[1..1 + payload.len()].copy_from_slice(payload);
    out
}

/// Reboot between normal mode (`0033`) and bootloader (`0034`). No reply is expected.
pub fn cmd_reboot() -> [u8; 1 + CMD_PAYLOAD_LEN] {
    build_cmd(&[CMD_REBOOT])
}

/// Query bootloader version, block size and block count.
pub fn cmd_info() -> [u8; 1 + CMD_PAYLOAD_LEN] {
    build_cmd(&[CMD_INFO])
}

/// Erase a single flash block by index (little-endian u16).
pub fn cmd_erase(block_index: u16) -> [u8; 1 + CMD_PAYLOAD_LEN] {
    let [lo, hi] = block_index.to_le_bytes();
    build_cmd(&[CMD_ERASE, lo, hi])
}

/// Program one flash block: Report ID 3 followed directly by raw block bytes (`0xFF`-padded tail).
/// Zero-padded to `report_len` (excluding report ID) if the HID output report is larger.
pub fn cmd_program(block_data: &[u8], report_payload_len: usize) -> Result<Vec<u8>> {
    ensure!(
        report_payload_len >= block_data.len(),
        "HID report 3 payload length ({report_payload_len}) is smaller than block size ({})",
        block_data.len()
    );
    let mut out = vec![0u8; 1 + report_payload_len];
    out[0] = REPORT_DATA;
    out[1..1 + block_data.len()].copy_from_slice(block_data);
    Ok(out)
}

/// Verify an input report from the bootloader (`[0x01, cmd_echo, status, data...]`).
pub fn parse_reply(report: &[u8], expected_cmd: u8) -> Result<Option<&[u8]>> {
    if report.len() < 3 {
        return Ok(None);
    }
    if report[0] != REPORT_IN || report[1] != expected_cmd {
        return Ok(None);
    }
    if report[2] != STATUS_ACCEPTED {
        bail!(
            "bootloader refused command '{}' (status 0x{:02x})",
            expected_cmd as char,
            report[2]
        );
    }
    Ok(Some(&report[3..]))
}

/// Decode the payload following `[0x01, 'I', 'A']` identically to UNIFY (`0x7ec77a..0x7ec7da`).
pub fn parse_info(data: &[u8]) -> Result<BootloaderInfo> {
    ensure!(
        data.len() >= 6,
        "short bootloader info reply ({} bytes, need at least 6)",
        data.len()
    );
    let minor_patch = data[0];
    let major = data[1];
    let version = Firmware(((major as u16) << 8) | minor_patch as u16);
    let block_size = u16::from_le_bytes([data[2], data[3]]);
    let max_blocks = u16::from_le_bytes([data[4], data[5]]);
    ensure!(block_size > 0, "bootloader reported zero block size");
    Ok(BootloaderInfo {
        version,
        block_size,
        max_blocks,
    })
}
