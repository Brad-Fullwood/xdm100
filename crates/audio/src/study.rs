//! Looks at the voice in a recording, and works out how the same words sound with other settings.
use crate::{
    dsp::{SAMPLE_RATE, db_to_lin},
    export::Loudness,
    pitch::{self, melody, syllables},
    recorder::load,
    studio::{DELAY, Look, QUIET_DB, StudioChain},
    tune::{Spectra, against_usual, db, echo, fit, level, rank, sharpness},
    wav::WavFrames,
};
use anyhow::{Context, Result, ensure};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
use xdm100_core::{
    recording::{RecordingEntry, call_tracks},
    studio::{SPECTRUM, Studio},
    study::{Change, LOOKED_AT, PART, Portrait, ROWS, Study, StudyRequest},
    words::Who,
};

const RATE: usize = SAMPLE_RATE as usize;
/// Levels are compared over this long.
const SLOT: usize = RATE / 20;
/// A shorter gap is part of a word or between two words.
const PAUSE: usize = RATE / 4 / SLOT;
/// Both sounds are played this loud, in LUFS.
pub(crate) const PLAY: f64 = -19.0;

/// A part of a recording to play over and over, and how much louder it gets as recorded and with the
/// studio sound.
#[derive(Clone, Debug)]
pub struct Part {
    pub sound: Arc<[f32]>,
    pub gains: [f32; 2],
}

/// Keeps the last recording, because the same one is asked for again with every turn of a dial.
#[derive(Default)]
pub struct Student {
    open: Option<Open>,
}

struct Open {
    dir: PathBuf,
    file: PathBuf,
    speaker: Option<Who>,
    untouched: bool,
    total: f64,
    /// Level of each slot of the whole recording.
    levels: Vec<f32>,
    speech: Speech,
    portrait: Portrait,
    fitted: Option<Studio>,
}

/// Where the speech is in some sound.
#[derive(Clone, Copy)]
struct Speech {
    /// Level of the noise, and the level that speech starts at.
    floor: f32,
    start: f32,
}

impl Speech {
    fn of(levels: &[f32]) -> Self {
        // Digital silence is not the noise of a room.
        let heard: Vec<f32> = levels.iter().copied().filter(|l| *l > -110.0).collect();
        let (floor, top) = (rank(&heard, 0.05), rank(&heard, 0.95));
        // Without words nothing stands out.
        let start = if heard.is_empty() || top - floor < 12.0 { f32::MAX } else { (floor + 9.0).max(top - 32.0) };
        Self { floor, start }
    }

    fn over(&self, levels: &[f32]) -> f32 {
        let voiced: Vec<f32> = levels.iter().filter(|l| **l > self.start).map(|l| 10f32.powf(l / 10.0)).collect();
        if voiced.is_empty() { 0.0 } else { db(voiced.iter().sum::<f32>() / voiced.len() as f32) - self.floor }
    }
}

fn slots(sound: &[f32]) -> Vec<f32> {
    sound.as_chunks::<SLOT>().0.iter().map(|slot| level(slot)).collect()
}

/// The purest sound of the voice in this recording, and whether it is untouched.
fn voice_file(entry: &RecordingEntry, request: &StudyRequest) -> Result<(PathBuf, bool, Option<Who>)> {
    if let Some([you, them]) = call_tracks(&request.dir) {
        let side = request.speaker.unwrap_or(Who::You);
        let file = if side == Who::Them { them } else { you };
        return Ok((file, false, Some(side)));
    }
    ensure!(request.speaker.is_none(), "The two sides of this call are no longer available separately.");
    if let Some(file) = entry.voice_file.as_ref().filter(|f| f.exists()) {
        return Ok((file.clone(), true, None));
    }
    let track = |name: &str| entry.track_files.iter().find(|f| f.file_stem().is_some_and(|s| s == name));
    let file = track("xdm100").or_else(|| track("you")).unwrap_or(&entry.mix_file);
    Ok((file.clone(), false, None))
}

fn read(file: &Path, from: f64, secs: f64) -> Result<Vec<f32>> {
    let mut wav = WavFrames::open(file)?;
    wav.seek(((from * f64::from(SAMPLE_RATE)) as usize).min(wav.len()))?;
    let mut left = (secs * f64::from(SAMPLE_RATE)).round() as usize;
    let mut sound = Vec::with_capacity(left);
    while left > 0 {
        let frames = wav.read(left.min(RATE))?;
        if frames.is_empty() {
            break;
        }
        left -= frames.len();
        sound.extend(frames.iter().map(|f| (f[0] + f[1]) / 2.0));
    }
    Ok(sound)
}

/// Where a stretch of `secs` starts that has the most speech in it, in seconds.
fn busiest(levels: &[f32], start: f32, secs: f64) -> f64 {
    let length = (secs * f64::from(SAMPLE_RATE)) as usize / SLOT;
    let voiced = |i: usize| usize::from(levels[i] > start);
    let mut count: usize = (0..length.min(levels.len())).map(voiced).sum();
    let mut best = (count, 0);
    for end in length..levels.len() {
        count = count + voiced(end) - voiced(end - length);
        if count > best.0 {
            best = (count, end + 1 - length);
        }
    }
    // Not in the middle of a word when there is a gap just before it.
    let at = (best.1.saturating_sub(20)..best.1).rev().find(|i| levels[*i] <= start).unwrap_or(best.1);
    (at * SLOT) as f64 / f64::from(SAMPLE_RATE)
}

impl Open {
    fn new(dir: &Path, file: PathBuf, untouched: bool, speaker: Option<Who>) -> Result<Self> {
        let mut wav = WavFrames::open(&file).context("This recording has no sound file any more")?;
        ensure!(wav.spec().sample_rate == RATE as u32, "Only recordings at 48 kHz can be looked at.");
        let total = wav.len() as f64 / f64::from(SAMPLE_RATE);
        ensure!(total >= 1.0, "This recording is shorter than a second.");
        let mut levels = Vec::with_capacity(wav.len() / SLOT);
        loop {
            let frames = wav.read(SLOT * 20)?;
            if frames.is_empty() {
                break;
            }
            let mono: Vec<f32> = frames.iter().map(|f| (f[0] + f[1]) / 2.0).collect();
            levels.extend(slots(&mono));
        }
        let speech = Speech::of(&levels);
        let sound = read(&file, busiest(&levels, speech.start, LOOKED_AT), LOOKED_AT)?;
        let (portrait, fitted) = portrait(&sound);
        Ok(Self { dir: dir.into(), file, speaker, untouched, total, levels, speech, portrait, fitted })
    }
}

fn portrait(sound: &[f32]) -> (Portrait, Option<Studio>) {
    let levels = slots(sound);
    let speech = Speech::of(&levels);
    let line = melody(sound);
    // In a noisy room soft words are hardly louder than the noise, but they do have a pitch.
    let sings = |slot: usize| {
        let steps = SLOT / pitch::STEP;
        let part = line.get(slot * steps..(slot + 1) * steps).unwrap_or_default();
        speech.start < f32::MAX && part.iter().filter(|hz| **hz > 0.0).count() * 2 > steps
    };
    let voiced: Vec<usize> = (0..levels.len()).filter(|i| levels[*i] > speech.start || sings(*i)).collect();
    let (Some(first), Some(last)) = (voiced.first(), voiced.last()) else {
        return (Portrait::default(), None);
    };
    let gaps: Vec<usize> = voiced.windows(2).map(|w| w[1] - w[0] - 1).filter(|gap| *gap >= PAUSE).collect();
    let seconds = |slots: usize| (slots * SLOT) as f32 / SAMPLE_RATE;
    let (whole, paused) = (seconds(last - first + 1), seconds(gaps.iter().sum()));

    let sung: Vec<f32> = line.iter().copied().filter(|hz| *hz > 0.0).collect();
    let pitch = (sung.len() >= 50).then(|| [0.05, 0.5, 0.95].map(|part| rank(&sung, part)));
    let half = 12.0 * (rank(&sung, 0.84) / rank(&sung, 0.16)).abs().log2() / 2.0;

    let over = speech.over(&levels);
    let mut portrait = Portrait {
        // Short gaps belong to words, as before a T.
        speech: whole - paused,
        pitch,
        melody: if pitch.is_some() { half } else { 0.0 },
        pace: None,
        pauses: gaps.len() as f32 / (whole / 60.0).max(0.01),
        noise: over,
        echo: echo(sound, speech.floor),
    };
    if whole - paused > 1.0 {
        portrait.pace = Some(syllables(sound, &line) as f32 / (whole - paused));
    }
    let fitted = portrait.is_enough().then(|| {
        let spectra = Spectra::of(sound);
        let voice = spectra.mean(|f| db(f.iter().sum()) > speech.start);
        let still = spectra.mean(|f| db(f.iter().sum()) < speech.floor + 4.0);
        fit(&spectra, &voice, &still, speech.start, over).studio.complete()
    });
    (portrait, fitted)
}

/// The sound as the chain gives it when it has been running for a while, without its delay.
pub(crate) fn through(sound: &[f32], studio: &Studio) -> Vec<f32> {
    // Steady level and the noise remover first get used to the voice.
    let start = &sound[..sound.len().min(5 * RATE)];
    // They look ahead, and after an end in the middle of a word they must not find silence and cut its last sound.
    let after: Vec<f32> = sound.iter().rev().copied().chain(std::iter::repeat(0.0)).take(DELAY).collect();
    let mut out = [start, sound, &after].concat();
    StudioChain::of(&out, studio).process(&mut out, studio);
    out.drain(..start.len() + DELAY);
    out
}

pub(crate) fn lufs(sound: &[f32]) -> f64 {
    let mut loudness = Loudness::new(RATE as u32);
    sound.chunks(RATE).for_each(|part| loudness.add(&part.iter().map(|s| [*s; 2]).collect::<Vec<_>>()));
    loudness.lufs()
}

/// How much louder each of these gets, so that they are equally loud and none is distorted.
fn equal(sounds: [&[f32]; 2]) -> [f32; 2] {
    let gains = sounds.map(|sound| db_to_lin((PLAY - lufs(sound).max(-60.0)) as f32));
    let peaks = [0, 1].map(|i| gains[i] * sounds[i].iter().fold(0.0f32, |top, s| top.max(s.abs())));
    let over = peaks[0].max(peaks[1]).max(0.9) / 0.9;
    gains.map(|gain| gain / over)
}

/// [`SPECTRUM`] levels for each row. 0 is [`QUIET_DB`] and 255 is full scale.
fn picture(sound: &[f32], gain: f32) -> Vec<u8> {
    let mut look = Look::default();
    let rows = sound.len() * ROWS / RATE;
    let mut picture = Vec::with_capacity(rows * SPECTRUM);
    let mut window = vec![0.0; Look::LENGTH];
    for row in 0..rows {
        let middle = (row * 2 + 1) * RATE / ROWS / 2;
        for (i, to) in window.iter_mut().enumerate() {
            let at = (middle + i).checked_sub(Look::LENGTH / 2);
            *to = at.and_then(|at| sound.get(at)).map_or(0.0, |s| s * gain);
        }
        let levels = look.levels(&window);
        picture.extend(levels.iter().map(|db| ((db / QUIET_DB).mul_add(-255.0, 255.0)).round() as u8));
    }
    picture
}

fn change(dry: &[f32], wet: &[f32]) -> Change {
    let mut noise = [0.0; 2];
    let mut tones = [vec![], vec![]];
    let mut sharp = [None; 2];
    for (i, sound) in [dry, wet].into_iter().enumerate() {
        let levels = slots(sound);
        let speech = Speech::of(&levels);
        if speech.start == f32::MAX {
            return Change::default();
        }
        noise[i] = speech.over(&levels);
        let spectra = Spectra::of(sound);
        let voice = spectra.mean(|f| db(f.iter().sum()) > speech.start);
        let still = spectra.mean(|f| db(f.iter().sum()) < speech.floor + 4.0);
        tones[i] = against_usual(&voice, &still);
        sharp[i] = sharpness(&spectra, &voice, speech.start);
    }
    let [before, after] = tones;
    Change {
        tone: before.into_iter().zip(after).map(|((freq, before), (_, after))| (freq, [before, after])).collect(),
        sharp: sharp[0].zip(sharp[1]).map(|(before, after)| [before, after]),
        noise,
    }
}

impl Student {
    pub fn learn(&mut self, request: &StudyRequest) -> (Study, Option<Part>) {
        match self.try_learn(request) {
            Ok((study, part)) => (study, Some(part)),
            Err(e) => {
                let error = Some(format!("{e:#}"));
                let (dir, studio) = (request.dir.clone(), request.studio.clone());
                (Study { dir, speaker: request.speaker, studio, error, ..Study::default() }, None)
            }
        }
    }

    fn try_learn(&mut self, request: &StudyRequest) -> Result<(Study, Part)> {
        // Its sound file changes once, when it is levelled after recording.
        let (file, untouched, speaker) = voice_file(&load(&request.dir)?, request)?;
        let known = self.open.take().filter(|open| open.dir == request.dir && open.file == file && open.speaker == speaker);
        let open = self.open.insert(match known {
            Some(open) => open,
            None => Open::new(&request.dir, file, untouched, speaker)?,
        });
        let secs = PART.min(open.total);
        let from = request.from.unwrap_or_else(|| busiest(&open.levels, open.speech.start, secs));
        let from = from.clamp(0.0, open.total - secs);
        let sound = read(&open.file, from, secs)?;
        let wet = through(&sound, &request.studio);
        let gains = equal([&sound, &wet]);
        let line = melody(&sound);
        let rows = sound.len() * ROWS / RATE;
        let study = Study {
            dir: open.dir.clone(),
            speaker: open.speaker,
            untouched: open.untouched,
            from,
            secs,
            total: open.total,
            before: picture(&sound, gains[0]),
            after: picture(&wet, gains[1]),
            pitch: (0..rows)
                .map(|row| line.get((row * 2 + 1) * RATE / ROWS / 2 / pitch::STEP).copied().unwrap_or(0.0))
                .collect(),
            portrait: open.portrait.clone(),
            change: change(&sound, &wet),
            fitted: open.fitted.clone(),
            studio: request.studio.clone(),
            error: None,
        };
        Ok((study, Part { sound: sound.into(), gains }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export::write_wav_stereo;
    use std::fs;
    use xdm100_core::{mixer::Tracks, recording::save_recording_meta};

    /// Three "syllables" a second with a pitch that goes up and down, a pause of half a second after
    /// each third, in some hiss.
    fn voice(seconds: usize, hiss: f32) -> Vec<[f32; 2]> {
        let (mut turn, mut seed) = (0.0f32, 1u32);
        (0..seconds * RATE)
            .map(|i| {
                let t = i as f32 / SAMPLE_RATE;
                let hz = 110.0 * 2f32.powf((t * 2.0).sin() * 3.0 / 12.0);
                turn = (turn + hz / SAMPLE_RATE).fract();
                let word = t % 1.5;
                let loud = if word < 1.0 { (std::f32::consts::PI * 3.0 * word).sin().powi(2) } else { 0.0 };
                let buzz: f32 =
                    (1..25).map(|k| (std::f32::consts::TAU * turn * k as f32).sin() / k as f32).sum();
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let noise = (seed >> 8) as f32 / (1 << 23) as f32 - 1.0;
                [(buzz * loud * 0.1) + noise * hiss; 2]
            })
            .collect()
    }

    fn recording(name: &str, sound: &[[f32; 2]]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("xdm100-study-{}-{name}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let mix_file = dir.join("mix.wav");
        write_wav_stereo(&mix_file, sound, RATE as u32, 24).unwrap();
        save_recording_meta(&RecordingEntry {
            id: name.into(),
            name: name.into(),
            dir: dir.clone(),
            mix_file,
            track_files: vec![],
            created_unix: 0,
            duration_secs: sound.len() as f64 / f64::from(SAMPLE_RATE),
            tracks: Tracks::Stereo,
            sample_rate: RATE as u32,
            markers: vec![],
            voice_file: None,
            loudness: None,
            levelled_db: None,
            peaks: vec![],
        })
        .unwrap();
        dir
    }

    fn ask(dir: &Path, studio: Studio) -> StudyRequest {
        StudyRequest { dir: dir.into(), speaker: None, from: None, studio }
    }

    #[test]
    fn it_describes_a_voice_and_finds_the_words() {
        // Ten quiet seconds first.
        let mut sound = vec![[0.0; 2]; RATE * 10];
        sound.iter_mut().enumerate().for_each(|(i, f)| *f = [((i * 7919) % 101) as f32 * 1e-5; 2]);
        sound.extend(voice(30, 0.0005));
        let dir = recording("words", &sound);
        let (study, part) = Student::default().learn(&ask(&dir, Studio::default()));
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(study.error, None);
        assert!(study.from >= 9.0, "{}", study.from);
        assert_eq!((study.secs, study.rows(), study.pitch.len()), (12.0, 480, 480));
        assert_eq!(study.before.len(), study.after.len());
        let portrait = &study.portrait;
        let [low, middle, high] = portrait.pitch.unwrap();
        assert!((middle - 110.0).abs() < 6.0 && low > 85.0 && high < 140.0, "{portrait:?}");
        assert!((1.5..3.2).contains(&portrait.melody), "{portrait:?}");
        assert!((2.3..3.6).contains(&portrait.pace.unwrap()), "{portrait:?}");
        assert!((35.0..45.0).contains(&portrait.pauses), "{portrait:?}");
        assert!(portrait.is_enough() && study.fitted.is_some());
        assert_eq!(part.unwrap().sound.len(), 12 * RATE);
    }

    #[test]
    fn studio_sound_is_equally_loud_and_less_noisy() {
        let dir = recording("noisy", &voice(14, 0.004));
        let mut studio = Studio { on: true, ..Studio::default() };
        studio.clean.on = true;
        let mut student = Student::default();
        let (study, part) = student.learn(&ask(&dir, studio.clone()));
        // The same recording with other settings has the same sound as recorded.
        let (off, _) = student.learn(&ask(&dir, Studio { on: false, ..studio.clone() }));
        fs::remove_dir_all(&dir).unwrap();
        assert!(study.change.noise[1] > study.change.noise[0] + 8.0, "{:?}", study.change.noise);
        let part = part.unwrap();
        let wet = through(&part.sound, &studio);
        let loud = |sound: &[f32], gain: f32| lufs(&sound.iter().map(|s| s * gain).collect::<Vec<_>>());
        let apart = loud(&part.sound, part.gains[0]) - loud(&wet, part.gains[1]);
        assert!(apart.abs() < 0.2, "{apart}");
        let differs = |a: &[u8], b: &[u8]| a.iter().zip(b).filter(|(a, b)| a.abs_diff(**b) > 3).count();
        assert!(differs(&study.before, &study.after) > 2000);
        assert!(differs(&off.before, &off.after) < 400, "{}", differs(&off.before, &off.after));
    }

    #[test]
    fn silence_and_missing_recordings_are_said_plainly() {
        let dir = recording("silence", &vec![[0.0; 2]; RATE * 3]);
        let (study, _) = Student::default().learn(&ask(&dir, Studio::default()));
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!((study.error, study.portrait, study.fitted), (None, Portrait::default(), None));
        let (study, part) = Student::default().learn(&ask(&dir, Studio::default()));
        assert!(study.error.unwrap().contains("gone") && part.is_none());
    }

    #[test]
    #[ignore = "needs a recording"]
    fn study_a_recording() {
        let dir = PathBuf::from(std::env::var("RECORDING").unwrap());
        let since = std::time::Instant::now();
        let mut student = Student::default();
        let (study, _) = student.learn(&ask(&dir, Studio { on: true, ..Studio::default() }));
        let first = since.elapsed();
        student.learn(&ask(&dir, Studio { on: true, ..Studio::default() }));
        println!("{first:?} then {:?}, from {} of {}", since.elapsed() - first, study.from, study.total);
        if let Ok(file) = std::env::var("STUDY") {
            fs::write(file, serde_json::to_string(&study).unwrap()).unwrap();
        }
        println!("{:?}\n{:?}\n{:?}", study.portrait, study.change, study.error);
    }
}
