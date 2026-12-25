//! Voice set-up: listen to the empty room, then to the voice, and work out the settings for both.
//!
//! [`Listener`] collects the sound in the audio engine. [`advise`] does the arithmetic, which takes
//! too long for the thread that moves sound.
use crate::dsp::{SAMPLE_RATE, lin_to_db};
use realfft::{RealFftPlanner, num_complex::Complex32};
use xdm100_core::{
    gain,
    protocol::Effect,
    settings::{HighPass, Param, Sound},
    studio::{Finding, Grade, Studio, Tune},
};

const RATE: usize = SAMPLE_RATE as usize;
/// Levels are compared over this long.
const SLOT: usize = RATE / 20;
/// The mic's own modules need a moment to switch off, and a stream can start with a click.
const SETTLE: usize = RATE * 6 / 10;
const ROOM: usize = RATE * 3;
/// After this long the room is taken as it is, noises and all.
const ROOM_MAX: usize = RATE * 10;
/// How much speech is needed, without the pauses.
const SPEECH: usize = RATE * 8;
/// Give up when nobody has said anything for this long.
const PATIENCE: usize = RATE * 15;
const SPEECH_MAX: usize = RATE * 45;
/// Below this the mic is muted or sends nothing.
const NOTHING_DB: f32 = -110.0;

/// What was collected, as the mic delivers it.
#[derive(Clone, Debug, Default)]
pub struct Heard {
    pub room: Vec<f32>,
    pub speech: Vec<f32>,
}

enum Phase {
    Settle(usize),
    Room,
    Speech { floor: f32, voiced: usize, silent: usize },
    Finished,
    Failed(&'static str),
}

pub struct Listener {
    phase: Phase,
    heard: Heard,
    slot: Vec<f32>,
    /// Slots of the room, and how many of them came before the last noise.
    levels: Vec<f32>,
    listened: usize,
}

impl Default for Listener {
    fn default() -> Self {
        Self {
            phase: Phase::Settle(SETTLE),
            heard: Heard::default(),
            slot: Vec::with_capacity(SLOT),
            levels: vec![],
            listened: 0,
        }
    }
}

pub(crate) fn level(sound: &[f32]) -> f32 {
    10.0 * (sound.iter().map(|s| s * s).sum::<f32>() / sound.len().max(1) as f32 + 1e-14).log10()
}

/// The value that this part of the list lies below.
pub(crate) fn rank(values: &[f32], part: f32) -> f32 {
    let mut sorted = values.to_vec();
    sorted.sort_by(f32::total_cmp);
    sorted.get((sorted.len().saturating_sub(1) as f32 * part) as usize).copied().unwrap_or(-140.0)
}

impl Listener {
    pub fn state(&self) -> Tune {
        match self.phase {
            Phase::Settle(_) => Tune::Quiet { left: seconds(ROOM) },
            // Rounded, because every change goes to every client.
            Phase::Room => {
                Tune::Quiet { left: (seconds(ROOM.saturating_sub(self.levels.len() * SLOT)) * 10.0).round() / 10.0 }
            }
            Phase::Speech { voiced, .. } => {
                Tune::Speak { heard: (voiced as f32 / SPEECH as f32 * 50.0).round().min(50.0) / 50.0 }
            }
            Phase::Finished => Tune::Speak { heard: 1.0 },
            Phase::Failed(why) => Tune::Failed(why.into()),
        }
    }

    /// The sound, once there is enough of it.
    pub fn finished(&mut self) -> Option<Heard> {
        matches!(self.phase, Phase::Finished).then(|| std::mem::take(&mut self.heard))
    }

    pub fn hear(&mut self, block: &[[f32; 2]]) {
        for frame in block {
            self.slot.push((frame[0] + frame[1]) / 2.0);
            if self.slot.len() == SLOT {
                self.hear_slot();
                self.slot.clear();
            }
        }
    }

    fn hear_slot(&mut self) {
        let now = level(&self.slot);
        match &mut self.phase {
            Phase::Settle(left) => {
                *left = left.saturating_sub(SLOT);
                if *left == 0 {
                    self.phase = Phase::Room;
                }
            }
            Phase::Room => {
                self.listened += SLOT;
                self.levels.push(now);
                self.heard.room.extend(&self.slot);
                // Somebody spoke or something fell: start again, a few times.
                if self.levels.len() >= 6 && now > rank(&self.levels, 0.5) + 14.0 && self.listened < ROOM_MAX {
                    self.levels.clear();
                    self.heard.room.clear();
                }
                if self.heard.room.len() >= ROOM {
                    self.phase = if rank(&self.levels, 0.9) < NOTHING_DB {
                        Phase::Failed("The mic sends no sound. Is it muted?")
                    } else if rank(&self.levels, 0.9) > rank(&self.levels, 0.1) + 20.0 {
                        Phase::Failed("It did not get quiet, so the room could not be heard. Wait until nobody talks, then try again.")
                    } else {
                        Phase::Speech { floor: rank(&self.levels, 0.8), voiced: 0, silent: 0 }
                    };
                }
            }
            Phase::Speech { floor, voiced, silent } => {
                self.heard.speech.extend(&self.slot);
                if now > (*floor + 9.0).max(-70.0) {
                    *voiced += SLOT;
                    *silent = 0;
                } else {
                    *silent += SLOT;
                }
                if *voiced >= SPEECH || (self.heard.speech.len() >= SPEECH_MAX && *voiced >= SPEECH / 2) {
                    self.phase = Phase::Finished;
                } else if *silent >= PATIENCE || self.heard.speech.len() >= SPEECH_MAX {
                    self.phase = Phase::Failed("No voice heard. Sit where you sit on calls, and read the text aloud.");
                }
            }
            Phase::Finished | Phase::Failed(_) => {}
        }
    }
}

fn seconds(frames: usize) -> f32 {
    frames as f32 / SAMPLE_RATE
}

/// Settings for this voice in this room, and why.
#[derive(Clone, Debug)]
pub struct Advice {
    pub gain_db: f32,
    pub sound: Sound,
    pub studio: Studio,
    pub findings: Vec<Finding>,
}

const FFT: usize = 4096;
const HOP: usize = FFT / 2;

/// Power in each bin, averaged over the frames that `keep` takes.
pub(crate) struct Spectra {
    /// One spectrum for each hop.
    frames: Vec<Vec<f32>>,
}

impl Spectra {
    pub fn of(sound: &[f32]) -> Self {
        let fft = RealFftPlanner::<f32>::new().plan_fft_forward(FFT);
        let window: Vec<f32> =
            (0..FFT).map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / FFT as f32).cos()).collect();
        // A Hann window keeps 3/8 of the power. A bin and its mirror image count together.
        let scale = 2.0 / (0.375 * (FFT as f32).powi(2));
        let mut bins = vec![Complex32::default(); FFT / 2 + 1];
        let frames = (0..)
            .map(|i| i * HOP)
            .take_while(|at| at + FFT <= sound.len())
            .filter_map(|at| {
                let mut part: Vec<f32> = sound[at..at + FFT].iter().zip(&window).map(|(s, w)| s * w).collect();
                fft.process(&mut part, &mut bins).ok()?;
                Some(bins.iter().map(|c| c.norm_sqr() * scale).collect())
            })
            .collect();
        Self { frames }
    }

    pub fn loudest(&self, loud: impl Fn(&[f32]) -> f32) -> f32 {
        self.frames.iter().map(|f| loud(f)).fold(0.0, f32::max)
    }

    pub fn mean(&self, keep: impl Fn(&[f32]) -> bool) -> Vec<f32> {
        let mut sum = vec![0.0; FFT / 2 + 1];
        let mut count = 0usize;
        for frame in self.frames.iter().filter(|f| keep(f)) {
            sum.iter_mut().zip(frame).for_each(|(sum, bin)| *sum += bin);
            count += 1;
        }
        sum.iter_mut().for_each(|s| *s /= count.max(1) as f32);
        sum
    }
}

fn bin(freq: f32) -> usize {
    (freq * FFT as f32 / SAMPLE_RATE).round() as usize
}

pub(crate) fn power(spectrum: &[f32], from: f32, to: f32) -> f32 {
    spectrum[bin(from)..=bin(to).min(FFT / 2)].iter().sum()
}

pub(crate) fn db(power: f32) -> f32 {
    10.0 * (power + 1e-14).log10()
}

/// The level of one pitch in dB, sharp enough to tell pitches 2 Hz apart in 3 seconds of sound.
fn tone(sound: &[f32], freq: f32) -> f32 {
    let turn = std::f64::consts::TAU / sound.len() as f64;
    let step = std::f64::consts::TAU * f64::from(freq) / f64::from(SAMPLE_RATE);
    let (mut re, mut im) = (0.0f64, 0.0f64);
    for (i, s) in sound.iter().enumerate() {
        let (sin, cos) = (step * i as f64).sin_cos();
        let part = f64::from(*s) * (1.0 - (turn * i as f64).cos());
        re += part * cos;
        im += part * sin;
    }
    db((2.0 * (re * re + im * im) / (sound.len() as f64).powi(2)) as f32)
}

/// How loud speech is in each third of an octave, averaged over many people and languages, in dB.
/// From Byrne and others, "An international comparison of long-term average speech spectra", 1994.
const USUAL: [(f32, f32); 21] = [
    (100.0, 54.4),
    (125.0, 57.7),
    (160.0, 56.8),
    (200.0, 60.2),
    (250.0, 60.3),
    (315.0, 59.0),
    (400.0, 62.1),
    (500.0, 62.1),
    (630.0, 60.5),
    (800.0, 56.8),
    (1000.0, 53.7),
    (1250.0, 53.0),
    (1600.0, 52.0),
    (2000.0, 48.7),
    (2500.0, 48.1),
    (3150.0, 46.8),
    (4000.0, 45.6),
    (5000.0, 44.5),
    (6300.0, 44.3),
    (8000.0, 43.7),
    (10_000.0, 43.4),
];

/// How much more of each third of an octave this voice has than usual, in dB.
pub(crate) fn against_usual(voice: &[f32], room: &[f32]) -> Vec<(f32, f32)> {
    let third = 2f32.powf(1.0 / 6.0);
    let mut over: Vec<(f32, f32)> = USUAL
        .iter()
        .map(|&(freq, usual)| {
            let (from, to) = (freq / third, freq * third);
            let (all, noise) = (power(voice, from, to), power(room, from, to));
            // What the room adds is not the voice.
            (freq, db((all - noise).max(all * 0.05)) - usual)
        })
        .collect();
    let middle: Vec<f32> = over.iter().filter(|(f, _)| (250.0..=4000.0).contains(f)).map(|(_, d)| *d).collect();
    let middle = middle.iter().sum::<f32>() / middle.len() as f32;
    over.iter_mut().for_each(|(_, d)| *d -= middle);
    over
}

fn average(over: &[(f32, f32)], from: f32, to: f32) -> f32 {
    let part: Vec<f32> = over.iter().filter(|(f, _)| (from..=to).contains(f)).map(|(_, d)| *d).collect();
    part.iter().sum::<f32>() / part.len().max(1) as f32
}

/// Seconds a sound needs to fall by 60 dB in this room, from how fast the voice falls after words.
/// Words also fade by themselves, so the fastest falls say most about the room.
pub(crate) fn echo(speech: &[f32], floor: f32) -> Option<f32> {
    const STEP: usize = RATE / 100;
    // Over 30 ms, because shorter ones jump about within a word.
    let levels: Vec<f32> = speech.windows(3 * STEP).step_by(STEP).map(level).collect();
    let mut falls = vec![];
    let mut at = 1;
    while at + 1 < levels.len() {
        let top = levels[at];
        at += 1;
        if top < levels[at - 2] || top <= levels[at] || top < floor + 28.0 {
            continue;
        }
        // From 5 dB under the top to 25 dB under it, without getting louder on the way.
        let (mut least, mut from) = (top, None);
        for (n, &now) in levels[at..].iter().enumerate() {
            if now > least + 4.0 {
                break;
            }
            least = least.min(now);
            if from.is_none() && now < top - 5.0 {
                from = Some(n);
            }
            if let Some(from) = from
                && now < top - 25.0
            {
                falls.push((n - from) as f32 * 0.01 * 3.0);
                at += n;
                break;
            }
        }
    }
    (falls.len() >= 3).then(|| rank(&falls, 0.25))
}

fn finding(grade: Grade, what: &str, heard: String, advice: impl Into<String>) -> Finding {
    Finding { grade, what: what.into(), heard, advice: advice.into() }
}

/// How much noise removal a voice needs that is this many dB louder than the noise.
fn clean_for(over: f32) -> f32 {
    let clean = ((50.0 - over) / 25.0).clamp(0.0, 1.0) * 45.0 + 45.0;
    (clean / 5.0).round() * 5.0
}

/// How loud the S sounds are against the voice in dB, from frames with most of their power up high.
pub(crate) fn sharpness(speech: &Spectra, voice: &[f32], start: f32) -> Option<f32> {
    let hiss: Vec<f32> = speech
        .frames
        .iter()
        .filter(|f| power(f, 4500.0, 11_000.0) > power(f, 200.0, 3500.0))
        .map(|f| db(power(f, 4500.0, 11_000.0)))
        .filter(|l| *l > start)
        .collect();
    (hiss.len() >= 3).then(|| rank(&hiss, 0.8) - db(voice.iter().sum()))
}

/// Studio sound for a voice.
pub(crate) struct Fitted {
    pub studio: Studio,
    pub usual: Vec<(f32, f32)>,
}

/// `voice` and `still` are the mean spectra with and without speech, `start` is the level that speech
/// starts at, and `over` is how far speech is above the noise.
pub(crate) fn fit(speech: &Spectra, voice: &[f32], still: &[f32], start: f32, over: f32) -> Fitted {
    // Tone: go half of the way to the usual voice, and a little over it where words are told apart.
    let usual = against_usual(voice, still);
    let mut studio = Studio { on: true, ..Studio::default() };
    let parts = [(100.0, 160.0), (200.0, 400.0), (800.0, 1250.0), (2500.0, 5000.0), (8000.0, 10_000.0)];
    let extra = [0.0, -0.5, 0.0, 1.5, 0.5];
    // More low end soon sounds thick, and more nose never helps.
    let most = [2.5, 0.5, 0.5, 4.0, 3.0];
    for (((band, (from, to)), extra), most) in studio.eq.bands.iter_mut().zip(parts).zip(extra).zip(most) {
        let off = average(&usual, from, to);
        // There is nothing here to lift.
        let gain = if off < -18.0 { 0.0 } else { (extra - off * 0.5).clamp(-5.0, most) };
        band.gain = f64::from((gain * 2.0).round() / 2.0);
    }
    // Lifting the top also lifts the hiss.
    if over < 35.0 {
        studio.eq.bands[4].gain = studio.eq.bands[4].gain.min(1.0);
    }
    studio.eq.on = true;

    let over_it = sharpness(speech, voice, start).unwrap_or(-40.0) + 11.0;
    studio.deess.on = over_it > 0.0;
    studio.deess.amount = f64::from((over_it / 9.0).clamp(0.0, 1.0) * 45.0 + 40.0).round();
    studio.clean.on = true;
    studio.clean.amount = f64::from(clean_for(over));
    studio.steady.on = true;
    studio.steady.amount = 70.0;
    Fitted { studio, usual }
}

/// `gain_db` is the input gain during the recording.
pub fn advise(heard: &Heard, gain_db: f32) -> Result<Advice, String> {
    let slots = |sound: &[f32]| sound.as_chunks::<SLOT>().0.iter().map(|s| level(s)).collect::<Vec<f32>>();
    let floor = rank(&slots(&heard.room), 0.5);
    let levels = slots(&heard.speech);
    let start = (rank(&slots(&heard.room), 0.8) + 9.0).max(-70.0);
    let voiced: Vec<f32> = levels.iter().copied().filter(|l| *l > start).collect();
    if voiced.len() < 40 {
        return Err("Too little speech to judge. Read the whole text aloud.".into());
    }
    let mut findings = vec![];

    // Gain. The loudest syllables decide, not a single click.
    let peaks: Vec<f32> = heard
        .speech
        .as_chunks::<SLOT>()
        .0
        .iter()
        .map(|slot| lin_to_db(slot.iter().fold(0.0f32, |top, s| top.max(s.abs()))))
        .collect();
    let loud = rank(&peaks, 0.97);
    let clipped = heard.speech.iter().filter(|s| s.abs() > 0.985).count() > 20;
    // How far over is unknown once it clips.
    let needed = gain_db + gain::TARGET_PEAK_DB - loud - if clipped { 6.0 } else { 0.0 };
    let gain_to = needed.round().clamp(0.0, gain::MAX_DB);
    let change = gain_to - gain_db;
    let set_gain = if change.abs() < 1.0 {
        format!("The gain stays at {gain_to:.0} dB.")
    } else {
        format!("The gain went from {gain_db:.0} to {gain_to:.0} dB.")
    };
    // The page judges the level of the last seconds by the same number and the same limits.
    let most = rank(&peaks, 0.8) + change;
    findings.push(if clipped {
        finding(Grade::Fair, "Level", "Your loudest words were distorted.".into(), set_gain)
    // A few dB short is made up on the computer, and the noise of the mic stays far below.
    } else if needed > gain::MAX_DB + 1.5 && most < -36.0 {
        finding(
            Grade::Poor,
            "Level",
            format!("Too quiet, even at the full {:.0} dB of gain.", gain::MAX_DB),
            "Move the mic to about a hand's width from your mouth. Half the distance is 6 dB louder.",
        )
    } else if needed > gain::MAX_DB + 1.5 && most < -28.0 {
        finding(
            Grade::Fair,
            "Level",
            format!("A little quiet, at the full {:.0} dB of gain.", gain::MAX_DB),
            "Steady level makes up for it. A hand's width from the mic is best.",
        )
    } else if needed > gain::MAX_DB - 1.0 {
        finding(
            if needed > gain::MAX_DB + 1.5 { Grade::Fair } else { Grade::Good },
            "Level",
            "Loud enough, with no gain left.".into(),
            format!("{set_gain} Stay at least this close. A hand's width is best."),
        )
    } else if needed > gain::MAX_DB - 6.0 {
        finding(
            Grade::Good,
            "Level",
            format!("Loud enough, with {gain_to:.0} of the {:.0} dB of gain.", gain::MAX_DB),
            format!("{set_gain} Closer to the mic, your voice gets fuller and the room quieter."),
        )
    } else {
        finding(Grade::Good, "Level", "Loud and clear, with room for a raised voice.".into(), set_gain)
    });
    let shift = gain_to - gain_db;

    // Noise.
    let mean = |levels: &[f32]| db(levels.iter().map(|l| 10f32.powf(l / 10.0)).sum::<f32>() / levels.len() as f32);
    let over = mean(&voiced) - floor;
    let grade = match over {
        o if o >= 42.0 => Grade::Good,
        o if o >= 28.0 => Grade::Fair,
        _ => Grade::Poor,
    };
    let how = ["Quiet room", "Some noise", "Noisy"][grade as usize];
    findings.push(finding(
        grade,
        "Noise",
        format!("{how}: your voice is {over:.0} dB louder than the room."),
        format!("Noise removal is on at {:.0}%, for fans and also for keys.", clean_for(over)),
    ));

    let (room, speech) = (Spectra::of(&heard.room), Spectra::of(&heard.speech));
    let still = room.mean(|_| true);
    let voice = speech.mean(|f| db(f.iter().sum()) > start);

    // Hum of the mains stands far above what is beside it.
    let hum: Vec<f32> = [50.0, 100.0, 150.0, 200.0, 250.0]
        .into_iter()
        .filter(|f| tone(&heard.room, *f) > [-11.0, -7.0, 7.0, 11.0].map(|by| tone(&heard.room, f + by)).iter().sum::<f32>() / 4.0 + 15.0)
        .map(|f| tone(&heard.room, f))
        .collect();
    let hums = hum.len() >= 2 && rank(&hum, 1.0) > mean(&voiced) - 50.0;
    if hums {
        findings.push(finding(
            Grade::Fair,
            "Hum",
            "There is a mains hum under your voice.".into(),
            "Noise removal takes most of it out. Another USB port, or the charger further away, can cure it.",
        ));
    }

    // Nothing in speech is below 75 Hz. The higher cut is only for rumble under a high voice.
    let deep = db(power(&voice, 80.0, 145.0)) - db(power(&voice, 155.0, 320.0));
    let rumbles = db(power(&still, 40.0, 150.0)) > mean(&voiced) - 32.0;
    let high_pass = if rumbles && deep < -12.0 { HighPass::High } else { HighPass::Low };

    if let Some(time) = echo(&heard.speech, floor) {
        let (grade, how, advice) = match time {
            t if t < 0.40 => (Grade::Good, "Your room has little echo.", "Nothing to do."),
            t if t < 0.70 => (Grade::Fair, "Your room has some echo.", "No setting takes echo out. Sit closer to the mic."),
            _ => (
                Grade::Poor,
                "Your room has a lot of echo.",
                "No setting takes echo out. Sit closer to the mic, and put something soft behind it.",
            ),
        };
        findings.push(finding(grade, "Echo", how.into(), advice));
    }

    let Fitted { studio, usual } = fit(&speech, &voice, &still, start, over);
    let names = ["body", "mud", "nose", "clarity", "air"];
    let most = |sign: f64| {
        let bands = studio.eq.bands.iter().zip(names);
        bands.max_by(|a, b| (a.0.gain * sign).total_cmp(&(b.0.gain * sign))).filter(|(b, _)| b.gain * sign >= 1.0)
    };
    let tone = [("more", most(1.0)), ("less", most(-1.0))]
        .into_iter()
        .filter_map(|(how, band)| band.map(|(band, name)| format!("{how} {name} ({:+.1} dB)", band.gain)))
        .collect::<Vec<_>>();
    // What the equaliser is about to put right, in the words of someone who listens.
    let faults: Vec<_> = studio
        .eq
        .bands
        .iter()
        .zip([["thin", "heavy"], ["hollow", "boxy"], ["far away", "nasal"], ["dull", "hard"], ["closed in", "sharp at the top"]])
        .filter(|(band, _)| band.gain.abs() >= 1.5)
        .map(|(band, [little, much])| (band.gain.abs(), if band.gain > 0.0 { little } else { much }))
        .collect();
    let worst = faults.iter().max_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, fault)| *fault);
    let muffled = average(&usual, 2500.0, 5000.0) < -5.0;
    let boomy = average(&usual, 100.0, 400.0) > 6.0;
    findings.push(finding(
        if muffled || boomy || worst.is_some() { Grade::Fair } else { Grade::Good },
        "Tone",
        match (muffled, boomy, worst) {
            (true, ..) => "Your voice sounds a little muffled here.".into(),
            (_, true, _) => "Your voice sounds a little boomy here.".into(),
            (.., Some(fault)) => format!("Your voice sounds a little {fault} here."),
            _ => "Your voice sounds natural.".into(),
        },
        if tone.is_empty() {
            "The equaliser stays almost flat.".into()
        } else {
            format!("The equaliser gives it {}.", tone.join(" and "))
        },
    ));

    if studio.deess.on {
        findings.push(finding(
            Grade::Fair,
            "S sounds",
            "Your S sounds are sharp.".into(),
            format!("The de-esser softens them, at {:.0}%.", studio.deess.amount),
        ));
    }

    // The compressor in the mic evens out syllables, and steady level the minutes.
    let (usual_level, loud_level) = (rank(&voiced, 0.5) + shift, rank(&voiced, 0.95) + shift);
    let mut sound = Sound { high_pass, ..Sound::default() };
    sound.enabled.insert(Effect::Compressor);
    let threshold = (usual_level + 1.0).round();
    sound.set(Param::CompressorThreshold, f64::from(threshold));
    sound.set(Param::CompressorRatio, 3.0);
    sound.set(Param::CompressorAttack, 10.0);
    sound.set(Param::CompressorRelease, 150.0);
    sound.set(Param::CompressorGain, f64::from(((loud_level - threshold) * 0.4).clamp(0.0, 4.0).round()));
    let swing = rank(&voiced, 0.90) - rank(&voiced, 0.50);
    findings.push(finding(
        Grade::Good,
        "Loudness",
        format!("Your loud and normal words are {swing:.0} dB apart."),
        "The compressor evens out words. Steady level keeps you as loud when you lean back.",
    ));
    findings.push(finding(
        Grade::Good,
        "Steps",
        format!("On: Compressor, De-noise, {}Equaliser and Steady.", if studio.deess.on { "De-esser, " } else { "" }),
        "Off: Gate, Exciter and Big Bottom. They are a matter of taste, so add them yourself.",
    ));
    Ok(Advice { gain_db: gain_to, sound: sound.complete(), studio: studio.complete(), findings })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Noise with the usual spectrum of a voice, in syllables, with an echo that falls by 60 dB in
    /// `echo` seconds.
    fn speech(peak: f32, echo: f32, seconds: usize) -> Vec<f32> {
        let mut seed = 1u32;
        let mut state = [0.0f32; 2];
        let decay = 10f32.powf(-3.0 / (echo * SAMPLE_RATE));
        let mut envelope = 0.0f32;
        let mut out: Vec<f32> = (0..seconds * RATE)
            .map(|i| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let white = (seed >> 8) as f32 / (1 << 23) as f32 - 1.0;
                // About -6 dB an octave over 500 Hz, and little below 100 Hz.
                state[0] += (white - state[0]) * 0.065;
                state[1] += (state[0] - state[1]) * 0.013;
                let speaks = i % (RATE * 14 / 10) < RATE * 7 / 10;
                envelope = if speaks { 1.0 } else { envelope * decay };
                (state[0] - state[1]) * envelope
            })
            .collect();
        let top = out.iter().fold(0.0f32, |t, s| t.max(s.abs()));
        out.iter_mut().for_each(|s| *s *= peak / top);
        out
    }

    fn noise(level: f32, frames: usize) -> Vec<f32> {
        let mut seed = 7u32;
        (0..frames)
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                ((seed >> 8) as f32 / (1 << 23) as f32 - 1.0) * level
            })
            .collect()
    }

    fn heard(peak: f32, echo: f32, room: f32) -> Heard {
        let speech = speech(peak, echo, 14);
        let noise = noise(room, speech.len());
        Heard { room: noise[..ROOM].to_vec(), speech: speech.iter().zip(&noise).map(|(a, b)| a + b).collect() }
    }

    fn found<'a>(advice: &'a Advice, what: &str) -> &'a Finding {
        advice.findings.iter().find(|f| f.what == what).unwrap()
    }

    fn stereo(sound: &[f32]) -> Vec<[f32; 2]> {
        sound.iter().map(|s| [*s; 2]).collect()
    }

    #[test]
    fn it_listens_to_the_room_and_then_to_the_voice() {
        let mut listener = Listener::default();
        listener.hear(&stereo(&noise(0.0005, RATE * 4)));
        assert_eq!(listener.state(), Tune::Speak { heard: 0.0 });
        assert!(listener.finished().is_none());
        listener.hear(&stereo(&heard(0.3, 0.2, 0.0005).speech));
        let Tune::Speak { heard } = listener.state() else { panic!() };
        assert!(heard > 0.4, "{heard}");
        listener.hear(&stereo(&self::heard(0.3, 0.2, 0.0005).speech));
        let heard = listener.finished().unwrap();
        assert_eq!(heard.room.len(), ROOM);
        assert!(heard.speech.len() >= SPEECH);
    }

    #[test]
    fn a_word_during_the_quiet_part_starts_it_again() {
        let mut listener = Listener::default();
        listener.hear(&stereo(&noise(0.0005, RATE * 2)));
        listener.hear(&stereo(&noise(0.2, RATE / 5)));
        listener.hear(&stereo(&noise(0.0005, RATE * 2)));
        assert!(matches!(listener.state(), Tune::Quiet { .. }));
        listener.hear(&stereo(&noise(0.0005, RATE * 2)));
        assert_eq!(listener.state(), Tune::Speak { heard: 0.0 });
    }

    #[test]
    fn talking_through_the_quiet_part_is_reported() {
        let mut listener = Listener::default();
        listener.hear(&stereo(&heard(0.3, 0.2, 0.0005).speech));
        assert!(matches!(listener.state(), Tune::Failed(why) if why.contains("quiet")), "{:?}", listener.state());
    }

    #[test]
    fn a_muted_mic_and_silence_are_reported() {
        let mut listener = Listener::default();
        listener.hear(&vec![[0.0; 2]; RATE * 4]);
        assert!(matches!(listener.state(), Tune::Failed(why) if why.contains("muted")));
        let mut listener = Listener::default();
        listener.hear(&stereo(&noise(0.0005, RATE * 20)));
        assert!(matches!(listener.state(), Tune::Failed(why) if why.contains("No voice")));
    }

    #[test]
    fn the_gain_brings_the_loudest_words_to_the_target() {
        let advice = advise(&heard(0.1, 0.2, 0.0001), 12.0).unwrap();
        assert!((advice.gain_db - 23.0).abs() <= 1.0, "{}", advice.gain_db);
        assert_eq!(found(&advice, "Level").grade, Grade::Good);
        let far = |level| {
            let advice = advise(&heard(level, 0.2, 0.0001), 36.0).unwrap();
            (advice.gain_db, found(&advice, "Level").grade)
        };
        assert_eq!([far(0.05), far(0.02), far(0.008)], [(36.0, Grade::Fair), (36.0, Grade::Fair), (36.0, Grade::Poor)]);
    }

    #[test]
    fn distorted_words_lower_the_gain() {
        let mut loud = heard(3.0, 0.2, 0.0001);
        loud.speech.iter_mut().for_each(|s| *s = s.clamp(-1.0, 1.0));
        let advice = advise(&loud, 30.0).unwrap();
        assert!(advice.gain_db <= 16.0, "{}", advice.gain_db);
        assert!(found(&advice, "Level").heard.contains("distorted"));
    }

    #[test]
    fn a_noisy_room_gets_more_noise_removal() {
        let quiet = advise(&heard(0.3, 0.2, 0.0001), 20.0).unwrap();
        let noisy = advise(&heard(0.3, 0.2, 0.01), 20.0).unwrap();
        assert_eq!(found(&quiet, "Noise").grade, Grade::Good);
        assert_ne!(found(&noisy, "Noise").grade, Grade::Good);
        assert!(noisy.studio.clean.amount > quiet.studio.clean.amount + 15.0);
    }

    #[test]
    fn it_hears_the_echo_of_a_room() {
        for (time, grade) in [(0.2, Grade::Good), (0.55, Grade::Fair), (1.1, Grade::Poor)] {
            let advice = advise(&heard(0.4, time, 0.0001), 20.0).unwrap();
            assert_eq!(found(&advice, "Echo").grade, grade, "{time}");
        }
    }

    #[test]
    fn mains_hum_is_named() {
        let mut hums = heard(0.3, 0.2, 0.0001);
        for sound in [&mut hums.room, &mut hums.speech] {
            for (i, s) in sound.iter_mut().enumerate() {
                let turn = i as f32 / SAMPLE_RATE * std::f32::consts::TAU;
                *s += [50.0, 100.0, 150.0].map(|f: f32| (turn * f).sin() * 0.002).iter().sum::<f32>();
            }
        }
        assert!(advise(&hums, 20.0).unwrap().findings.iter().any(|f| f.what == "Hum"));
        assert!(!advise(&heard(0.3, 0.2, 0.001), 20.0).unwrap().findings.iter().any(|f| f.what == "Hum"));
    }

    #[test]
    fn a_dull_voice_gets_more_clarity() {
        let mut dull = heard(0.3, 0.2, 0.0001);
        let mut state = [0.0f32; 2];
        for s in &mut dull.speech {
            state[0] += (*s - state[0]) * 0.15;
            state[1] += (state[0] - state[1]) * 0.15;
            *s = state[1];
        }
        let (dull, plain) = (advise(&dull, 20.0).unwrap(), advise(&heard(0.3, 0.2, 0.0001), 20.0).unwrap());
        assert!(dull.studio.eq.bands[3].gain > plain.studio.eq.bands[3].gain, "{:?}", dull.studio.eq);
        assert!(dull.studio.eq.bands[3].gain >= 3.0);
    }

    /// `XDM100_VOICE=file.f32` with mono 48 kHz floats, the first 3 seconds of it an empty room.
    #[test]
    #[ignore = "needs a recording"]
    fn report_on_a_recording() {
        let bytes = std::fs::read(std::env::var("XDM100_VOICE").unwrap()).unwrap();
        let sound: Vec<f32> = bytes.as_chunks().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
        let heard = Heard { room: sound[..ROOM].to_vec(), speech: sound[ROOM..].to_vec() };
        let advice = advise(&heard, 30.0).unwrap();
        for f in &advice.findings {
            println!("{:?} {}: {} {}", f.grade, f.what, f.heard, f.advice);
        }
        println!("{:?} {:?}", advice.studio.eq.bands.map(|b| b.gain), advice.sound);
        println!("echo {:?}", echo(&heard.speech, level(&heard.room)));
    }
}
