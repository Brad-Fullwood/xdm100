//! Firmware image parser and validator for the RØDE XDM-100 (STM32 Cortex-M application).
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{fs, path::Path};
use xdm100_core::protocol::Firmware;

const MIN_IMAGE_BYTES: usize = 0x40;
const MAX_IMAGE_BYTES: usize = 256 * 1024;
const SRAM_START: u32 = 0x2000_0000;
const SRAM_END: u32 = 0x2008_0000;
const APP_FLASH_START: u32 = 0x0800_4000;
const APP_FLASH_END: u32 = 0x0810_0000;
const VERSION_OFFSET: usize = 0x20;
const VERSION_MAGIC: u16 = 0xfeef;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageSummary {
    pub size: usize,
    pub version: Firmware,
    pub initial_sp: u32,
    pub reset_handler: u32,
    pub trailer: u32,
    pub sha256: String,
}

#[derive(Clone, Debug)]
pub struct FirmwareImage {
    bytes: Vec<u8>,
    pub summary: ImageSummary,
}

impl FirmwareImage {
    pub fn from_file(path: &Path) -> Result<Self> {
        let bytes = fs::read(path).with_context(|| format!("read firmware {}", path.display()))?;
        Self::parse(bytes)
    }

    pub fn parse(bytes: Vec<u8>) -> Result<Self> {
        ensure!(
            bytes.len() >= MIN_IMAGE_BYTES,
            "firmware image is too small ({} bytes)",
            bytes.len()
        );
        ensure!(
            bytes.len() <= MAX_IMAGE_BYTES,
            "firmware image is too large ({} bytes)",
            bytes.len()
        );
        ensure!(
            bytes.len().is_multiple_of(4),
            "firmware image length ({}) must be a multiple of 4 bytes",
            bytes.len()
        );

        let initial_sp = u32::from_le_bytes(bytes[0..4].try_into().unwrap());
        let reset_handler = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
        ensure!(
            (SRAM_START..=SRAM_END).contains(&initial_sp) && initial_sp % 4 == 0,
            "invalid Cortex-M initial stack pointer 0x{initial_sp:08x}"
        );
        ensure!(
            (APP_FLASH_START..APP_FLASH_END).contains(&reset_handler) && (reset_handler & 1) == 1,
            "invalid Cortex-M reset vector 0x{reset_handler:08x} (expected Thumb address >= 0x08004000)"
        );

        let ver_word =
            u32::from_le_bytes(bytes[VERSION_OFFSET..VERSION_OFFSET + 4].try_into().unwrap());
        let version = Firmware((ver_word & 0xffff) as u16);
        let magic = (ver_word >> 16) as u16;
        ensure!(
            magic == VERSION_MAGIC,
            "unexpected header marker 0x{magic:04x} at offset 0x22 (expected 0x{VERSION_MAGIC:04x})"
        );
        ensure!(version.0 != 0, "firmware version word at 0x20 is zero");

        let trailer = u32::from_le_bytes(bytes[bytes.len() - 4..].try_into().unwrap());
        let digest = Sha256::digest(&bytes);
        let mut sha256 = String::with_capacity(64);
        for b in digest {
            use std::fmt::Write;
            let _ = write!(&mut sha256, "{b:02x}");
        }

        let summary = ImageSummary {
            size: bytes.len(),
            version,
            initial_sp,
            reset_handler,
            trailer,
            sha256,
        };
        Ok(Self { bytes, summary })
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub fn block_count(&self, block_size: usize) -> Result<u16> {
        if block_size == 0 {
            bail!("bootloader reported zero block size");
        }
        let count = self.bytes.len().div_ceil(block_size);
        u16::try_from(count).context("firmware needs more than 65535 blocks")
    }

    /// Returns exactly `block_size` bytes for `block_index`, padding any short tail with `0xFF`,
    /// matching UNIFY's block loop (`memset(buf, 0xFF, block_size)` before reading the tail).
    pub fn block(&self, block_index: u16, block_size: usize) -> Vec<u8> {
        let mut buf = vec![0xff; block_size];
        let start = block_index as usize * block_size;
        if start < self.bytes.len() {
            let end = (start + block_size).min(self.bytes.len());
            buf[..end - start].copy_from_slice(&self.bytes[start..end]);
        }
        buf
    }
}
