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

fn take(root: &Path) -> Result<RecordingEntry> {
    let mut rec = Recorder::new();
    rec.start_in(root, Tracks::Multi, Some("Synthetic".into()), &["you".into()])?;
    let frames = vec![[0.25; 2]; RATE];
    rec.push_mix(&frames);
    rec.push_track("you", &frames);
    let session = rec.active.take().unwrap();
    session.tx.send(RecMsg::Stop).unwrap();
    assert_eq!(session.worker.join().unwrap(), None);
    Ok(session.entry)
}

fn refused_unchanged(entry: &RecordingEntry) -> Result<()> {
    let snapshot = || {
        [
            &entry.mix_file,
            &entry.track_files[0],
            &entry.dir.join("recording.json"),
        ]
        .map(|p| fs::read(p).unwrap())
    };
    let original = snapshot();
    let mut rec = Recorder::new();
    let refused = rec.resume(&entry.dir).is_err();
    if !refused {
        rec.restart_gap(RATE)?;
        rec.stop(false)?;
    }
    assert!(snapshot() == original, "resume changed the original take");
    assert!(refused);
    Ok(())
}

#[test]
fn clip_stops_only_after_a_successful_start_or_resume() -> Result<()> {
    let root = tempfile::tempdir()?;
    let source = take(root.path())?;
    let other = take(root.path())?;
    for resume in [false, true] {
        let mut rec = Recorder::new();
        rec.play(Some(AuditionPlayer::clip(&source.mix_file, [0., 0.5])?));
        let begin = |rec: &mut Recorder, path: &Path| if resume {
            rec.resume(path)
        } else {
            rec.start_in(path, Tracks::Stereo, Some("Synthetic".into()), &[])
        };
        assert!(begin(&mut rec, &source.mix_file).is_err());
        assert!(rec.state().playing_clip);
        begin(&mut rec, if resume { &other.dir } else { root.path() })?;
        assert!(rec.is_recording() && !rec.is_auditioning(), "resume = {resume}");
        let mut out = [[0.; 2]; 128];
        rec.mix_audition(&mut out);
        assert_eq!(out, [[0.; 2]; 128]);
        rec.stop(false)?;
    }
    Ok(())
}

#[test]
fn clip_open_cannot_outlive_a_take_or_start_during_one() -> Result<()> {
    let root = tempfile::tempdir()?;
    let source = take(root.path())?;
    let clip = || AuditionPlayer::clip(&source.mix_file, [0., 0.5]);
    let mut rec = Recorder::new();
    let request = Arc::new(source.mix_file.clone());
    rec.opening(request.clone());
    rec.start_in(root.path(), Tracks::Stereo, Some("Synthetic".into()), &[])?;
    rec.stop(false)?;
    rec.opened(&request, Ok(clip()?));
    assert!(!rec.is_auditioning(), "a late preview must stay cancelled");

    rec.play(Some(AuditionPlayer::open(&source.mix_file)?));
    rec.start_in(root.path(), Tracks::Stereo, Some("Synthetic".into()), &[])?;
    assert!(rec.is_auditioning() && !rec.state().playing_clip);
    rec.opening(request.clone());
    assert!(rec.opened(&request, Ok(clip()?)).is_some());
    rec.play(Some(clip()?));
    assert!(rec.is_auditioning() && !rec.state().playing_clip);
    rec.play(None);
    rec.opening(request.clone());
    rec.stop(false)?;
    rec.opened(&request, Ok(clip()?));
    assert!(!rec.is_auditioning());
    rec.opening(request.clone());
    rec.opened(&request, Ok(clip()?));
    assert!(rec.state().playing_clip, "a fresh preview works after stop");

    rec.opening(request.clone());
    rec.start_in(root.path(), Tracks::Stereo, Some("Synthetic".into()), &[])?;
    rec.opened(&request, Ok(AuditionPlayer::open(&source.mix_file)?));
    assert!(rec.is_auditioning() && !rec.state().playing_clip, "ordinary playback can finish opening");
    rec.stop(false)?;
    Ok(())
}

#[test]
fn resume_rejects_pcm_after_the_last_header() -> Result<()> {
    let root = tempfile::tempdir()?;
    let entry = take(root.path())?;
    let file = File::options().write(true).open(&entry.mix_file)?;
    file.write_all_at(&vec![123; RATE / 2 * 6], file.metadata()?.len())?;
    refused_unchanged(&entry)
}

#[test]
fn resume_rejects_short_pcm_even_with_a_matching_riff_size() -> Result<()> {
    let root = tempfile::tempdir()?;
    let entry = take(root.path())?;
    let file = File::options().write(true).open(&entry.track_files[0])?;
    let len = file.metadata()?.len() - 6;
    file.set_len(len)?;
    file.write_all_at(&(len as u32 - 8).to_le_bytes(), 4)?;
    refused_unchanged(&entry)
}

#[test]
fn resume_rejects_a_crash_between_track_flushes() -> Result<()> {
    let root = tempfile::tempdir()?;
    let entry = take(root.path())?;
    let mut track = WavWriter::append(&entry.track_files[0])?;
    for _ in 0..2 * RATE {
        track.write_sample(0i32)?;
    }
    track.finalize()?;
    refused_unchanged(&entry)
}

#[test]
fn interrupted_gap_never_promises_unwritten_silence() -> Result<()> {
    let root = tempfile::tempdir()?;
    let entry = take(root.path())?;
    let mut rec = Recorder::new();
    rec.resume(&entry.dir)?;
    // Let the real writer flush just the first second, then lose the acknowledgement.
    let (tx, rx) = sync_channel(1);
    let writer = std::mem::replace(&mut rec.active.as_mut().unwrap().tx, tx);
    let interrupt = thread::spawn(move || {
        let RecMsg::Gap(count, reply) = rx.recv().unwrap() else {
            panic!("expected restart gap")
        };
        assert_eq!(count, 30 * RATE);
        let (done, written) = channel();
        writer.send(RecMsg::Gap(RATE, done)).unwrap();
        written.recv().unwrap().unwrap();
        drop(reply);
    });
    assert!(rec.restart_gap(30 * RATE).is_err());
    interrupt.join().unwrap();
    let saved = load(&entry.dir)?;
    for file in [&entry.mix_file, &entry.track_files[0]] {
        assert_eq!(WavFrames::open(file)?.len(), 2 * RATE);
    }
    assert!(saved.markers[0].label.contains("unknown"), "{:?}", saved.markers);
    Ok(())
}

#[test]
#[ignore = "needs the private small disk in tests/recordings.sh"]
fn full_disk_during_gap() -> Result<()> {
    let root = tempfile::tempdir_in(std::env::var_os("XDM_SMALL_DISK").unwrap())?;
    let entry = take(root.path())?;
    let mut rec = Recorder::new();
    rec.resume(&entry.dir)?;
    let result = rec.restart_gap(30 * RATE);
    let saved = load(&entry.dir)?;
    assert!(
        result.is_err() && saved.markers[0].label.contains("unknown"),
        "{result:?} {:?}",
        saved.markers
    );
    let len = WavFrames::open(&entry.mix_file)?.len();
    assert!((2 * RATE..31 * RATE).contains(&len), "{len}");
    Ok(())
}

#[test]
fn stalled_writer_does_not_count_dropped_audio() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut rec = Recorder::new();
    rec.start_in(root.path(), Tracks::Stereo, Some("Synthetic".into()), &[])?;
    let dir = rec.dir().unwrap().to_owned();
    // Hold the queue still until after the 257th non-blocking push, then drain it into the real writer.
    let (tx, rx) = sync_channel(256);
    let writer = std::mem::replace(&mut rec.active.as_mut().unwrap().tx, tx);
    for _ in 0..257 {
        rec.push_mix(&[[0.25; 2]; 48]);
    }
    rec.active.as_mut().unwrap().tx = writer;
    for msg in rx {
        rec.active.as_ref().unwrap().tx.send(msg).unwrap();
    }
    let elapsed = rec.state().elapsed_secs;
    let result = rec.stop(false);
    assert_eq!(WavFrames::open(&dir.join("mix.wav"))?.len(), 256 * 48);
    assert_eq!(elapsed, 0.256);
    assert!(result.is_err());
    let saved = load(&dir)?;
    assert_eq!(saved.duration_secs, elapsed);
    assert!(saved.markers.iter().any(|m| m.label.contains("missing")));
    Ok(())
}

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
    // A sub-millisecond selection at the hour, then a reopen at the end of the file.
    for _ in 0..2 {
        for end in [3600., 7208.] {
            let mut rec = Recorder::new();
            rec.play(Some(AuditionPlayer::clip(&mix, [end - 0.0005, end]).unwrap()));
            assert_eq!(rec.audition.as_ref().unwrap().pos, end as usize * RATE - 24);
            assert_eq!(super::tests::play(&mut rec, 24).len(), 24);
            assert_eq!(rec.state().play_position_secs, end);
            rec.mix_audition(&mut [[0.; 2]]);
            assert!(rec.audition.is_none());
        }
    }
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
