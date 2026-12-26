//! Deterministic, pure-Rust multi-bus UNIFY mixing engine.
use crate::{
    check::MicCheck,
    compare::{Player, TakeRecorder},
    dsp::{ChannelDsp, SAMPLE_RATE, db_to_lin},
    pads::PadEngine,
    recorder::Recorder,
    studio::StudioChain,
    taste::Taster,
    tune::Listener,
    voice_fx::VoiceFxProcessor,
};
use std::collections::{BTreeMap, HashMap};
use xdm100_core::{
    ipc::Meters,
    mixer::{ActiveActions, Mix, Mixer, PadStatus, Source, Voice},
    protocol::{Effect, Firmware},
    settings::Sound,
    studio::Studio,
};

pub struct MixOutputs {
    pub mixes: BTreeMap<Mix, Vec<[f32; 2]>>,
    pub meters: Meters,
}

/// A pedal can retain a whole second of input, even while that pedal is switched off.
/// Local-only audio must never go through a processor that feeds programs later.
struct Microphone {
    dsp: ChannelDsp,
    pedals: Box<VoiceFxProcessor>,
}

impl Default for Microphone {
    fn default() -> Self {
        Self { dsp: ChannelDsp::new(SAMPLE_RATE), pedals: Box::default() }
    }
}

pub struct MixEngine {
    pub mixer: Mixer,
    pub xdm_sound: Sound,
    pub xdm_firmware: Option<Firmware>,
    pub studio: Studio,
    /// Studio sound for the mixer and recordings. Programs that use the mic get theirs from
    /// [`crate::filter`].
    pub chain: StudioChain,
    pub pads: PadEngine,
    pub recorder: Recorder,
    /// Set while the mic check is on.
    pub check: Option<MicCheck>,
    /// Set while a part of a recording is played over and over.
    pub taste: Option<Taster>,
    pub take: Option<TakeRecorder>,
    pub player: Option<Player>,
    /// Set while the voice set-up listens.
    pub tune: Option<Listener>,
    /// Programs hear nothing from the mixes.
    pub silent: bool,
    private_chain: StudioChain,
    microphones: HashMap<Source, [Microphone; 2]>,
    was_silent: bool,
}

impl Default for MixEngine {
    fn default() -> Self {
        Self::new(Mixer::default())
    }
}

impl MixEngine {
    pub fn new(mixer: Mixer) -> Self {
        let mut engine = Self {
            mixer,
            xdm_sound: Sound::default(),
            xdm_firmware: None,
            studio: Studio::default(),
            chain: StudioChain::live(),
            pads: PadEngine::new(),
            recorder: Recorder::new(),
            check: None,
            taste: None,
            take: None,
            player: None,
            tune: None,
            silent: false,
            private_chain: StudioChain::live(),
            microphones: HashMap::new(),
            was_silent: false,
        };
        engine.prepare_microphones();
        engine
    }

    pub fn set_mixer(&mut self, mixer: Mixer) {
        self.mixer = mixer.complete();
        self.prepare_microphones();
    }

    fn prepare_microphones(&mut self) {
        self.microphones.retain(|source, _| self.mixer.channel(source).is_some());
        for ch in &self.mixer.channels {
            if ch.source.is_mic() {
                self.microphones.entry(ch.source.clone()).or_default();
            }
        }
    }

    /// Run from the settings/command handler, never from a process callback.
    pub(crate) fn prepare_studio(&mut self) {
        if self.studio.on && self.studio.clean.on && self.studio.clean.amount > 0.0 {
            self.chain.prepare_cleaning();
            if self.silent {
                self.private_chain.prepare_cleaning();
            }
        }
    }

    /// Switch even when the mixer is idle throughout a private interval.
    pub(crate) fn set_silent(&mut self, silent: bool) {
        self.silent = silent;
        self.select_microphones();
    }

    fn select_microphones(&mut self) {
        if self.was_silent == self.silent {
            return;
        }
        self.was_silent = self.silent;
        let chain = if self.silent { &mut self.private_chain } else { &mut self.chain };
        chain.discard_audio();
        for mic in self.microphones.values_mut() {
            let mic = &mut mic[usize::from(self.silent)];
            mic.dsp = ChannelDsp::new(SAMPLE_RATE);
            mic.pedals.discard_audio();
        }
    }

    pub fn set_xdm_hardware(&mut self, firmware: Option<Firmware>, sound: Sound) {
        self.xdm_firmware = firmware;
        self.xdm_sound = sound;
    }

    pub fn pad_status(&self) -> BTreeMap<u8, PadStatus> {
        self.pads.statuses()
    }

    pub fn active_actions(&self) -> ActiveActions {
        self.pads.active_actions()
    }

    /// The voice pedals in use now: a held pad's, or the ones on the Mic page.
    pub fn voice(&self) -> Voice {
        self.pads.active_voice().unwrap_or_else(|| self.mixer.voice.clone())
    }

    /// Process one block of `n_frames` across all configured channels and submixes.
    pub fn process(&mut self, n_frames: usize, inputs: &HashMap<Source, Vec<[f32; 2]>>) -> MixOutputs {
        let mut meters = Meters::default();
        let any_listen = self.mixer.channels.iter().any(|c| c.listen);

        // The voice set-up needs the sound before any fader.
        if let (Some(tune), Some(sound)) = (&mut self.tune, inputs.get(&Source::Xdm100)) {
            tune.hear(sound);
        }

        // 1. Measure raw host mic peak for auto-ducking.
        let host_peak = inputs
            .get(&Source::Xdm100)
            .map(|buf| {
                buf.iter()
                    .take(n_frames)
                    .fold(0.0f32, |acc, f| acc.max(f[0].abs()).max(f[1].abs()))
            })
            .unwrap_or(0.0);

        // 2. Render SMART pads audio + global fade / ducking envelopes.
        let mut pad_buf = vec![[0.0f32; 2]; n_frames];
        let (fade_gain, duck_gain, exclude_host_fade) = self.pads.render(&mut pad_buf, host_peak);
        let actions = self.pads.active_actions();
        let backchannel = self.pads.backchannel_sources();
        let effective_voice = self.voice();

        // Share the normal processing with local outputs up to the privacy boundary.
        // During privacy run only the local bank, including its own noise remover.
        self.select_microphones();
        self.private_chain.watched = self.chain.watched;
        let chain = if self.silent { &mut self.private_chain } else { &mut self.chain };
        let bank = usize::from(self.silent);

        // 3. Process each channel buffer: gain, software DSP, Voice FX, track recording, channel meter.
        let mut processed: Vec<(usize, Vec<[f32; 2]>)> =
            Vec::with_capacity(self.mixer.channels.len());
        let xdm_needs_sw_gate = self
            .xdm_firmware
            .is_some_and(|fw| !fw.can_set(Effect::Gate))
            && self.xdm_sound.enabled.contains(&Effect::Gate);

        for (idx, ch) in self.mixer.channels.iter().enumerate() {
            let mut buf = vec![[0.0f32; 2]; n_frames];
            if ch.source == Source::Pads {
                buf.copy_from_slice(&pad_buf);
            } else if let Some(src) = inputs.get(&ch.source) {
                let copy_len = src.len().min(n_frames);
                buf[..copy_len].copy_from_slice(&src[..copy_len]);
            }

            // Software input gain for non-XDM sources
            if ch.source != Source::Xdm100 && ch.gain.abs() > 0.01 {
                let g = db_to_lin(ch.gain as f32);
                for f in &mut buf {
                    f[0] *= g;
                    f[1] *= g;
                }
            }

            // Channel DSP: extra mics run full software APHEX strip; XDM-100 on fw 1.0.0 runs
            // optional software gate fallback if gate is switched on.
            let mut mic = self.microphones.get_mut(&ch.source).map(|m| &mut m[bank]);
            if let Some(mic) = &mut mic {
                match &ch.source {
                    Source::Mic(_) => mic.dsp.process(&mut buf, &ch.sound, false),
                    Source::Xdm100 if xdm_needs_sw_gate => mic.dsp.process(&mut buf, &self.xdm_sound, true),
                    _ => {}
                }
            }

            if ch.source == Source::Xdm100 {
                if let Some(check) = &mut self.check {
                    check.hear(&buf);
                }
                let mut mono: Vec<f32> = buf.iter().map(|f| (f[0] + f[1]) / 2.0).collect();
                self.recorder.push_voice(&mono);
                if let Some(take) = &mut self.take {
                    take.hear(&mono);
                }
                chain.process(&mut mono, &self.studio);
                for (to, s) in buf.iter_mut().zip(mono) {
                    *to = [s; 2];
                }
                meters.studio = chain.meters();
            }

            // Voice FX on microphone channels
            if let Some(mic) = mic && effective_voice.is_active() {
                mic.pedals.process(&mut buf, &effective_voice);
            }

            // Channel peak meter (post-processing, pre-fader)
            let peak = buf.iter().fold([0.0f32; 2], |acc, f| {
                [acc[0].max(f[0].abs()), acc[1].max(f[1].abs())]
            });
            meters.channels.insert(ch.source.key(), peak);

            // Push multitrack channel audio to recorder
            if self.recorder.is_recording() {
                self.recorder.push_track(&ch.source.key(), &buf);
            }

            processed.push((idx, buf));
        }

        // 4. Mix into every submix bus.
        let mut raw_mixes: BTreeMap<Mix, Vec<[f32; 2]>> = BTreeMap::new();
        for mix in Mix::ALL {
            raw_mixes.insert(mix, vec![[0.0f32; 2]; n_frames]);
        }

        if actions.censor {
            let mut bleep = vec![[0.0f32; 2]; n_frames];
            self.pads.render_censor(&mut bleep);
            for mix in Mix::ALL {
                if let Some(bus) = raw_mixes.get_mut(&mix) {
                    bus.copy_from_slice(&bleep);
                }
            }
        } else {
            for &(idx, ref buf) in &processed {
                let ch = &self.mixer.channels[idx];
                if ch.muted {
                    continue;
                }
                let is_host = ch.source == Source::Xdm100;
                let ch_duck = if is_host { 1.0 } else { duck_gain };
                let ch_fade = if is_host && exclude_host_fade {
                    1.0
                } else {
                    fade_gain
                };

                for mix in Mix::ALL {
                    // Solo / Listen applies to human output mixes (Monitor & Headphones).
                    if mix.is_output() && any_listen && !ch.listen {
                        continue;
                    }
                    // Trash-Talk mutes mics & pads into Chat mix while keeping Stream/Recording live.
                    if actions.trash_talk
                        && mix == Mix::Chat
                        && (ch.source.is_mic() || ch.source == Source::Pads)
                    {
                        continue;
                    }
                    // Backchannel mutes chosen sources from Stream & Recording so you can talk privately.
                    if let Some(ref bc) = backchannel
                        && bc.contains(&ch.source)
                        && matches!(mix, Mix::Stream | Mix::Recording)
                    {
                        continue;
                    }

                    let Some(level_db) = ch.level_in(mix) else {
                        continue;
                    };
                    let gain = db_to_lin(level_db as f32) * ch_duck * ch_fade;
                    if let Some(bus) = raw_mixes.get_mut(&mix) {
                        for (dst, src) in bus.iter_mut().zip(buf.iter()) {
                            dst[0] += src[0] * gain;
                            dst[1] += src[1] * gain;
                        }
                    }
                }
            }
        }

        // 5. Apply `hears` routing (e.g. Monitor listening to Stream mix), output gain, mute,
        // soft-clipping protection, audition mix, recorder mix push, and output meters.
        let mut final_mixes: BTreeMap<Mix, Vec<[f32; 2]>> = BTreeMap::new();
        for mix in Mix::ALL {
            let out_cfg = self.mixer.output(mix);
            let source_mix = self.mixer.hears.get(&mix).copied().unwrap_or(mix);
            let mut bus = raw_mixes
                .get(&source_mix)
                .cloned()
                .unwrap_or_else(|| vec![[0.0; 2]; n_frames]);

            let kept_away = self.silent && mix.pipewire_name().is_some() && !mix.is_output();
            if kept_away || out_cfg.muted || out_cfg.level <= xdm100_core::mixer::FADER.min {
                bus.fill([0.0, 0.0]);
            } else {
                let g = db_to_lin(out_cfg.level as f32);
                for f in &mut bus {
                    f[0] = (f[0] * g).clamp(-1.0, 1.0);
                    f[1] = (f[1] * g).clamp(-1.0, 1.0);
                }
            }

            if mix == Mix::Monitor {
                self.recorder.mix_audition(&mut bus);
                self.pads.render_preview(&mut bus);
                if let Some(taste) = &mut self.taste {
                    taste.play(&mut bus);
                    meters.taste = Some(taste.position());
                }
                if let Some(player) = &mut self.player {
                    player.play(&mut bus);
                    meters.compare = Some(player.position());
                }
                if let Some(check) = &mut self.check {
                    check.play(&mut bus, &self.studio, &effective_voice);
                    meters.check = check.played();
                }
            }
            if mix == Mix::Recording && self.recorder.is_recording() {
                self.recorder.push_mix(&bus);
            }

            let peak = bus.iter().fold([0.0f32; 2], |acc, f| {
                [acc[0].max(f[0].abs()), acc[1].max(f[1].abs())]
            });
            meters.mixes.insert(mix, peak);
            final_mixes.insert(mix, bus);
        }

        MixOutputs {
            mixes: final_mixes,
            meters,
        }
    }
}
