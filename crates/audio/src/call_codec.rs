//! What a call does to a voice: squeezed to 32 kilobits a second and unpacked again.
//!
//! libopus itself, because every imitation (a low-pass and some noise) sounds like something else.
use crate::dsp::SAMPLE_RATE;
use opus::{Application, Bandwidth, Bitrate, Channels, Decoder, Encoder};
use std::collections::VecDeque;

/// Opus packets of 20 ms, the length nearly every call program sends.
const PACKET: usize = SAMPLE_RATE as usize / 50;
/// What WebRTC, the call engine of browsers and Electron programs, starts one voice at
/// (`kOpusBitrateFbBps` in its `audio_encoder_opus.cc`).
const BITS_PER_SECOND: i32 = 32_000;

pub struct CallCodec {
    encoder: Encoder,
    decoder: Decoder,
    waiting: Vec<f32>,
    ready: VecDeque<f32>,
    packet: [u8; 1500],
    unpacked: [f32; PACKET],
}

impl CallCodec {
    /// One packet, and what the encoder looks ahead.
    pub const DELAY: usize = PACKET + SAMPLE_RATE as usize * 65 / 10_000;

    /// The narrow band of a telephone, at the rate of a mobile phone.
    pub fn phone() -> Result<Self, opus::Error> {
        let mut codec = Self::new()?;
        codec.encoder.set_max_bandwidth(Bandwidth::Narrowband)?;
        codec.encoder.set_bitrate(Bitrate::Bits(12_000))?;
        Ok(codec)
    }

    pub fn new() -> Result<Self, opus::Error> {
        let mut encoder = Encoder::new(SAMPLE_RATE as u32, Channels::Mono, Application::Voip)?;
        encoder.set_bitrate(Bitrate::Bits(BITS_PER_SECOND))?;
        let mut codec = Self {
            encoder,
            decoder: Decoder::new(SAMPLE_RATE as u32, Channels::Mono)?,
            waiting: Vec::with_capacity(PACKET),
            ready: VecDeque::with_capacity(PACKET * 4),
            packet: [0; 1500],
            unpacked: [0.0; PACKET],
        };
        codec.reset();
        Ok(codec)
    }

    /// Forget the voice so far, before a new take.
    pub fn reset(&mut self) {
        let _ = self.encoder.reset_state();
        let _ = self.decoder.reset_state();
        self.waiting.clear();
        self.ready.clear();
        // One packet ahead, so that any block size finds enough to read.
        self.ready.resize(PACKET, 0.0);
    }

    /// Replaces the block with what the other side hears, one packet later.
    pub fn process(&mut self, block: &mut [f32]) {
        for sample in block {
            self.waiting.push(*sample);
            if self.waiting.len() == PACKET {
                let sent = self.encoder.encode_float(&self.waiting, &mut self.packet).unwrap_or(0);
                // An empty packet is what a lost one looks like, and Opus covers for it.
                let got = self.decoder.decode_float(&self.packet[..sent], &mut self.unpacked, false).unwrap_or(0);
                self.ready.extend(&self.unpacked[..got]);
                self.waiting.clear();
            }
            *sample = self.ready.pop_front().unwrap_or(0.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Level of one tone after the call, in dB against what went in.
    fn passes(hz: f32, block: usize) -> f32 {
        let mut codec = CallCodec::new().unwrap();
        let tone = |n: usize| (n as f32 * hz * std::f32::consts::TAU / SAMPLE_RATE).sin() * 0.2;
        let mut out: Vec<f32> = (0..SAMPLE_RATE as usize).map(tone).collect();
        out.chunks_mut(block).for_each(|b| codec.process(b));
        let later = &out[SAMPLE_RATE as usize / 2..];
        let (mut re, mut im) = (0.0, 0.0);
        for (n, s) in later.iter().enumerate() {
            let turn = n as f32 * hz * std::f32::consts::TAU / SAMPLE_RATE;
            re += s * turn.cos();
            im += s * turn.sin();
        }
        20.0 * (2.0 * re.hypot(im) / later.len() as f32 / 0.2).max(1e-6).log10()
    }

    #[test]
    fn a_voice_gets_through_in_any_block_size() {
        for block in [64, 256, 1000, 2048] {
            let db = passes(300.0, block);
            assert!(db.abs() < 1.5, "{db} dB with blocks of {block}");
        }
    }

    #[test]
    fn the_air_above_a_voice_is_lost() {
        let db = passes(20_500.0, 256);
        assert!(db < -20.0, "{db} dB");
    }
}
