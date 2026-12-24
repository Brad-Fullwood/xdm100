//! What the user can set, with ranges and defaults, and where it is saved.
use crate::{
    calls::CallSettings,
    protocol::{Command, DeviceParam, ENABLED, Effect, Firmware},
    studio::{Amount, Studio},
    values,
    words::WordsSettings,
};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HighPass {
    #[default]
    Off,
    Low,
    High,
}

/// What a press of the mic's knob does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ButtonMode {
    /// Mute the mic, as it does while a RØDE app is open.
    #[default]
    Mute,
    /// Turn direct monitoring on and off, as it does with no app.
    Monitor,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Param {
    GateThreshold,
    GateRange,
    GateAttack,
    GateHold,
    GateRelease,
    GateHysteresis,
    CompressorThreshold,
    CompressorRatio,
    CompressorAttack,
    CompressorRelease,
    CompressorGain,
    ExciterMix,
    ExciterTune,
    BigBottomDrive,
    BigBottomTune,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spec {
    pub label: &'static str,
    pub unit: &'static str,
    pub min: f64,
    pub max: f64,
    pub default: f64,
    /// Slider positions spread evenly by ratio, for times and frequencies.
    pub log: bool,
}

impl Spec {
    pub fn position(&self, value: f64) -> f64 {
        let v = value.clamp(self.min, self.max);
        if self.log {
            (v / self.min).ln() / (self.max / self.min).ln()
        } else {
            (v - self.min) / (self.max - self.min)
        }
    }

    pub fn value_at(&self, position: f64) -> f64 {
        let p = position.clamp(0.0, 1.0);
        if self.log {
            self.min * (self.max / self.min).powf(p)
        } else {
            self.min + p * (self.max - self.min)
        }
    }
}

/// The part of the settings a preset holds.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Sound {
    pub high_pass: HighPass,
    pub enabled: BTreeSet<Effect>,
    pub values: BTreeMap<Param, f64>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub button: ButtonMode,
    /// Hear the mic in headphones plugged into it, with no delay.
    pub monitoring: bool,
    /// dB
    pub monitor_level: f64,
    pub sound: Sound,
}

pub const MONITOR_LEVEL: Spec = Spec {
    label: "Level",
    unit: "dB",
    min: -60.0,
    max: 6.0,
    default: 0.0,
    log: false,
};

impl Sound {
    pub fn get(&self, param: Param) -> f64 {
        self.values
            .get(&param)
            .copied()
            .unwrap_or(param.spec().default)
    }

    pub fn set(&mut self, param: Param, value: f64) {
        let spec = param.spec();
        let value = if value.is_finite() {
            value.clamp(spec.min, spec.max)
        } else {
            spec.default
        };
        self.values.insert(param, value);
    }

    pub fn toggle(&mut self, effect: Effect) {
        if !self.enabled.remove(&effect) {
            self.enabled.insert(effect);
        }
    }

    /// Every value present and within its range.
    pub fn complete(mut self) -> Self {
        for param in Param::ALL {
            self.set(param, self.get(param));
        }
        self
    }

    /// The writes that bring the mic to this sound. An effect gets its values before its switch.
    fn commands(&self, firmware: Firmware) -> Vec<Command> {
        let mut out = vec![Command::set_device(
            DeviceParam::HighPass,
            self.high_pass as u8,
        )];
        for effect in Effect::ALL {
            for param in Param::ALL
                .into_iter()
                .filter(|p| p.effect() == effect && firmware.can_set(effect))
            {
                out.push(Command::set_effect(
                    effect,
                    param.id(),
                    &values::encode(param, self.get(param)),
                ));
            }
            out.push(Command::set_effect(
                effect,
                ENABLED,
                &[self.enabled.contains(&effect) as u8],
            ));
        }
        out
    }
}

impl Settings {
    pub fn complete(mut self) -> Self {
        self.sound = self.sound.complete();
        let level = if self.monitor_level.is_finite() {
            self.monitor_level
        } else {
            MONITOR_LEVEL.default
        };
        self.monitor_level = level.clamp(MONITOR_LEVEL.min, MONITOR_LEVEL.max);
        self
    }

    pub fn commands(&self, firmware: Firmware) -> Vec<Command> {
        let mut out = self.sound.commands(firmware);
        if firmware.can_monitor() {
            // The mic turns 0 to 100 into -60 to +6 dB, rounding down.
            let level = ((self.monitor_level + 60.0) * 100.0 / 66.0).ceil() as u8;
            out.push(Command::set_device(DeviceParam::MonitorLevel, level));
            out.push(Command::set_device(
                DeviceParam::Monitoring,
                self.monitoring as u8,
            ));
        }
        out
    }
}

fn folder() -> Result<PathBuf> {
    let base = match env::var_os("XDG_CONFIG_HOME") {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(env::var_os("HOME").context("HOME is not set")?).join(".config"),
    };
    Ok(base.join("xdm100"))
}

/// `None` when there is no such file.
pub fn read<T: for<'a> Deserialize<'a>>(path: &Path) -> Result<Option<T>> {
    match fs::read_to_string(path) {
        Ok(text) => match serde_json::from_str(&text) {
            Ok(value) => Ok(Some(value)),
            // A file that a full disk or a crash damaged must not keep the service from starting: the microphone
            // would then have no sound at all. It is set aside, not deleted, and the defaults are used.
            // Only a file that is cut off or not JSON at all. One with a value this version does not know, from a
            // newer one, is whole, and stays where it is with the error.
            Err(e) if matches!(e.classify(), serde_json::error::Category::Syntax | serde_json::error::Category::Eof) => {
                let aside = path.with_extension("damaged");
                eprintln!("{} cannot be read ({e}). It is kept as {} and left out.", path.display(), aside.display());
                fs::rename(path, &aside).with_context(|| format!("set {} aside", path.display()))?;
                Ok(None)
            }
            Err(e) => Err(e).with_context(|| format!("read {}", path.display())),
        },
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("read {}", path.display())),
    }
}

pub fn write(path: &Path, value: &impl Serialize) -> Result<()> {
    fs::create_dir_all(path.parent().expect("the settings folder"))?;
    // A crash part way through leaves the old file whole.
    let part = path.with_extension("part");
    fs::write(&part, serde_json::to_string_pretty(value)? + "\n")?;
    fs::rename(&part, path).with_context(|| format!("write {}", path.display()))
}

pub fn load() -> Result<Settings> {
    Ok(read::<Settings>(&folder()?.join("settings.json"))?
        .unwrap_or_default()
        .complete())
}

pub fn save(settings: &Settings) -> Result<()> {
    write(&folder()?.join("settings.json"), settings)
}

/// None at all, RØDE's factory sound, and that one without the keyboard.
pub fn builtin_presets() -> [(&'static str, Preset); 3] {
    let factory = [
        (Param::CompressorThreshold, -20.0),
        (Param::CompressorGain, 2.0),
        (Param::GateThreshold, -45.0),
        (Param::GateRange, 8.0),
        (Param::ExciterMix, 55.0),
        (Param::BigBottomDrive, 55.0),
    ];
    let factory = Sound {
        high_pass: HighPass::Low,
        enabled: [Effect::Compressor, Effect::Exciter, Effect::BigBottom].into(),
        values: factory.into(),
    };
    let plain = |sound: Sound| Preset { sound: sound.complete(), studio: Some(Studio::default()) };
    let quiet = Studio { on: true, clean: Amount { on: true, amount: 100.0 }, ..Studio::default() };
    [
        ("Clean", plain(Sound::default())),
        ("RØDE factory", plain(factory.clone())),
        ("No typing noise", Preset { studio: Some(quiet), ..plain(factory) }),
    ]
}

/// A saved sound: the modules inside the mic, and the studio sound when it was saved with it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preset {
    #[serde(flatten)]
    pub sound: Sound,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub studio: Option<Studio>,
}

/// The user's presets by name.
pub fn presets() -> Result<BTreeMap<String, Preset>> {
    Ok(read(&folder()?.join("presets.json"))?.unwrap_or_default())
}

pub fn save_presets(presets: &BTreeMap<String, Preset>) -> Result<()> {
    write(&folder()?.join("presets.json"), presets)
}

pub fn load_mixer() -> Result<crate::mixer::Mixer> {
    Ok(read::<crate::mixer::Mixer>(&folder()?.join("mixer.json"))?
        .unwrap_or_default()
        .complete())
}

pub fn save_mixer(mixer: &crate::mixer::Mixer) -> Result<()> {
    write(&folder()?.join("mixer.json"), mixer)
}

pub fn load_pads() -> Result<crate::mixer::Pads> {
    Ok(read::<crate::mixer::Pads>(&folder()?.join("pads.json"))?.unwrap_or_default())
}

pub fn save_pads(pads: &crate::mixer::Pads) -> Result<()> {
    write(&folder()?.join("pads.json"), pads)
}

pub fn load_studio() -> Result<Studio> {
    Ok(read::<Studio>(&folder()?.join("studio.json"))?.unwrap_or_default().complete())
}

pub fn save_studio(studio: &Studio) -> Result<()> {
    write(&folder()?.join("studio.json"), studio)
}

pub fn load_calls() -> Result<CallSettings> {
    Ok(read(&folder()?.join("calls.json"))?.unwrap_or_default())
}

pub fn save_calls(calls: &CallSettings) -> Result<()> {
    write(&folder()?.join("calls.json"), calls)
}

pub fn load_words() -> Result<WordsSettings> {
    Ok(read(&folder()?.join("words.json"))?.unwrap_or_default())
}

pub fn save_words(words: &WordsSettings) -> Result<()> {
    write(&folder()?.join("words.json"), words)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_damaged_file_is_set_aside_and_read_as_none() {
        let dir = std::env::temp_dir().join(format!("xdm100-settings-damaged-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        for damaged in ["", "{\"sound\": {"] {
            fs::write(&path, damaged).unwrap();
            assert!(read::<Settings>(&path).unwrap().is_none());
            assert_eq!(fs::read_to_string(dir.join("settings.damaged")).unwrap(), damaged);
            assert!(!path.exists());
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    const OLD: Firmware = Firmware(0x0100);
    const NEW: Firmware = Firmware(0x0110);

    #[test]
    fn gate_values_and_monitoring_wait_for_firmware_that_understands_them() {
        let settings = Settings::default().complete();
        let writes = |firmware| settings.commands(firmware).len();
        // High-pass, four switches, nine values.
        assert_eq!(writes(OLD), 1 + 4 + 9);
        assert_eq!(writes(NEW), 1 + 4 + 15 + 2);
    }

    #[test]
    fn a_change_is_one_command() {
        let before = Settings::default().complete();
        let mut after = before.clone();
        after.sound.set(Param::CompressorGain, 6.0);
        let old = before.commands(NEW);
        assert_eq!(
            after
                .commands(NEW)
                .iter()
                .filter(|c| !old.contains(c))
                .count(),
            1
        );
    }

    #[test]
    fn settings_survive_a_round_trip_and_bad_numbers() {
        let mut settings = Settings::default().complete();
        settings.sound.toggle(Effect::BigBottom);
        settings.sound.set(Param::ExciterTune, 9e9);
        assert_eq!(settings.sound.get(Param::ExciterTune), 5000.0);
        settings.sound.set(Param::ExciterTune, f64::NAN);
        assert_eq!(settings.sound.get(Param::ExciterTune), 3500.0);
        let text = serde_json::to_string(&settings).unwrap();
        assert_eq!(serde_json::from_str::<Settings>(&text).unwrap(), settings);
        assert_eq!(
            serde_json::from_str::<Settings>("{}").unwrap().complete(),
            Settings::default().complete()
        );
    }

    #[test]
    fn presets_from_before_the_studio_sound_still_load() {
        let old = r#"{"Mine": {"high_pass": "low", "enabled": ["gate"], "values": {"gate_range": 8.0}}}"#;
        let presets: BTreeMap<String, Preset> = serde_json::from_str(old).unwrap();
        let mine = &presets["Mine"];
        assert_eq!((mine.sound.high_pass, mine.sound.get(Param::GateRange)), (HighPass::Low, 8.0));
        assert_eq!(mine.studio, None);
        let text = serde_json::to_string(&presets).unwrap();
        assert_eq!(serde_json::from_str::<BTreeMap<String, Preset>>(&text).unwrap(), presets);
    }

    #[test]
    fn unity_monitor_level_is_the_value_the_mic_ships_with() {
        let settings = Settings::default().complete();
        assert!(
            settings
                .commands(NEW)
                .contains(&Command::set_device(DeviceParam::MonitorLevel, 91))
        );
    }
}
