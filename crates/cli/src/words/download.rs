//! Gets the speech model. A download that was cut off goes on where it stopped, and a file counts
//! only when its hash is the one written here.
use anyhow::{Context, Result, bail, ensure};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};
use xdm100_core::words::Model;

pub const NAME: &str = "parakeet-tdt-0.6b-v3-int8";
/// NVIDIA Parakeet TDT 0.6b v3, made ready for sherpa-onnx by its author. The long number is the
/// version, so the files behind this address do not change.
const ADDRESS: &str = "https://huggingface.co/csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8/resolve/47ae16ffe8296c615b38407145d645adf5f9e8c0";
/// Another address to download from, for tests. The hashes stay the same.
const ADDRESS_VAR: &str = "XDM100_MODEL_ADDRESS";

pub const PAUSED: &str = "The download is not finished. It goes on where it stopped.";

struct Wanted {
    name: &'static str,
    len: u64,
    sha256: &'static str,
}

const FILES: &[Wanted] = &[
    Wanted {
        name: "tokens.txt",
        len: 93_939,
        sha256: "d58544679ea4bc6ac563d1f545eb7d474bd6cfa467f0a6e2c1dc1c7d37e3c35d",
    },
    Wanted {
        name: "joiner.int8.onnx",
        len: 6_355_277,
        sha256: "cbd02f3696e9944970111fb439d9c3fd365a80374565f13f2b9c7007d253fc98",
    },
    Wanted {
        name: "decoder.int8.onnx",
        len: 11_845_274,
        sha256: "0222a86147299d4dee90edf95b6d13827edb42ad8b7c9cf0b2582f030937c0b5",
    },
    Wanted {
        name: "encoder.int8.onnx",
        len: 653_312_901,
        sha256: "269c3819b33395c9a85b68afa6378d76cb52ccb2f38cb9e657285c23e0a1ebe8",
    },
];

/// One request asks for this much, so a slow line gets through before a time limit.
const PIECE: u64 = 32 << 20;
/// Give up after this many failures in a row without a single new byte.
const TRIES: u32 = 5;
const WAIT: Duration = Duration::from_secs(2);
/// Room that stays free on the disk.
const SPARE: u64 = 200 << 20;

pub fn total() -> u64 {
    FILES.iter().map(|f| f.len).sum()
}

fn size(path: &Path) -> u64 {
    fs::metadata(path).map_or(0, |m| m.len())
}

fn part(folder: &Path, file: &Wanted) -> PathBuf {
    folder.join(format!("{}.part", file.name))
}

/// What is on the disk. The hashes were checked before the files got their names.
pub fn found(folder: &Path) -> Model {
    if FILES.iter().all(|f| size(&folder.join(f.name)) == f.len) {
        Model::Ready
    } else if FILES.iter().any(|f| size(&folder.join(f.name)) + size(&part(folder, f)) > 0) {
        Model::Failed(PAUSED.into())
    } else {
        Model::Missing
    }
}

pub fn fetch(folder: &Path, stop: &AtomicBool, progress: impl FnMut(u64)) -> Result<()> {
    let address = std::env::var(ADDRESS_VAR);
    fetch_from(address.as_deref().unwrap_or(ADDRESS), FILES, folder, stop, progress)
}

fn fetch_from(
    address: &str,
    files: &[Wanted],
    folder: &Path,
    stop: &AtomicBool,
    mut progress: impl FnMut(u64),
) -> Result<()> {
    fs::create_dir_all(folder).with_context(|| format!("create {}", folder.display()))?;
    let here = |f: &Wanted| size(&folder.join(f.name)).max(size(&part(folder, f)).min(f.len));
    let missing: u64 = files.iter().map(|f| f.len.saturating_sub(here(f))).sum();
    let disk = rustix::fs::statvfs(folder)?;
    let free = disk.f_bavail * disk.f_frsize;
    ensure!(
        missing == 0 || free > missing + SPARE,
        "The disk is too full. The download needs {} MB more, and {} MB are free.",
        (missing + SPARE) / 1_000_000,
        free / 1_000_000
    );
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .https_only(address == ADDRESS)
        .timeout_connect(Some(Duration::from_secs(20)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        .timeout_recv_body(Some(Duration::from_secs(300)))
        .build()
        .into();
    let mut before = 0;
    for file in files {
        let target = folder.join(file.name);
        if size(&target) != file.len {
            let part = part(folder, file);
            get(&agent, &format!("{address}/{}", file.name), file, &part, stop, |done| progress(before + done))?;
            ensure!(!stop.load(Ordering::Relaxed), PAUSED);
            if hash(&part)? != file.sha256 {
                fs::remove_file(&part)?;
                bail!("The download was damaged, so it was thrown away. Try again.");
            }
            fs::rename(&part, &target)?;
        }
        before += file.len;
        progress(before);
    }
    Ok(())
}

/// Gets the rest of a file, through as many broken connections as it takes.
fn get(
    agent: &ureq::Agent,
    url: &str,
    file: &Wanted,
    part: &Path,
    stop: &AtomicBool,
    mut progress: impl FnMut(u64),
) -> Result<()> {
    let mut failures = 0;
    while !stop.load(Ordering::Relaxed) {
        let done = size(part);
        progress(done);
        if done == file.len {
            return Ok(());
        }
        if done > file.len {
            fs::remove_file(part)?;
            continue;
        }
        let result = get_piece(agent, url, done, file.len, part, stop, &mut progress);
        failures = if size(part) > done { 0 } else { failures + 1 };
        match result {
            Err(e) if failures >= TRIES => {
                eprintln!("download {url}: {e:#}");
                bail!("The download stopped. Check the internet connection and try again. It goes on where it stopped.");
            }
            Err(_) => thread::sleep(WAIT.min(WAIT * failures)),
            Ok(()) => {}
        }
    }
    Ok(())
}

fn get_piece(
    agent: &ureq::Agent,
    url: &str,
    from: u64,
    len: u64,
    part: &Path,
    stop: &AtomicBool,
    progress: &mut impl FnMut(u64),
) -> Result<()> {
    let last = len.min(from + PIECE) - 1;
    let response = agent.get(url).header("Range", format!("bytes={from}-{last}")).call()?;
    // A server that does not know ranges sends the file from its start.
    let whole = response.status() != 206;
    let mut done = if whole { 0 } else { from };
    let mut file = OpenOptions::new().create(true).append(true).open(part)?;
    if whole {
        file.set_len(0)?;
    }
    let mut body = response.into_body().into_reader();
    let mut buffer = vec![0; 256 << 10];
    let mut told = Instant::now();
    while !stop.load(Ordering::Relaxed) {
        let n = body.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        file.write_all(&buffer[..n])?;
        done += n as u64;
        ensure!(done <= len, "the file is longer than it should be");
        if told.elapsed() > Duration::from_millis(250) {
            told = Instant::now();
            progress(done);
        }
    }
    ensure!(done > from || whole && done == len, "the server sent nothing");
    Ok(())
}

fn hash(path: &Path) -> Result<String> {
    let mut file = File::open(path)?;
    let mut hash = Sha256::new();
    std::io::copy(&mut file, &mut hash)?;
    Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader},
        net::TcpListener,
        sync::{Arc, Mutex},
    };

    const BODY: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    const SHA: &str = "74e7e5bb9d22d6db26bf76946d40fff3ea9f0346b884fd0694920fccfad15e33";

    /// Serves `BODY`, and closes each connection after `most` bytes. Returns its address and the
    /// ranges it was asked for.
    fn server(most: usize, ranges: bool) -> (String, Arc<Mutex<Vec<usize>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let asked = Arc::new(Mutex::new(vec![]));
        let log = asked.clone();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let head: Vec<String> = BufReader::new(stream.try_clone().unwrap())
                    .lines()
                    .map(Result::unwrap)
                    .take_while(|l| !l.is_empty())
                    .collect();
                let from = head
                    .iter()
                    .find_map(|l| l.to_lowercase().strip_prefix("range: bytes=")?.split('-').next()?.parse().ok())
                    .unwrap_or(0);
                log.lock().unwrap().push(from);
                let (status, from) = if ranges { ("206 Partial Content", from) } else { ("200 OK", 0) };
                let body = &BODY[from..];
                write!(stream, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).unwrap();
                stream.write_all(&body[..body.len().min(most)]).unwrap();
            }
        });
        (address, asked)
    }

    fn wanted(sha256: &'static str) -> [Wanted; 1] {
        [Wanted { name: "file", len: BODY.len() as u64, sha256 }]
    }

    #[test]
    fn a_download_that_is_cut_off_goes_on_where_it_stopped() {
        let dir = tempfile::tempdir().unwrap();
        let (address, asked) = server(10, true);
        let mut last = 0;
        fetch_from(&address, &wanted(SHA), dir.path(), &AtomicBool::new(false), |done| last = done).unwrap();
        assert_eq!(fs::read(dir.path().join("file")).unwrap(), BODY);
        assert_eq!(*asked.lock().unwrap(), [0, 10, 20, 30]);
        assert_eq!(last, 36);
        assert!(!dir.path().join("file.part").exists());
    }

    #[test]
    fn a_server_without_ranges_starts_again() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("file.part"), "0123").unwrap();
        let (address, _) = server(100, false);
        fetch_from(&address, &wanted(SHA), dir.path(), &AtomicBool::new(false), |_| {}).unwrap();
        assert_eq!(fs::read(dir.path().join("file")).unwrap(), BODY);
    }

    #[test]
    fn a_damaged_file_is_thrown_away() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("file.part"), "wrong").unwrap();
        let (address, _) = server(100, true);
        let error = fetch_from(&address, &wanted(SHA), dir.path(), &AtomicBool::new(false), |_| {}).unwrap_err();
        assert!(error.to_string().contains("damaged"), "{error}");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn a_stopped_download_keeps_what_it_has() {
        let dir = tempfile::tempdir().unwrap();
        let (address, _) = server(10, true);
        let stop = AtomicBool::new(false);
        let error = fetch_from(&address, &wanted(SHA), dir.path(), &stop, |done| {
            stop.store(done >= 20, Ordering::Relaxed);
        });
        assert!(error.is_err());
        assert_eq!(fs::read(dir.path().join("file.part")).unwrap(), &BODY[..20]);
    }
}
