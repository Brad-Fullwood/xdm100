//! Gets the XDM-100 firmware out of RØDE's own UNIFY installer.
//!
//! The installer is a zip holding an MSI, whose embedded cabinet holds `RodeUnify.exe`, which holds
//! the image. An image is accepted only when its SHA-256 is in [`KNOWN`].
use crate::image::{FirmwareImage, MIN_IMAGE_BYTES, read_header, sha256_hex};
use anyhow::{Context, Result, bail, ensure};
use std::{
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    time::Duration,
};
use xdm100_core::protocol::Firmware;

const INSTALLER_URL: &str = "https://update.rode.com/unify_new/UnifyInstaller.zip";
const USER_AGENT: &str = "firmware-updater/1.0";
/// The installer is 59 MB and its MSI 63 MB. The limit stops a wrong file from filling the disk.
const MAX_INSTALLER_BYTES: u64 = 400 * 1024 * 1024;
const CHUNK: usize = 1024 * 1024;

pub const NEWER_VERSION: &str =
    "RØDE has a newer version that this app has not been tested with";

/// An image this app has been tested with.
#[derive(Clone, Copy, Debug)]
pub struct Known {
    pub version: Firmware,
    pub sha256: &'static str,
    pub len: usize,
}

pub const LATEST: Firmware = Firmware(0x0110);

pub const KNOWN: &[Known] = &[Known {
    version: LATEST,
    sha256: "ee243036409b1568669e8644d5e2c1517bb3413cd5177544dca53f4d6fd55b84",
    // The size in UNIFY's own resource table (`mov qword [rax+0x10], 0x9400` in RodeUnify.exe
    // 1.1.0 at 0x1405bcd9c) and the number of bytes UNIFY sends. The 16 zero bytes after it in the
    // program are the gap before the next resource.
    len: 37_888,
}];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FetchProgress {
    pub percent: u8,
    pub message: String,
}

fn cache_dir() -> Result<PathBuf> {
    let absolute = |name| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    let base = absolute("XDG_CACHE_HOME")
        .or_else(|| Some(absolute("HOME")?.join(".cache")))
        .context("the HOME folder is not set")?;
    Ok(base.join("xdm100/firmware"))
}

fn cache_file(dir: &Path, version: Firmware) -> PathBuf {
    dir.join(format!("xdm100-{version}.bin"))
}

/// Read an image and check it against the images this app has been tested with.
pub fn load(path: &Path) -> Result<FirmwareImage> {
    load_known(path, KNOWN)
}

/// Whether this app has been tested with the image. Only such an image goes to a real mic.
pub fn is_known(image: &FirmwareImage) -> bool {
    is_in(image, KNOWN)
}

fn is_in(image: &FirmwareImage, known: &[Known]) -> bool {
    known.iter().any(|k| {
        k.version == image.summary.version
            && k.len == image.summary.size
            && k.sha256 == image.summary.sha256
    })
}

fn load_known(path: &Path, known: &[Known]) -> Result<FirmwareImage> {
    let image = FirmwareImage::from_file(path)?;
    ensure!(
        is_in(&image, known),
        "{} is not a firmware file this app has been tested with",
        path.display()
    );
    Ok(image)
}

/// The latest firmware, when an earlier [`fetch`] saved it and the file is still intact.
pub fn cached() -> Option<PathBuf> {
    let path = cache_file(&cache_dir().ok()?, LATEST);
    load(&path).is_ok().then_some(path)
}

/// Returns the saved firmware, or downloads RØDE's installer and takes the firmware out of it.
pub fn fetch(progress: &mut dyn FnMut(FetchProgress)) -> Result<PathBuf> {
    if let Some(path) = cached() {
        progress(FetchProgress {
            percent: 100,
            message: format!("Firmware {LATEST} is already downloaded"),
        });
        return Ok(path);
    }
    let dir = cache_dir()?;
    fs::create_dir_all(&dir).with_context(|| format!("create {}", dir.display()))?;
    // An unnamed file: the system frees it when it is closed, also when this program is killed.
    let mut installer = tempfile::tempfile_in(&dir).context("create the download file")?;
    download(&mut installer, progress)?;
    progress(FetchProgress {
        percent: 92,
        message: "Taking the firmware out of RØDE's installer".into(),
    });
    let image = extract(installer, &dir)?;
    save(&dir, &image)
}

fn download(out: &mut File, progress: &mut dyn FnMut(FetchProgress)) -> Result<()> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .user_agent(USER_AGENT)
        .https_only(true)
        .timeout_connect(Some(Duration::from_secs(20)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        .timeout_recv_body(Some(Duration::from_secs(30 * 60)))
        .build()
        .into();
    let mut response = agent
        .get(INSTALLER_URL)
        .call()
        .context("Could not reach RØDE's download site. Check the internet connection")?;
    let total = response.body().content_length();
    ensure!(
        total.is_none_or(|t| t <= MAX_INSTALLER_BYTES),
        "RØDE's installer is much larger than expected"
    );
    let mut body = response
        .body_mut()
        .with_config()
        .limit(MAX_INSTALLER_BYTES)
        .reader();
    let mut buf = vec![0; 64 * 1024];
    let mut done = 0u64;
    let mut last = None;
    loop {
        let n = body
            .read(&mut buf)
            .context("The download from RØDE stopped before it finished")?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n]).context("save the download")?;
        done += n as u64;
        let percent = total.map_or(0, |t| (done * 90 / t.max(1)).min(90) as u8);
        if last != Some(percent) {
            last = Some(percent);
            let mb = |bytes: u64| bytes / 1_000_000;
            progress(FetchProgress {
                percent,
                message: match total {
                    Some(t) => format!("Downloading from RØDE, {} of {} MB", mb(done), mb(t)),
                    None => format!("Downloading from RØDE, {} MB so far", mb(done)),
                },
            });
        }
    }
    ensure!(
        total.is_none_or(|t| t == done),
        "The download from RØDE stopped before it finished"
    );
    Ok(())
}

fn extract(installer: File, dir: &Path) -> Result<Vec<u8>> {
    let mut msi = tempfile::tempfile_in(dir).context("create the unpacked installer file")?;
    let mut zip = zip::ZipArchive::new(installer).context("open RØDE's installer")?;
    let name = zip
        .file_names()
        .filter_map(|n| n.ok())
        .find(|n| n.to_ascii_lowercase().ends_with(".msi"))
        .context("RØDE's installer has no MSI file in it")?
        .into_owned();
    let entry = zip.by_name(&name).context("open the MSI file")?;
    let written = io::copy(&mut entry.take(MAX_INSTALLER_BYTES), &mut msi)
        .context("unpack RØDE's installer")?;
    ensure!(
        written < MAX_INSTALLER_BYTES,
        "RØDE's installer is much larger than expected"
    );
    drop(zip);
    msi.seek(SeekFrom::Start(0))?;

    // MSI stores stream names in its own encoding, so the cabinet is found by its first four bytes.
    let mut msi = cfb::CompoundFile::open(msi).context("open the MSI file")?;
    let streams: Vec<PathBuf> = msi
        .read_root_storage()
        .filter(|e| e.is_stream())
        .map(|e| e.path().to_owned())
        .collect();
    let mut result = None;
    for path in streams {
        let mut stream = msi.open_stream(&path).context("read the MSI file")?;
        let mut magic = [0; 4];
        if stream.read_exact(&mut magic).is_err() || &magic != b"MSCF" {
            continue;
        }
        stream.seek(SeekFrom::Start(0))?;
        let mut cabinet = cab::Cabinet::new(stream).context("open the cabinet in the MSI file")?;
        let Some(exe) = cabinet
            .folder_entries()
            .flat_map(|folder| folder.file_entries())
            .map(|file| file.name().to_owned())
            .find(|name| name.to_ascii_lowercase().contains("rodeunify.exe"))
        else {
            continue;
        };
        let exe = cabinet.read_file(&exe).context("open RodeUnify.exe")?;
        result = Some(find_image(exe, KNOWN)?);
        break;
    }
    result.context("RodeUnify.exe is not in RØDE's installer")
}

/// Look through a program file for a known image. Reads in chunks, so the file is not held in memory.
///
/// The header rules find where an image could start. The file does not say how long an image is, so
/// the length comes from the table. RØDE also names the image (`XDM100_v1_1_0_bin`). That name tells a
/// newer XDM-100 image from images for RØDE's other mics, which use the same header marker.
fn find_image(mut exe: impl Read, known: &[Known]) -> Result<Vec<u8>> {
    const MARKER: [u8; 2] = [0xef, 0xfe];
    const MARKER_AT: usize = 0x22;
    const NAME: &[u8] = b"XDM100_v";
    const NAME_WINDOW: usize = 32;
    let newest = known.iter().map(|k| k.version).max().unwrap_or(Firmware(0));
    let window = known
        .iter()
        .map(|k| k.len)
        .chain([MIN_IMAGE_BYTES, NAME_WINDOW])
        .max()
        .unwrap_or(MIN_IMAGE_BYTES);

    let mut buf: Vec<u8> = Vec::with_capacity(CHUNK + window);
    let mut found = None;
    let mut newer_name = false;
    let mut newer_header = false;
    loop {
        let read = exe
            .by_ref()
            .take(CHUNK as u64)
            .read_to_end(&mut buf)
            .context("unpack RodeUnify.exe")?;
        let last = read == 0;
        // Leave the starts that do not have a full window behind them yet for the next round.
        let starts = if last {
            buf.len()
        } else {
            buf.len().saturating_sub(window)
        };
        for start in 0..starts {
            let rest = &buf[start..];
            if rest[0] == NAME[0] && rest.starts_with(NAME) {
                let end = rest.len().min(NAME_WINDOW);
                newer_name |= name_version(&rest[NAME.len()..end]).is_some_and(|v| v > newest);
            }
            if rest.get(MARKER_AT..MARKER_AT + 2) != Some(&MARKER[..]) {
                continue;
            }
            let Ok((version, _, _)) = read_header(rest) else {
                continue;
            };
            newer_header |= version > newest;
            for k in known.iter().filter(|k| k.version == version) {
                if let Some(bytes) = rest.get(..k.len)
                    && found.as_ref().is_none_or(|(v, _)| *v < version)
                    && sha256_hex(bytes) == k.sha256
                {
                    found = Some((version, bytes.to_vec()));
                }
            }
        }
        if last {
            break;
        }
        buf.drain(..starts);
    }
    match found {
        _ if newer_name => bail!(NEWER_VERSION),
        Some((_, bytes)) => Ok(bytes),
        None if newer_header => bail!(NEWER_VERSION),
        None => bail!("RØDE's installer does not hold the firmware this app has been tested with"),
    }
}

/// `1_1_0_bin` is 0x0110, as in USB `bcdDevice`.
fn name_version(text: &[u8]) -> Option<Firmware> {
    let text = String::from_utf8_lossy(text);
    let mut parts = text.split(['_', '.']).map(str::parse::<u16>);
    let major = parts.next()?.ok()?;
    let minor = parts.next()?.ok()?;
    let patch = parts.next()?.ok()?;
    (major < 100 && minor < 16 && patch < 16)
        .then_some(Firmware((major / 10) << 12 | (major % 10) << 8 | minor << 4 | patch))
}

/// Write the image under a temporary name first, so a half written file is not left in its place.
fn save(dir: &Path, image: &[u8]) -> Result<PathBuf> {
    let version = FirmwareImage::parse(image.to_vec())?.summary.version;
    let path = cache_file(dir, version);
    let mut file = tempfile::NamedTempFile::new_in(dir).context("save the firmware")?;
    file.write_all(image).context("save the firmware")?;
    file.as_file().sync_all().context("save the firmware")?;
    file.persist(&path).context("save the firmware")?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::simulator::synthetic_image;

    fn known_for(image: &FirmwareImage) -> [Known; 1] {
        [Known {
            version: image.summary.version,
            sha256: image.summary.sha256.clone().leak(),
            len: image.summary.size,
        }]
    }

    /// Filler, a name, a lone marker, and the image at `at`.
    fn exe_with(image: &[u8], at: usize, name: &[u8]) -> Vec<u8> {
        let mut exe: Vec<u8> = (0..at).map(|i| (i % 251) as u8).collect();
        exe[100..100 + name.len()].copy_from_slice(name);
        exe[5000..5002].copy_from_slice(&[0xef, 0xfe]);
        exe.extend_from_slice(image);
        exe.extend_from_slice(&[0xcc; 777]);
        exe
    }

    #[test]
    fn finds_the_image_at_any_place_in_the_file() {
        let image = synthetic_image(Firmware(0x0110), 37_888);
        let known = known_for(&image);
        // Around the edge of the first chunk, where the image is split over two reads.
        for at in [6000, CHUNK - 20_000, CHUNK - 1, CHUNK, CHUNK + 16, 2 * CHUNK - 30] {
            let exe = exe_with(image.bytes(), at, b"XDM100_v1_1_0_bin\0");
            assert_eq!(find_image(&exe[..], &known).unwrap(), image.bytes(), "{at}");
        }
    }

    #[test]
    fn refuses_an_image_with_another_hash() {
        let image = synthetic_image(Firmware(0x0110), 4096);
        let known = known_for(&image);
        let mut changed = image.bytes().to_vec();
        changed[2000] ^= 1;
        let crc = crc32fast::hash(&changed[..4092]);
        changed[4092..].copy_from_slice(&crc.to_le_bytes());
        let exe = exe_with(&changed, 6000, b"");
        let error = find_image(&exe[..], &known).unwrap_err().to_string();
        assert!(error.contains("does not hold"), "{error}");

        let dir = tempfile::tempdir().unwrap();
        let path = save(dir.path(), &changed).unwrap();
        assert!(load_known(&path, &known).is_err());
        save(dir.path(), image.bytes()).unwrap();
        assert!(load_known(&path, &known).is_ok());
    }

    #[test]
    fn a_newer_version_is_reported_and_not_offered() {
        let tested = synthetic_image(Firmware(0x0110), 4096);
        let known = known_for(&tested);
        let newer = synthetic_image(Firmware(0x0120), 4096);
        for exe in [
            exe_with(newer.bytes(), 6000, b""),
            exe_with(newer.bytes(), 6000, b"XDM100_v1_2_0_bin\0"),
            exe_with(tested.bytes(), 6000, b"XDM100_v1_2_0_bin\0"),
        ] {
            let error = find_image(&exe[..], &known).unwrap_err().to_string();
            assert_eq!(error, NEWER_VERSION);
        }
        // An image for another mic with a higher version does not hide the tested one.
        let mut exe = exe_with(tested.bytes(), 6000, b"XDM100_v1_1_0_bin\0");
        exe.extend_from_slice(newer.bytes());
        assert_eq!(find_image(&exe[..], &known).unwrap(), tested.bytes());
    }

    #[test]
    fn reads_the_version_in_a_name() {
        assert_eq!(name_version(b"1_1_0_bin\0\0"), Some(Firmware(0x0110)));
        assert_eq!(name_version(b"1.2.3.bin"), Some(Firmware(0x0123)));
        assert_eq!(name_version(b"x_1_0"), None);
    }
}
