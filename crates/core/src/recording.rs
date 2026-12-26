//! Recordings metadata, markers, and UNIFY platform export presets.
use crate::mixer::Tracks;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    env, fs,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExportPreset {
    Spotify,
    ApplePodcasts,
    YouTube,
    SoundCloud,
    Twitch,
    Broadcast,
    Custom {
        target_lufs: f64,
        true_peak_db: f64,
    },
}

impl ExportPreset {
    pub const BUILTIN: [Self; 6] = [
        Self::Spotify,
        Self::ApplePodcasts,
        Self::YouTube,
        Self::SoundCloud,
        Self::Twitch,
        Self::Broadcast,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Spotify => "Spotify (-14 LUFS)",
            Self::ApplePodcasts => "Apple Podcasts (-16 LUFS)",
            Self::YouTube => "YouTube (-14 LUFS)",
            Self::SoundCloud => "SoundCloud (-14 LUFS)",
            Self::Twitch => "Twitch (-14 LUFS)",
            Self::Broadcast => "Broadcast EBU R128 (-23 LUFS)",
            Self::Custom { .. } => "Custom",
        }
    }

    /// Target integrated loudness (LUFS) and true-peak ceiling (dBTP).
    pub fn loudness(self) -> (f64, f64) {
        match self {
            Self::Spotify => (-14.0, -1.0),
            Self::ApplePodcasts => (-16.0, -1.0),
            Self::YouTube => (-14.0, -1.0),
            Self::SoundCloud => (-14.0, -1.0),
            Self::Twitch => (-14.0, -1.0),
            Self::Broadcast => (-23.0, -1.0),
            Self::Custom {
                target_lufs,
                true_peak_db,
            } => (
                if target_lufs.is_finite() {
                    target_lufs.clamp(-36.0, -6.0)
                } else {
                    -14.0
                },
                if true_peak_db.is_finite() {
                    true_peak_db.clamp(-6.0, -0.1)
                } else {
                    -1.0
                },
            ),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExportFormat {
    #[default]
    Wav24,
    Wav16,
    Flac,
    Mp3 { kbps: u16 },
}

impl ExportFormat {
    pub const ALL: [Self; 4] = [
        Self::Wav24,
        Self::Wav16,
        Self::Flac,
        Self::Mp3 { kbps: 320 },
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Wav24 => "WAV (24-bit)",
            Self::Wav16 => "WAV (16-bit)",
            Self::Flac => "FLAC",
            Self::Mp3 { kbps: 192 } => "MP3 (192 kbps)",
            Self::Mp3 { .. } => "MP3 (320 kbps)",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Wav24 | Self::Wav16 => "wav",
            Self::Flac => "flac",
            Self::Mp3 { .. } => "mp3",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Marker {
    pub time_secs: f64,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RecordingEntry {
    pub id: String,
    pub name: String,
    pub dir: PathBuf,
    pub mix_file: PathBuf,
    pub track_files: Vec<PathBuf>,
    pub created_unix: u64,
    pub duration_secs: f64,
    pub tracks: Tracks,
    pub sample_rate: u32,
    #[serde(default)]
    pub markers: Vec<Marker>,
    /// The voice as the mic sent it, so that another sound can be tried on it later.
    #[serde(default)]
    pub voice_file: Option<PathBuf>,
    /// Loudness of the mix as saved, in LUFS.
    #[serde(default)]
    pub loudness: Option<f64>,
    /// How much automatic levelling changed the mix, in dB.
    #[serde(default)]
    pub levelled_db: Option<f64>,
    /// Up to [`PEAKS`] peaks from 0.0 to 1.0, evenly spread over the mix, for drawing it.
    #[serde(default)]
    pub peaks: Vec<f32>,
}

pub const PEAKS: usize = 600;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RecorderState {
    pub recording: bool,
    pub tracks: Tracks,
    pub name: String,
    pub elapsed_secs: f64,
    pub markers: Vec<Marker>,
    /// Where it is being saved.
    pub dir: Option<PathBuf>,
    pub playing: Option<String>,
    pub play_position_secs: f64,
    pub play_duration_secs: f64,
    /// Seconds of the recording in a second. A service from before it could change says 0, which means 1.
    pub play_speed: f64,
}

pub fn recordings_dir() -> Result<PathBuf> {
    Ok(data_dir()?.join("recordings"))
}

/// Call notes store one file per side. Older recordings can have both files without
/// listing either in the metadata. Transcription and Voice must agree on the pair.
pub fn call_tracks(dir: &Path) -> Option<[PathBuf; 2]> {
    let tracks = [dir.join("you.wav"), dir.join("them.wav")];
    tracks.iter().all(|path| path.is_file()).then_some(tracks)
}

pub fn data_dir() -> Result<PathBuf> {
    let base = match env::var_os("XDG_DATA_HOME") {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(env::var_os("HOME").context("HOME is not set")?)
            .join(".local/share"),
    };
    Ok(base.join("xdm100"))
}

pub fn list_recordings() -> Result<Vec<RecordingEntry>> {
    let root = recordings_dir()?;
    if !root.exists() {
        return Ok(vec![]);
    }
    let mut entries = vec![];
    for item in fs::read_dir(&root).with_context(|| format!("read {}", root.display()))? {
        let Ok(item) = item else { continue };
        let path = item.path();
        if !path.is_dir() {
            continue;
        }
        let meta = path.join("recording.json");
        if let Ok(text) = fs::read_to_string(&meta)
            && let Ok(entry) = serde_json::from_str::<RecordingEntry>(&text)
        {
            entries.push(entry);
        }
    }
    entries.sort_by_key(|a| std::cmp::Reverse(a.created_unix));
    Ok(entries)
}

pub fn save_recording_meta(entry: &RecordingEntry) -> Result<()> {
    fs::create_dir_all(&entry.dir)?;
    let path = entry.dir.join("recording.json");
    let part = path.with_extension("part");
    fs::write(&part, serde_json::to_string_pretty(entry)? + "\n")?;
    fs::rename(&part, &path)?;
    Ok(())
}

/// Resolves `dir` and checks that it is a folder inside the recordings directory. Changing or
/// deleting anything outside it is refused.
pub fn checked_recording_dir(dir: &Path) -> Result<PathBuf> {
    let root = recordings_dir()?;
    let canon_root = fs::canonicalize(&root).unwrap_or(root);
    let canon_dir = fs::canonicalize(dir)?;
    anyhow::ensure!(
        canon_dir.starts_with(&canon_root) && canon_dir != canon_root,
        "refusing to touch path outside recordings directory"
    );
    Ok(canon_dir)
}

/// Deletes a recording for good. For one that is thrown away while it is being made.
pub fn delete_recording(dir: &Path) -> Result<()> {
    let canon_dir = checked_recording_dir(dir)?;
    fs::remove_dir_all(&canon_dir)?;
    Ok(())
}

/// Moves a recording to the desktop's Trash, where it can be put back.
/// `gio` comes with glib on every desktop and follows the Trash standard, so nothing of our own is needed.
/// A recording that cannot go there stays where it is.
pub fn trash_recording(dir: &Path) -> Result<()> {
    let canon_dir = checked_recording_dir(dir)?;
    let done = std::process::Command::new("gio").arg("trash").arg(&canon_dir).output().context("run gio")?;
    let why = String::from_utf8_lossy(&done.stderr);
    anyhow::ensure!(done.status.success(), "The recording is still here, the Trash did not take it: {}", why.trim());
    Ok(())
}

/// Trims a recording name. Returns `None` when nothing is left, and cuts it to 80 characters.
pub fn clean_recording_name(name: &str) -> Option<String> {
    let trimmed = name.trim();
    (!trimmed.is_empty()).then(|| trimmed.chars().take(80).collect())
}

/// Renames a recording folder's entry. Only a folder directly inside the recordings directory
/// is accepted. An empty name leaves the recording as it is.
pub fn rename_recording(dir: &Path, name: &str) -> Result<()> {
    let Some(name) = clean_recording_name(name) else {
        return Ok(());
    };
    let canon_dir = checked_recording_dir(dir)?;
    let root = fs::canonicalize(recordings_dir()?)?;
    anyhow::ensure!(
        canon_dir.parent() == Some(root.as_path()),
        "refusing to rename a folder that is not a recording"
    );
    let meta = canon_dir.join("recording.json");
    let mut entry: RecordingEntry = serde_json::from_str(&fs::read_to_string(&meta)?)?;
    entry.name = name;
    save_recording_meta(&entry)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recording_names_are_trimmed_capped_and_empty_is_none() {
        assert_eq!(clean_recording_name("  Band practice  "), Some("Band practice".into()));
        assert_eq!(clean_recording_name(" \t "), None);
        let long = "x".repeat(100);
        assert_eq!(clean_recording_name(&long).map(|n| n.chars().count()), Some(80));
    }

    #[test]
    fn export_presets_have_valid_loudness_and_custom_clamps() {
        for preset in ExportPreset::BUILTIN {
            let (lufs, tp) = preset.loudness();
            assert!((-24.0..=-14.0).contains(&lufs));
            assert!((-2.0..=-0.5).contains(&tp));
        }
        let custom = ExportPreset::Custom {
            target_lufs: 5.0,
            true_peak_db: 2.0,
        };
        assert_eq!(custom.loudness(), (-6.0, -0.1));
    }
}
