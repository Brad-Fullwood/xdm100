//! Runs studio sound over a file, to measure or listen to a change of it:
//! `ffmpeg -i in.wav -f f32le -ac 1 -ar 48000 - | cargo run --release --example studio -- '{"on":true,"clean":{"on":true}}' | ffmpeg -f f32le -ar 48000 -i - out.wav`
use std::io::{Read, Write};
use xdm100_audio::studio::StudioChain;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let studio = serde_json::from_str(&std::env::args().nth(1).ok_or("give the settings as JSON")?)?;
    let mut bytes = vec![];
    std::io::stdin().read_to_end(&mut bytes)?;
    let mut sound: Vec<f32> = bytes.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
    let mut chain = StudioChain::of(&sound, &studio);
    let start = std::time::Instant::now();
    for (i, part) in sound.chunks_mut(480).enumerate() {
        chain.process(part, &studio);
        if i % 50 == 0 {
            let m = chain.meters();
            eprintln!("{:6.2} s  voice {:.2}  clean -{:4.1}  deess -{:4.1}  steady {:+5.1}", i as f32 / 100.0, m.voice, m.clean, m.deess, m.steady);
        }
    }
    eprintln!("{:.4} of real time", start.elapsed().as_secs_f32() / (sound.len() as f32 / 48_000.0));
    let out: Vec<u8> = sound.iter().flat_map(|s| s.to_le_bytes()).collect();
    Ok(std::io::stdout().write_all(&out)?)
}
