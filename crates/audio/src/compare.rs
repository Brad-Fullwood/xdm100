//! Talk once, then hear the same words through every sound.
//!
//! [`TakeRecorder`] keeps the untouched voice. [`through`] works out how it sounds with some settings,
//! on a thread of its own. [`Player`] plays the results in step, so that a switch falls in the middle
//! of the same word and no level or filter has to settle first, which a change of live settings would
//! let you hear.
use crate::{
    dsp::{ChannelDsp, SAMPLE_RATE, db_to_lin, lin_to_db},
    study,
    taste::{FADE, GAP, Speaker},
    tune::{self, Spectra},
};
use nnnoiseless::DenoiseState;
use std::sync::Arc;
use xdm100_core::{
    compare::{BOTTOM, Contender, Heard, LONGEST, SHORTEST, SLICES, TONES},
    studio::EQ_FREQ,
    study::Through,
};

const RATE: usize = SAMPLE_RATE as usize;
/// The mic needs a moment to switch its modules off.
const SETTLE: usize = RATE * 4 / 10;

#[derive(Default)]
pub struct TakeRecorder {
    settled: usize,
    sound: Vec<f32>,
    ended: bool,
}

impl TakeRecorder {
    /// Mono sound as it comes from the mic.
    pub fn hear(&mut self, sound: &[f32]) {
        if self.settled < SETTLE {
            self.settled += sound.len();
        } else if !self.ended {
            self.sound.extend(sound);
            self.ended = self.sound.len() >= (LONGEST * SAMPLE_RATE) as usize;
        }
    }

    /// In tenths, because every change goes to every client.
    pub fn seconds(&self) -> f32 {
        (self.sound.len() * 10 / RATE) as f32 / 10.0
    }

    pub fn end(&mut self) {
        self.ended = true;
    }

    /// The sound, once it has ended.
    pub fn finished(&mut self) -> Option<Vec<f32>> {
        self.ended.then(|| std::mem::take(&mut self.sound))
    }
}

/// Cut the quiet before and after the words, and say what is wrong when there are none.
pub fn trim(sound: &[f32]) -> Result<&[f32], &'static str> {
    let levels = levels(sound);
    let top = levels.iter().copied().fold(-120.0, f32::max);
    if top < -60.0 {
        return Err("No words were heard. Is the mic muted?");
    }
    // Speech falls about 30 dB between words, and further only when it stops.
    let loud = |l: &f32| *l > top - 30.0;
    let first = levels.iter().position(loud).unwrap_or_default();
    let last = levels.iter().rposition(loud).unwrap_or_default();
    let edge = RATE * 3 / 10 / SLOT;
    let part = &sound[first.saturating_sub(edge) * SLOT..((last + 1 + edge) * SLOT).min(sound.len())];
    if (part.len() as f32) < SHORTEST * SAMPLE_RATE {
        return Err("That was too short to compare. Say two or three sentences.");
    }
    Ok(part)
}

/// A fiftieth of a second, about as short as the shortest sound of speech.
const SLOT: usize = RATE / 50;
const BLOCK: usize = DenoiseState::FRAME_SIZE;

/// How loud each slot is, in dB.
fn levels(sound: &[f32]) -> Vec<f32> {
    let level = |part: &[f32]| (part.iter().map(|s| s * s).sum::<f32>() / part.len() as f32).sqrt();
    sound.as_chunks::<SLOT>().0.iter().map(|part| lin_to_db(level(part)).max(-120.0)).collect()
}

/// The level that this part of the slots stays under.
fn under(mut levels: Vec<f32>, part: f32) -> f32 {
    levels.sort_unstable_by(f32::total_cmp);
    levels.get((levels.len() as f32 * part) as usize).copied().unwrap_or(-120.0)
}

/// Which slots hold a voice. The keys of a keyboard are as loud as words, and to lose those is no loss.
fn voiced(take: &[f32]) -> Vec<bool> {
    let mut ear = DenoiseState::new();
    let mut heard = |block: &[f32]| ear.process_frame(&mut [0.0; BLOCK], &std::array::from_fn::<_, BLOCK, _>(|i| block[i] * 32768.0));
    let sure: Vec<bool> = take.as_chunks::<SLOT>().0.iter().map(|slot| heard(&slot[..BLOCK]).max(heard(&slot[BLOCK..])) > 0.6).collect();
    // It is sure of the middle of a word, and the soft ends belong to it.
    (0..sure.len()).map(|i| sure[i.saturating_sub(2)..(i + 3).min(sure.len())].contains(&true)).collect()
}

/// What the way from `take` to `sound` did to each pitch of the words, in dB, without what it did to all of them.
fn timbre(take: &[f32], sound: &[f32]) -> Vec<f32> {
    // The words alone: between them a noise remover takes out everything, and that is not its tone.
    let words = |sound: &[f32]| {
        let spectra = Spectra::of(sound);
        let loud = |bins: &[f32]| bins.iter().sum::<f32>();
        let top = spectra.loudest(loud);
        spectra.mean(|bins| loud(bins) > top / 1000.0)
    };
    let (before, after) = (words(take), words(sound));
    let change: Vec<f32> = (0..TONES)
        .map(|i| {
            // Each as wide as the step to the next one, so that single notes of the voice do not stand out.
            let at = |i: f64| EQ_FREQ.value_at((i / (TONES - 1) as f64).clamp(0.0, 1.0)) as f32;
            let (from, to) = (at(i as f64 - 1.0), at(i as f64 + 1.0));
            tune::db(tune::power(&after, from, to)) - tune::db(tune::power(&before, from, to))
        })
        .collect();
    let all = tune::db(after.iter().sum()) - tune::db(before.iter().sum());
    change.into_iter().map(|db| ((db - all).clamp(-24.0, 24.0) * 10.0).round() / 10.0).collect()
}

/// What `sound` is like, and what it lost of the words in `take`.
pub fn look(take: &[f32], sound: &[f32]) -> Heard {
    let (before, after) = (levels(take), levels(sound));
    let top = before.iter().copied().fold(-120.0, f32::max);
    let words = (top - 35.0).max(under(before.clone(), 0.1) + 12.0);
    let voices = voiced(take);
    let all = || before.iter().zip(&after).enumerate().filter(|(_, (b, _))| **b > words);
    let mut said: Vec<(usize, [f32; 2])> = all().filter(|(i, _)| voices.get(*i) == Some(&true)).map(|(i, (b, a))| (i, [*b, *a])).collect();
    if said.len() < 50 {
        // Less than a second: it does not know this voice.
        said = all().map(|(i, (b, a))| (i, [*b, *a])).collect();
    }
    let gain = under(said.iter().map(|(_, [b, a])| a - b).collect(), 0.5);
    let voice = under(said.iter().map(|(_, [_, a])| *a).collect(), 0.5);
    // A compressor turns loud words down and a de-esser the S sounds, and both can still be heard. What
    // is lost is far down for its words, and also far below the rest of the voice.
    let lost: Vec<usize> = said.iter().filter(|(_, [b, a])| a - b < gain - 12.0 && *a < voice - 25.0).map(|(i, _)| *i).collect();
    let part = |slot: usize| slot as f32 / before.len().max(1) as f32;
    let mut cuts: Vec<[f32; 2]> = vec![];
    for slot in &lost {
        match cuts.last_mut() {
            // Less than a tenth of a second between two is one.
            Some([_, to]) if part(*slot) - *to < part(5) => *to = part(slot + 1),
            _ => cuts.push([part(*slot), part(slot + 1)]),
        }
    }
    let peak = |part: &[f32]| lin_to_db(part.iter().fold(0.0f32, |top, s| top.max(s.abs())));
    let slice = sound.len().div_ceil(SLICES).max(1);
    Heard {
        lufs: study::lufs(sound).max(-70.0) as f32,
        room: under(after, 0.1).max(-96.0),
        lost: lost.len() as f32 / said.len().max(1) as f32,
        cuts,
        shape: sound.chunks(slice).map(|part| ((1.0 - peak(part) / BOTTOM).clamp(0.0, 1.0) * 255.0) as u8).collect(),
        tone: timbre(take, sound),
    }
}

/// A take through one sound.
#[derive(Clone, Debug)]
pub struct Track {
    pub sound: Arc<[f32]>,
    pub heard: Heard,
}

/// Work out the take through this sound: a copy of the steps inside the mic, then the studio sound.
pub fn through(take: &[f32], with: &Contender) -> Track {
    let mut mic = ChannelDsp::new(SAMPLE_RATE);
    let mut frames: Vec<[f32; 2]> = take.iter().map(|s| [*s; 2]).collect();
    // Twice, so that the start of the take sounds like its middle.
    mic.process(&mut frames.clone(), &with.sound, false);
    mic.process(&mut frames, &with.sound, false);
    let sound: Vec<f32> = frames.iter().map(|f| f[0]).collect();
    let sound = study::through(&sound, &with.studio);
    Track { heard: look(take, &sound), sound: sound.into() }
}

/// What the player plays.
#[derive(Clone)]
pub struct Playing {
    pub track: Track,
    pub playing: bool,
    pub equal: bool,
    pub through: Through,
}

impl Playing {
    fn gain(&self) -> f32 {
        if self.equal { db_to_lin(study::PLAY as f32 - self.track.heard.lufs) } else { 1.0 }
    }
}

pub struct Player {
    want: Playing,
    /// What was heard before the switch, its gain, and how much of it is left.
    old: Option<(Arc<[f32]>, f32, f32)>,
    gain: f32,
    /// Frames into the take and its gap.
    pos: usize,
    speaker: Speaker,
    /// Falls to 0 before a jump, a pause or another speaker.
    open: f32,
    jump: Option<usize>,
}

impl Player {
    pub fn new(want: Playing) -> Self {
        Self { gain: want.gain(), speaker: Speaker::new(want.through), want, old: None, pos: 0, open: 0.0, jump: None }
    }

    /// Another take starts from the beginning. Another sound of the same take goes on in the same word.
    pub fn set(&mut self, want: Playing) {
        let gain = want.gain();
        if want.track.sound.len() != self.want.track.sound.len() {
            self.old = None;
            (self.pos, self.open) = (0, 0.0);
        } else if !Arc::ptr_eq(&want.track.sound, &self.want.track.sound) || gain != self.gain {
            // A switch during a switch goes on from the louder of the two.
            let going = self.old.take_if(|(_, _, part)| *part >= 0.5);
            self.old = going.or_else(|| Some((self.want.track.sound.clone(), self.gain, 1.0)));
        }
        self.gain = gain;
        self.want = want;
    }

    pub fn seek(&mut self, seconds: f64) {
        let frame = (seconds.max(0.0) * f64::from(SAMPLE_RATE)) as usize;
        self.jump = Some(frame.min(self.want.track.sound.len()));
    }

    /// Seconds into the take that are heard now.
    pub fn position(&self) -> f32 {
        self.pos.saturating_sub(self.speaker.delay()).min(self.want.track.sound.len()) as f32 / SAMPLE_RATE
    }

    pub fn play(&mut self, out: &mut [[f32; 2]]) {
        let step = 1.0 / FADE as f32;
        let length = self.want.track.sound.len();
        let ready = self.speaker.through == self.want.through && self.jump.is_none() && self.want.playing;
        if !ready && self.open == 0.0 {
            if self.speaker.through != self.want.through {
                self.speaker = Speaker::new(self.want.through);
            }
            if let Some(frame) = self.jump.take() {
                self.pos = frame;
            }
            if !self.want.playing {
                return;
            }
        }
        let mut block = vec![0.0; out.len()];
        for to in &mut block {
            let edge = self.pos.min(length.saturating_sub(self.pos)) as f32 * step;
            let at = |sound: &[f32], gain: f32| sound.get(self.pos).map_or(0.0, |s| s * gain) * edge.min(1.0);
            let new = at(&self.want.track.sound, self.gain);
            *to = match &mut self.old {
                Some((sound, gain, part)) => {
                    let mixed = new * (1.0 - *part) + at(sound, *gain) * *part;
                    *part -= step;
                    mixed
                }
                None => new,
            };
            self.old.take_if(|(_, _, part)| *part <= 0.0);
            self.pos = (self.pos + 1) % (length + GAP);
        }
        self.speaker.process(&mut block);
        for (to, s) in out.iter_mut().zip(block) {
            self.open = (self.open + if ready { step } else { -step }).clamp(0.0, 1.0);
            to.iter_mut().for_each(|c| *c = (*c + s * self.open).clamp(-1.0, 1.0));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use xdm100_core::{protocol::Effect, settings::{Param, Sound}};

    fn tone(hz: f32, seconds: f32, loud: f32) -> Vec<f32> {
        (0..(seconds * SAMPLE_RATE) as usize)
            .map(|i| (std::f32::consts::TAU * hz * i as f32 / SAMPLE_RATE).sin() * loud)
            .collect()
    }

    fn playing(sound: Vec<f32>) -> Playing {
        Playing {
            track: Track { heard: look(&sound, &sound), sound: sound.into() },
            playing: true,
            equal: false,
            through: Through::Plain,
        }
    }

    fn heard(player: &mut Player, seconds: f32) -> Vec<f32> {
        let mut out = vec![];
        for _ in 0..(seconds * SAMPLE_RATE) as usize / 256 {
            let mut block = [[0.0; 2]; 256];
            player.play(&mut block);
            out.extend(block.map(|f| f[0]));
        }
        out
    }

    fn rms(sound: &[f32]) -> f32 {
        (sound.iter().map(|s| s * s).sum::<f32>() / sound.len() as f32).sqrt()
    }

    fn jump(sound: &[f32]) -> f32 {
        sound.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max)
    }

    #[test]
    fn a_take_loses_its_quiet_ends_and_must_have_words() {
        let mut take = vec![0.0; RATE];
        take.extend(tone(300.0, 2.0, 0.2));
        take.extend(vec![0.0; RATE * 2]);
        let kept = trim(&take).unwrap();
        assert!((2.5..2.7).contains(&(kept.len() as f32 / SAMPLE_RATE)), "{}", kept.len());
        assert!(trim(&vec![0.0; RATE * 5]).is_err());
        assert!(trim(&tone(300.0, 0.5, 0.2)).is_err());
        let heard = look(kept, kept);
        // 0.2 is -14 dB, and its ends are silent.
        let most = 255.0 * (1.0 - -14.0 / BOTTOM);
        assert!((f32::from(*heard.shape.iter().max().unwrap()) - most).abs() < 2.0);
        assert_eq!((heard.shape.first(), heard.lost), (Some(&0), 0.0));
    }

    #[test]
    fn the_recorder_skips_the_switch_and_ends_by_itself() {
        let mut take = TakeRecorder::default();
        take.hear(&vec![0.9; SETTLE]);
        take.hear(&vec![0.1; RATE]);
        assert_eq!((take.seconds(), take.finished().is_none()), (1.0, true));
        for _ in 0..40 {
            take.hear(&vec![0.1; RATE]);
        }
        let sound = take.finished().unwrap();
        assert_eq!(sound.len(), (LONGEST * SAMPLE_RATE) as usize);
        assert!(sound.iter().all(|s| *s == 0.1));
    }

    #[test]
    fn sounds_that_differ_only_inside_the_mic_are_heard_to_differ() {
        let take = tone(300.0, 2.0, 0.3);
        let plain = Contender { sound: Sound::default().complete(), ..Contender::default() };
        let mut pressed = plain.clone();
        pressed.sound.toggle(Effect::Compressor);
        pressed.sound.set(Param::CompressorThreshold, -40.0);
        pressed.sound.set(Param::CompressorRatio, 4.0);
        let (a, b) = (through(&take, &plain), through(&take, &pressed));
        assert_eq!((a.sound.len(), b.sound.len()), (take.len(), take.len()));
        assert!((rms(&a.sound[RATE..]) - rms(&take[RATE..])).abs() < 0.01);
        let (a, b) = (a.heard, b.heard);
        assert!(a.lufs - b.lufs > 6.0, "{} {}", a.lufs, b.lufs);
        assert_eq!((a.lost, b.lost), (0.0, 0.0));
    }

    fn words(loud: f32) -> Vec<f32> {
        let notes: Vec<_> = (1..12).map(|n| tone(130.0 * n as f32, 0.3, loud / n as f32)).collect();
        (0..notes[0].len()).map(|i| notes.iter().map(|note| note[i]).sum()).collect()
    }

    #[test]
    fn the_tone_of_a_sound_shows_what_all_of_its_steps_did() {
        let word = words(0.15);
        let take: Vec<f32> = (0..6).flat_map(|_| [vec![0.0; word.len() / 2], word.clone()].concat()).collect();
        let plain = Contender { sound: Sound::default().complete(), ..Contender::default() };
        let flat = through(&take, &plain).heard.tone;
        assert_eq!(flat.len(), TONES);
        assert!(flat.iter().all(|db| db.abs() < 0.6), "{flat:?}");
        // Louder alone is no change of tone.
        let louder: Vec<f32> = take.iter().map(|s| s * 0.5).collect();
        assert!(timbre(&take, &louder).iter().all(|db| db.abs() < 0.2));
        // The weight is made inside the mic, without the equaliser.
        let mut deep = plain.clone();
        deep.sound.toggle(Effect::BigBottom);
        deep.sound.set(Param::BigBottomDrive, 80.0);
        deep.sound.set(Param::BigBottomTune, 200.0);
        let deep = through(&take, &deep).heard.tone;
        let at = |hz: f64| (EQ_FREQ.position(hz) * (TONES - 1) as f64).round() as usize;
        assert!(deep[at(130.0)] - deep[at(1000.0)] > 1.0, "{deep:?}");
    }

    #[test]
    fn a_take_that_stops_in_a_word_has_no_false_cut_at_its_end() {
        let word = words(0.15);
        let take: Vec<f32> = (0..6).flat_map(|_| [vec![0.0; word.len() / 2], word.clone()].concat()).collect();
        let mut cleaned = Contender { sound: Sound::default().complete(), ..Contender::default() };
        (cleaned.studio.on, cleaned.studio.clean.on, cleaned.studio.clean.amount) = (true, true, 60.0);
        assert_eq!(through(&take, &cleaned).heard.lost, 0.0);
    }

    #[test]
    fn keys_that_are_gone_are_no_lost_words() {
        let mut seed = 1u32;
        let mut take = vec![];
        for _ in 0..4 {
            take.extend(words(0.15));
            take.extend(tone(100.0, 0.2, 0.0005));
        }
        for i in 0..RATE * 4 {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            take.push((seed as f32 / u32::MAX as f32 - 0.5) * 0.3 * (-((i % (RATE / 6)) as f32) / 300.0).exp());
        }
        let without: Vec<f32> = take.iter().enumerate().map(|(i, s)| if i < RATE * 2 { *s } else { s * 0.003 }).collect();
        let heard = look(&take, &without);
        assert!(heard.lost < 0.02, "{}", heard.lost);
    }

    #[test]
    fn a_sound_that_cuts_into_the_words_is_caught() {
        // Loud words, soft words, and a room.
        let mut take = vec![];
        for _ in 0..4 {
            take.extend(words(0.15));
            take.extend(words(0.012));
            take.extend(tone(100.0, 0.25, 0.0005));
        }
        let mut gate = Contender { sound: Sound::default().complete(), ..Contender::default() };
        let open = through(&take, &gate).heard;
        assert!(open.lost < 0.01 && (-72.0..-66.0).contains(&open.room), "{} {}", open.lost, open.room);
        gate.sound.toggle(Effect::Gate);
        gate.sound.set(Param::GateThreshold, -28.0);
        gate.sound.set(Param::GateRange, Param::GateRange.spec().max);
        gate.sound.set(Param::GateRelease, 50.0);
        let shut = through(&take, &gate).heard;
        assert!(shut.lost > 0.15, "{}", shut.lost);
        // One in each of the four soft words, and in the right place of the first.
        assert_eq!(shut.cuts.len(), 4, "{:?}", shut.cuts);
        assert!(shut.cuts[0][0] > 0.08 && shut.cuts[0][1] < 0.18, "{:?}", shut.cuts);
    }

    #[test]
    fn a_switch_goes_on_in_the_same_place_without_a_click() {
        let mut player = Player::new(playing(tone(500.0, 3.0, 0.2)));
        let mut sound = heard(&mut player, 0.5);
        player.set(playing(tone(500.0, 3.0, 0.1)));
        let before = player.position();
        sound.extend(heard(&mut player, 0.5));
        assert!((player.position() - before - 0.5).abs() < 0.01);
        let most = std::f32::consts::TAU * 500.0 / SAMPLE_RATE * 0.2 * 1.05;
        assert!(jump(&sound) < most, "{}", jump(&sound));
        assert!((rms(&sound[30_000..]) - 0.0707).abs() < 0.002);
    }

    #[test]
    fn equal_loudness_takes_the_difference_away() {
        let level = |loud, equal| {
            let mut player = Player::new(Playing { equal, ..playing(tone(500.0, 3.0, loud)) });
            rms(&heard(&mut player, 1.0)[24_000..])
        };
        assert!((level(0.2, true) / level(0.05, true) - 1.0).abs() < 0.02);
        assert!((level(0.2, false) / level(0.05, false) - 4.0).abs() < 0.1);
    }

    #[test]
    fn it_pauses_jumps_and_starts_again_with_another_take() {
        let mut player = Player::new(playing(tone(500.0, 3.0, 0.2)));
        heard(&mut player, 0.5);
        player.set(Playing { playing: false, ..playing(tone(500.0, 3.0, 0.2)) });
        heard(&mut player, 0.1);
        let stopped = player.position();
        assert!(rms(&heard(&mut player, 0.2)) == 0.0 && player.position() == stopped);
        player.seek(2.0);
        heard(&mut player, 0.05);
        assert_eq!(player.position(), 2.0);
        player.set(playing(tone(500.0, 3.0, 0.2)));
        heard(&mut player, 0.5);
        assert!((player.position() - 2.5).abs() < 0.02);
        player.set(playing(tone(500.0, 2.0, 0.2)));
        assert_eq!(player.position(), 0.0);
        // It goes round after the end and the gap.
        heard(&mut player, 2.6);
        assert!((0.1..0.2).contains(&player.position()), "{}", player.position());
    }
}
