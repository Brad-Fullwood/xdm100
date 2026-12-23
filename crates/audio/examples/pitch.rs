//! Prints the pitch of 48 kHz mono sound (f32 on standard input) each hundredth of a second, and the
//! number of syllables, to compare with Praat.
use std::io::Read;
use xdm100_audio::pitch::{melody, syllables};

fn main() {
    let mut bytes = vec![];
    std::io::stdin().read_to_end(&mut bytes).expect("read sound");
    let sound: Vec<f32> = bytes.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
    let pitch = melody(&sound);
    println!("{}", syllables(&sound, &pitch));
    pitch.iter().for_each(|hz| println!("{hz:.1}"));
}
