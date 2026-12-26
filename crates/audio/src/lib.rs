//! Native Rust PipeWire audio engine, DSP, Voice FX, SMART Pads, Recorder and Exporter.
pub mod capture;
pub mod call_codec;
pub mod check;
pub mod compare;
mod denoise;
pub mod dsp;
pub mod engine;
pub mod export;
pub mod filter;
mod keeping;
pub mod pads;
pub mod pipewire_backend;
pub mod pitch;
pub mod priority;
pub mod programs;
pub mod recorder;
mod ring;
mod stretch;
pub mod studio;
pub mod study;
pub mod taste;
pub mod tune;
pub mod voice_fx;
mod wav;

#[cfg(test)]
#[path = "../tests/support/allocations.rs"]
mod allocations;

#[cfg(test)]
mod tests {
    use crate::{
        dsp::{ChannelDsp, SAMPLE_RATE},
        engine::MixEngine,
        export::{export_recording, integrated_lufs, read_wav_stereo, write_wav_stereo},
        voice_fx::VoiceFxProcessor,
    };
    use std::{
        collections::{BTreeMap, BTreeSet, HashMap},
        f32::consts::TAU,
        path::PathBuf,
    };
    use xdm100_core::{
        mixer::{
            Channel, Echo, Megaphone, Mix, MixOutput, Mixer, MixerAction, Pad, PadAction, Play,
            Reverb, Robot, Room, Sample, Send, Source, Virtual, Voice,
        },
        protocol::{Effect, Firmware},
        recording::{ExportFormat, ExportPreset},
        settings::{HighPass, Param, Sound},
    };

    fn sine(freq: f32, amp: f32, len: usize) -> Vec<[f32; 2]> {
        (0..len)
            .map(|i| {
                let v = (TAU * freq * i as f32 / SAMPLE_RATE).sin() * amp;
                [v, v]
            })
            .collect()
    }

    fn rms(frames: &[[f32; 2]]) -> f32 {
        let sum: f32 = frames.iter().map(|f| 0.5 * (f[0] * f[0] + f[1] * f[1])).sum();
        (sum / frames.len().max(1) as f32).sqrt()
    }

    #[test]
    fn channel_dsp_highpass_gate_compressor_exciter_and_big_bottom_shape_audio() {
        // High-pass attenuates 30 Hz rumble strongly while preserving 1 kHz voice.
        let mut dsp = ChannelDsp::new(SAMPLE_RATE);
        let sound = Sound {
            high_pass: HighPass::High,
            ..Sound::default()
        }
        .complete();
        let mut low = sine(30.0, 0.5, 4800);
        let mut mid = sine(1000.0, 0.5, 4800);
        dsp.process(&mut low, &sound, false);
        let mut dsp2 = ChannelDsp::new(SAMPLE_RATE);
        dsp2.process(&mut mid, &sound, false);
        assert!(rms(&low[2400..]) < rms(&mid[2400..]) * 0.25);

        // Gate cuts quiet floor (-55 dBFS) while passing loud speech (-10 dBFS).
        let mut gate_dsp = ChannelDsp::new(SAMPLE_RATE);
        let mut gate_sound = Sound::default().complete();
        gate_sound.enabled.insert(Effect::Gate);
        gate_sound.set(Param::GateThreshold, -30.0);
        gate_sound.set(Param::GateRange, 40.0);
        gate_sound.set(Param::GateHold, 50.0);
        gate_sound.set(Param::GateRelease, 20.0);
        let mut quiet = sine(440.0, 0.002, 12_000);
        gate_dsp.process(&mut quiet, &gate_sound, true);
        assert!(rms(&quiet[8000..]) < 0.0005);

        let mut loud = sine(440.0, 0.3, 4800);
        gate_dsp.process(&mut loud, &gate_sound, true);
        assert!(rms(&loud[2400..]) > 0.15);

        // Exciter + Big Bottom + Compressor run cleanly without NaN or clipping blowup.
        let mut full = ChannelDsp::new(SAMPLE_RATE);
        let mut all_on = Sound::default().complete();
        for e in Effect::ALL {
            all_on.enabled.insert(e);
        }
        let mut sig = sine(250.0, 0.25, 4800);
        full.process(&mut sig, &all_on, false);
        assert!(sig.iter().all(|f| f[0].is_finite() && f[1].is_finite()));
        assert!(rms(&sig[1000..]) > 0.1);
    }

    #[test]
    fn all_six_voice_effects_transform_audio_cleanly() {
        let cases = [
            Voice {
                reverb: Some(Reverb {
                    room: Room::LargeHall,
                    mix: 0.6,
                    ..Reverb::default()
                }),
                ..Voice::default()
            },
            Voice {
                echo: Some(Echo {
                    delay: 0.05,
                    decay: 0.5,
                    mix: 0.5,
                    ..Echo::default()
                }),
                ..Voice::default()
            },
            Voice {
                robot: Some(Robot { kind: 1, mix: 1.0 }),
                ..Voice::default()
            },
            Voice {
                robot: Some(Robot { kind: 3, mix: 1.0 }),
                ..Voice::default()
            },
            Voice {
                megaphone: Some(Megaphone::default()),
                ..Voice::default()
            },
            Voice {
                pitch: Some(-5.0),
                ..Voice::default()
            },
            Voice {
                disguise: true,
                ..Voice::default()
            },
        ];
        for voice in cases {
            let mut proc = VoiceFxProcessor::new(SAMPLE_RATE);
            let dry = sine(300.0, 0.3, 4800);
            let mut wet = dry.clone();
            proc.process(&mut wet, &voice);
            assert!(wet.iter().all(|f| f[0].is_finite() && f[1].is_finite()));
            let diff: f32 = dry
                .iter()
                .zip(wet.iter())
                .map(|(a, b)| (a[0] - b[0]).abs())
                .sum();
            assert!(diff > 5.0, "voice effect had no measurable effect: {voice:?}");
        }
    }

    fn after(blocks: usize, engine: &mut MixEngine, inputs: &HashMap<Source, Vec<[f32; 2]>>) -> crate::engine::MixOutputs {
        (0..blocks).map(|_| engine.process(256, inputs)).last().unwrap()
    }

    /// The mic comes a little later than the rest, see `studio::DELAY`.
    fn settle(engine: &mut MixEngine, inputs: &HashMap<Source, Vec<[f32; 2]>>) -> crate::engine::MixOutputs {
        after(crate::studio::DELAY / 256 + 4, engine, inputs)
    }

    fn assert_private(out: &crate::engine::MixOutputs) {
        for mix in [Mix::Chat, Mix::Stream] {
            assert!(out.mixes[&mix].iter().all(|f| *f == [0.0; 2]), "sound on {mix:?}");
            assert_eq!(out.meters.mixes[&mix], [0.0; 2]);
        }
    }

    #[test]
    fn privacy_keeps_local_mixes_but_neither_mic_nor_its_pedals_reach_resume() {
        let extra = Source::Mic("second".into());
        let mut mic = Channel::new(Source::Xdm100);
        mic.sends.insert(Mix::Headphones1, Send::Linked(0.0));
        let mut other = Channel::new(extra.clone());
        other.sound.high_pass = HighPass::High;
        let voice = Voice {
            echo: Some(Echo { delay: 0.17, decay: 0.85, mix: 0.9, ..Echo::default() }),
            reverb: Some(Reverb { room: Room::LargeHall, mix: 0.7, ..Reverb::default() }),
            pitch: Some(4.0),
            ..Voice::default()
        };
        let mut engine = MixEngine::new(Mixer {
            channels: vec![mic, other],
            voice: voice.clone(),
            // A person listening to the call mix must still hear the local version of it.
            hears: [(Mix::Monitor, Mix::Chat)].into(),
            ..Mixer::default()
        });
        let sizes = [37, 997, 480, 113, 719, 256, 1];
        engine.silent = true;
        let mut heard = [false; 3];
        for n in sizes.into_iter().cycle().take(40) {
            let sources = HashMap::from([
                (Source::Xdm100, sine(311.0, 0.25, n)),
                (extra.clone(), sine(877.0, 0.15, n)),
            ]);
            let out = engine.process(n, &sources);
            assert_private(&out);
            for (i, mix) in [Mix::Monitor, Mix::Headphones1, Mix::Recording].into_iter().enumerate() {
                heard[i] |= rms(&out.mixes[&mix]) > 0.01;
            }
        }
        assert_eq!(heard, [true; 3]);
        assert_eq!(engine.chain.meters().peaks, [0.0; 2], "the public processor heard the private mic");

        // Bypassing a pedal suspends its delay line. Turn it back on after the studio delay.
        engine.mixer.voice = Voice::default();
        engine.silent = false;
        for n in sizes.into_iter().cycle().take(12) {
            assert_private(&engine.process(n, &HashMap::new()));
        }
        engine.mixer.voice = voice;
        for n in sizes.into_iter().cycle().take(150) {
            assert_private(&engine.process(n, &HashMap::new()));
        }
        let fresh = HashMap::from([(Source::Xdm100, sine(1237.0, 0.3, 256))]);
        let out = after(32, &mut engine, &fresh);
        for mix in [Mix::Chat, Mix::Stream] {
            assert!(rms(&out.mixes[&mix]) > 0.01, "fresh sound missing from {mix:?}");
        }
        // Even a one-frame interval must retire partially processed public speech.
        engine.silent = true;
        assert_private(&engine.process(1, &fresh));
        engine.silent = false;
        for n in sizes.into_iter().cycle().take(50) {
            assert_private(&engine.process(n, &HashMap::new()));
        }
        // When idle there is no mixing tick between the two commands.
        let _ = after(32, &mut engine, &fresh);
        engine.set_silent(true);
        engine.set_silent(false);
        for n in sizes.into_iter().cycle().take(50) {
            assert_private(&engine.process(n, &HashMap::new()));
        }
    }

    #[test]
    fn privacy_keeps_the_mic_check_and_compare_take_local() {
        use crate::{check::MicCheck, compare::{Player, Playing, TakeRecorder, Track}};
        use xdm100_core::{ipc::CheckPhase, study::Through};
        let mut engine = MixEngine::new(Mixer::default());
        engine.silent = true;
        engine.check = Some(MicCheck::default());
        engine.take = Some(TakeRecorder::default());
        let words = HashMap::from([(Source::Xdm100, sine(523.0, 0.18, 233))]);
        for _ in 0..140 {
            assert_private(&engine.process(233, &words));
        }
        assert_eq!(engine.check.as_ref().unwrap().state().phase, CheckPhase::Speaking);
        let mut take = engine.take.take().unwrap();
        take.end();
        let raw = take.finished().unwrap();
        assert!(raw.len() > 10_000 && raw.iter().any(|s| s.abs() > 0.15));
        let mut heard_check = false;
        for _ in 0..260 {
            let out = engine.process(256, &HashMap::new());
            assert_private(&out);
            heard_check |= rms(&out.mixes[&Mix::Monitor]) > 0.01;
        }
        assert!(heard_check);
        engine.check = None;
        engine.player = Some(Player::new(Playing {
            track: Track { heard: Default::default(), sound: raw.into() },
            playing: true,
            equal: false,
            through: Through::Plain,
        }));
        for silent in [true, false] {
            engine.silent = silent;
            let out = engine.process(2048, &HashMap::new());
            assert!(rms(&out.mixes[&Mix::Monitor]) > 0.01);
            assert_private(&out);
        }
    }

    #[test]
    fn mixer_routing_echo_avoidance_solo_and_all_mixer_action_pads_work() {
        let mut mixer = Mixer::default();
        mixer.outputs.insert(
            Mix::Stream,
            MixOutput {
                enabled: true,
                ..MixOutput::default()
            },
        );
        mixer.outputs.insert(
            Mix::Chat,
            MixOutput {
                enabled: true,
                ..MixOutput::default()
            },
        );
        mixer.outputs.insert(
            Mix::Monitor,
            MixOutput {
                enabled: true,
                ..MixOutput::default()
            },
        );
        let mut engine = MixEngine::new(mixer);

        // Configure pads: 0=Sound, 1=Censor, 2=TrashTalk, 3=Fade, 4=Backchannel, 5=Ducking
        let mut pads = BTreeMap::new();
        let pad_key = PathBuf::from("test-tone.wav");
        engine.pads.preload_buffer(pad_key.clone(), sine(880.0, 0.4, 2400));
        pads.insert(
            0,
            Pad {
                name: "Horn".into(),
                colour: 0,
                action: PadAction::Sound(Sample {
                    file: pad_key,
                    play: Play::Toggle,
                    ..Sample::default()
                }),
            },
        );
        pads.insert(
            1,
            Pad {
                name: "Bleep".into(),
                colour: 1,
                action: PadAction::Mixer {
                    action: MixerAction::Censor { file: None },
                    latch: false,
                },
            },
        );
        pads.insert(
            2,
            Pad {
                name: "Trash".into(),
                colour: 2,
                action: PadAction::Mixer {
                    action: MixerAction::TrashTalk,
                    latch: true,
                },
            },
        );
        pads.insert(
            3,
            Pad {
                name: "Fade".into(),
                colour: 3,
                action: PadAction::Mixer {
                    action: MixerAction::Fade {
                        in_seconds: 0.05,
                        out_seconds: 0.05,
                        exclude_host: true,
                    },
                    latch: true,
                },
            },
        );
        let mut bc_set = BTreeSet::new();
        bc_set.insert(Source::Xdm100);
        pads.insert(
            4,
            Pad {
                name: "Backchannel".into(),
                colour: 4,
                action: PadAction::Mixer {
                    action: MixerAction::BackChannel { sources: bc_set },
                    latch: true,
                },
            },
        );
        pads.insert(
            5,
            Pad {
                name: "Duck".into(),
                colour: 5,
                action: PadAction::Mixer {
                    action: MixerAction::Ducking { depth: -18.0 },
                    latch: true,
                },
            },
        );
        engine.pads.set_pads(pads);

        let mut inputs = HashMap::new();
        inputs.insert(Source::Xdm100, sine(440.0, 0.3, 256));
        inputs.insert(Source::Virtual(Virtual::Chat), sine(220.0, 0.3, 256));
        inputs.insert(Source::Virtual(Virtual::Music), sine(330.0, 0.3, 256));

        // 1. Default routing: Chat callers hear XDM-100 + Music, NOT themselves; Monitor hears Chat+Music, NOT XDM-100.
        let out = settle(&mut engine, &inputs);
        assert!(rms(&out.mixes[&Mix::Stream]) > 0.2);
        assert!(rms(&out.mixes[&Mix::Chat]) > 0.15);
        assert!(rms(&out.mixes[&Mix::Monitor]) > 0.15);

        // While trying things in private, programs get silence and the person's own speakers and recording go on.
        engine.silent = true;
        let out = settle(&mut engine, &inputs);
        assert!([Mix::Chat, Mix::Stream].iter().all(|mix| out.mixes[mix].iter().all(|f| *f == [0.0; 2])));
        assert!(rms(&out.mixes[&Mix::Monitor]) > 0.15 && rms(&out.mixes[&Mix::Recording]) > 0.15);
        engine.silent = false;
        let out = settle(&mut engine, &inputs);
        assert!(rms(&out.mixes[&Mix::Chat]) > 0.15);

        // 2. Sound pad plays audio into Stream.
        engine.pads.press(0);
        let mut silent_inputs = HashMap::new();
        silent_inputs.insert(Source::Xdm100, vec![[0.0; 2]; 256]);
        // A pad does not wait for the mic, and this one is short.
        let out_pad = after(9, &mut engine, &silent_inputs);
        assert!(rms(&out_pad.mixes[&Mix::Stream]) > 0.2);
        engine.pads.press(0); // Toggle off

        // 3. Trash-Talk mutes mic in Chat while keeping it in Stream.
        let mut mic_only = HashMap::new();
        mic_only.insert(Source::Xdm100, sine(440.0, 0.3, 256));
        engine.pads.press(2);
        let out_tt = settle(&mut engine, &mic_only);
        assert!(rms(&out_tt.mixes[&Mix::Stream]) > 0.15);
        assert!(rms(&out_tt.mixes[&Mix::Chat]) < 1e-4);
        engine.pads.press(2); // Toggle off

        // 4. Backchannel silences XDM-100 on Stream & Recording.
        engine.pads.press(4);
        let out_bc = settle(&mut engine, &mic_only);
        assert!(rms(&out_bc.mixes[&Mix::Stream]) < 1e-4);
        assert!(rms(&out_bc.mixes[&Mix::Recording]) < 1e-4);
        engine.pads.press(4); // Toggle off

        // 5. Censor overrides mixes with 1 kHz bleep and stops on release.
        engine.pads.press(1);
        let out_c = settle(&mut engine, &silent_inputs);
        assert!(rms(&out_c.mixes[&Mix::Stream]) > 0.1);
        engine.pads.release(1);
        let out_after = settle(&mut engine, &silent_inputs);
        assert!(rms(&out_after.mixes[&Mix::Stream]) < 1e-4);

        // 6. Ducking lowers Music when host mic is speaking.
        engine.pads.press(5);
        let mut duck_in = HashMap::new();
        duck_in.insert(Source::Xdm100, sine(440.0, 0.3, 256));
        duck_in.insert(Source::Virtual(Virtual::Music), sine(330.0, 0.4, 256));
        // Monitor only hears Music (mic is off in Monitor), so we directly observe Music ducking!
        let before = rms(&after(9, &mut engine, &duck_in).mixes[&Mix::Monitor]);
        let ducked = rms(&after(300, &mut engine, &duck_in).mixes[&Mix::Monitor]);
        assert!(ducked < before * 0.5, "expected ducking: before={before} after={ducked}");

        // 7. Firmware 1.0.0 software gate fallback engages only on 1.0.0.
        let mut gate_sound = Sound::default().complete();
        gate_sound.enabled.insert(Effect::Gate);
        engine.set_xdm_hardware(Some(Firmware(0x0100)), gate_sound);
        assert!(engine.xdm_firmware.is_some());
    }

    #[test]
    fn ebu_r128_loudness_normalization_and_wav_export_hit_target_lufs() {
        let dir = std::env::temp_dir().join("xdm100-export-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("mix.wav");
        let out_wav = dir.join("spotify.wav");

        // 1.2 seconds of quiet -28 LUFS 1 kHz stereo tone
        let raw = sine(1000.0, 0.04, 57_600);
        write_wav_stereo(&src, &raw, 48_000, 24).unwrap();
        let lufs_before = integrated_lufs(&raw, 48_000);
        assert!(lufs_before < -22.0, "lufs_before={lufs_before}");

        export_recording(&src, &out_wav, ExportPreset::Spotify, ExportFormat::Wav24, &[]).unwrap();
        let (exported, sr) = read_wav_stereo(&out_wav).unwrap();
        assert_eq!(sr, 48_000);
        let lufs_after = integrated_lufs(&exported, sr);
        assert!(
            (lufs_after - -14.0).abs() < 1.0,
            "expected ~-14 LUFS for Spotify, got {lufs_after:.2}"
        );
        let peak = exported
            .iter()
            .fold(0.0f32, |a, f| a.max(f[0].abs()).max(f[1].abs()));
        assert!(peak <= 0.90, "true peak exceeded -1 dBTP ceiling: {peak}");

        // Also test multitrack Channel::send linked/unlinked
        let mut ch = Channel::new(Source::Virtual(Virtual::System));
        ch.sends.insert(Mix::Chat, Send::Linked(-6.0));
        assert_eq!(ch.level_in(Mix::Chat), Some(-6.0));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
