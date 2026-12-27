//! Synthetic recordings only. Run the timing test alone so process CPU and peak RSS belong to it.
use super::*;
use crate::export::export_recording;
use std::{
    fs,
    os::unix::fs::FileExt,
    process::Command,
    time::{Duration, Instant},
};
use xdm100_core::recording::{ExportFormat, ExportPreset};

const RATE: usize = SAMPLE_RATE as usize;

#[test]
fn interrupted_save_keeps_the_last_complete_header_and_metadata() -> Result<()> {
    // A normal drop would finalise the WAV on the worker. Exit a separate test process instead.
    if let Some(root) = std::env::var_os("XDM_CRASH_FIXTURE") {
        let mut rec = Recorder::new();
        rec.start_in(Path::new(&root), Tracks::Stereo, Some("Synthetic".into()), &[])?;
        rec.push_mix(&vec![[0.25; 2]; RATE]);
        let dir = rec.dir().unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !WavFrames::open(&dir.join("mix.wav")).is_ok_and(|wav| wav.len() == RATE) {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(5));
        }
        fs::write(dir.join("recording.part"), b"{")?;
        std::process::exit(17);
    }
    let root = tempfile::tempdir()?;
    let status = Command::new(std::env::current_exe()?)
        .args([
            "--exact",
            "recorder::lab::interrupted_save_keeps_the_last_complete_header_and_metadata",
        ])
        .env("XDM_CRASH_FIXTURE", root.path())
        .status()?;
    assert_eq!(status.code(), Some(17));
    let dir = fs::read_dir(root.path())?.next().unwrap()?.path();
    let entry = load(&dir)?;
    let original = fs::read(&entry.mix_file)?;
    assert_eq!(entry.duration_secs, 0.0);
    analyse_recording(entry.clone(), false)?;
    assert_eq!(load(&dir)?.duration_secs, 1.0);
    fs::write(dir.join("recording.json"), b"{")?;
    assert!(Recorder::new().resume(&dir).is_err());
    assert_eq!(fs::read(&entry.mix_file)?, original);
    Ok(())
}

fn usage() -> (f64, i64) {
    // getrusage includes the reader and writer threads. Linux reports peak RSS in KiB.
    let mut usage = std::mem::MaybeUninit::uninit();
    // SAFETY: getrusage initialises this struct on success, checked before reading it.
    let usage = unsafe {
        assert_eq!(libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()), 0);
        usage.assume_init()
    };
    let seconds = |t: libc::timeval| t.tv_sec as f64 + t.tv_usec as f64 / 1e6;
    (seconds(usage.ru_utime) + seconds(usage.ru_stime), usage.ru_maxrss)
}

fn measure(name: &str, frames: usize, run: impl FnOnce() -> Result<()>) -> Result<()> {
    let cpu = usage().0;
    let start = Instant::now();
    run()?;
    let wall = start.elapsed().as_secs_f64();
    let (end, peak) = usage();
    println!(
        "{name}: {wall:.4} s wall, {:.4} s CPU, {peak} KiB peak RSS, {:.0} frames/s",
        end - cpu,
        frames as f64 / wall
    );
    Ok(())
}

#[test]
#[ignore = "Linux timing test, run alone on a sparse filesystem"]
fn long_recording_pipeline() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut rec = Recorder::new();
    rec.voices = true;
    rec.start_in(root.path(), Tracks::Stereo, Some("Synthetic".into()), &[])?;
    let session = rec.active.take().unwrap();
    let dir = session.entry.dir.clone();
    let mix = session.entry.mix_file.clone();
    session.tx.send(RecMsg::Stop).unwrap();
    assert_eq!(session.worker.join().unwrap(), None);
    drop(session._directory);

    // Hound has no sparse writer. Its empty PCM header ends in the data length.
    // Seek over two hours of zeros, then append eight seconds of repeatable noise.
    let start = 7200 * RATE;
    let frames = 8 * RATE;
    let file = File::options().write(true).open(&mix)?;
    let header = file.metadata()?.len();
    let bytes = (start * 3) as u32;
    file.set_len(header + u64::from(bytes))?;
    file.write_all_at(&(bytes + header as u32 - 8).to_le_bytes(), 4)?;
    file.write_all_at(&bytes.to_le_bytes(), header - 4)?;
    let mut writer = WavWriter::append(&mix)?;
    let mut seed = 0x5eed_u32;
    for _ in 0..frames {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        writer.write_sample((seed as i32) >> 12)?;
    }
    writer.finalize()?;
    let baseline = usage().1;
    measure("playback", frames, || {
        let mut player = AuditionPlayer::open(&mix)?;
        player.seek(7200.0);
        let deadline = Instant::now() + Duration::from_secs(30);
        let mut heard = 0;
        while player.pos < player.len {
            let mut out = [[0.; 2]; 256];
            let before = player.pos;
            player.mix(&mut out);
            if before == player.pos {
                assert!(Instant::now() < deadline);
                thread::sleep(Duration::from_micros(100));
            }
            heard += out.iter().filter(|f| f[0] != 0.).count();
        }
        assert!(heard > frames - 10);
        Ok(())
    })?;
    let copy = root.path().join("selection.wav");
    measure("selection/export", frames, || {
        export_recording(
            &mix,
            &copy,
            ExportPreset::Broadcast,
            ExportFormat::Wav24,
            &[[0., 7200.]],
        )?;
        assert_eq!(WavFrames::open(&copy)?.len(), frames);
        Ok(())
    })?;
    measure("levelling", frames, || {
        let analysis = analyse_mix(&copy, true)?;
        assert!(analysis.levelled_db.is_some() && (analysis.loudness + 16.).abs() < 1.);
        Ok(())
    })?;
    measure("resume and append", RATE, || {
        rec.resume(&dir)?;
        rec.push_mix(&vec![[0.25; 2]; RATE]);
        // Skip the unrelated background analysis of two hours of silence.
        let session = rec.active.take().unwrap();
        session.tx.send(RecMsg::Stop).unwrap();
        assert_eq!(session.worker.join().unwrap(), None);
        assert_eq!(WavFrames::open(&mix)?.len(), start + frames + RATE);
        Ok(())
    })?;
    assert!(usage().1 - baseline < 64 * 1024, "streaming allocated over 64 MiB");
    Ok(())
}
