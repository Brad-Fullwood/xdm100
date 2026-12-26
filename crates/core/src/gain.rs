//! Input gain. The mic has it as a USB audio control, so WirePlumber sets it and restores it on plug.
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::{
    io::Read,
    process::{Command, Stdio},
    time::Duration,
};

pub const MAX_DB: f32 = 36.0;
/// The link group of every stream that belongs to this app.
pub const LINK_GROUP: &str = "xdm100.unify";
pub const NODE: &str = "alsa_input.usb-R__DE_R__DE_XDM-100_";
const RATE: usize = 48_000;
/// Loudest speech peaks end up here, which leaves room for a raised voice.
pub const TARGET_PEAK_DB: f32 = -9.0;

pub struct Source {
    id: u64,
    pub name: String,
    pub gain_db: f32,
}

fn run(program: &str, args: &[&str]) -> Result<Vec<u8>> {
    let out = crate::apps::pipewire_command(program)
        .args(args)
        .output()
        .with_context(|| format!("run {program}"))?;
    ensure!(
        out.status.success(),
        "{program} failed: {}",
        String::from_utf8_lossy(&out.stderr).trim()
    );
    Ok(out.stdout)
}

/// The mic's PipeWire source, or `None` when it is unplugged.
pub fn source() -> Result<Option<Source>> {
    let dump: Vec<Value> = serde_json::from_slice(&run("pw-dump", &["Node"])?)?;
    Ok(find(&dump))
}

fn find(dump: &[Value]) -> Option<Source> {
    dump.iter().find_map(|node| {
        let info = &node["info"];
        let name = info["props"]["node.name"]
            .as_str()
            .filter(|n| n.starts_with(NODE))?;
        let volume = info["params"]["Props"]
            .as_array()?
            .iter()
            .find_map(|p| p["channelVolumes"][0].as_f64())?;
        Some(Source {
            id: node["id"].as_u64()?,
            name: name.into(),
            gain_db: volume_to_db(volume as f32),
        })
    })
}

fn volume_to_db(volume: f32) -> f32 {
    (MAX_DB + 20.0 * volume.max(1e-6).log10()).clamp(0.0, MAX_DB)
}

/// `wpctl` takes the cube root of the linear volume.
fn db_to_wpctl(db: f32) -> f32 {
    10f32.powf((db.clamp(0.0, MAX_DB) - MAX_DB) / 20.0).cbrt()
}

pub fn set(source: &Source, db: f32) -> Result<()> {
    run(
        "wpctl",
        &[
            "set-volume",
            &source.id.to_string(),
            &format!("{:.4}", db_to_wpctl(db)),
        ],
    )
    .map(drop)
}

/// Listen while the user talks and return the gain that suits their voice.
pub fn assist(source: &Source, listen: Duration) -> Result<f32> {
    let mut recorder = Command::new("pw-record")
        // Without --raw, pw-record writes a big-endian .snd file to stdout.
        .args([
            "--raw",
            "--target",
            &source.name,
            // WirePlumber gives the plain mic to the app's own link group, and studio sound to
            // everything else.
            "-P",
            &format!("node.link-group={LINK_GROUP}"),
            "--channels",
            "1",
            "--rate",
            "48000",
            "--format",
            "f32",
            "-",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("run pw-record")?;
    let mut bytes = vec![0; (listen.as_secs_f32() * RATE as f32) as usize * 4];
    let read = recorder
        .stdout
        .take()
        .expect("piped")
        .read_exact(&mut bytes);
    let _ = recorder.kill();
    let _ = recorder.wait();
    read.context("record from the mic")?;
    let samples: Vec<f32> = bytes
        .as_chunks()
        .0
        .iter()
        .map(|b| f32::from_le_bytes(*b))
        .collect();
    suggest(&samples, source.gain_db)
}

fn suggest(samples: &[f32], gain_db: f32) -> Result<f32> {
    // The first 200 ms can hold a click from the stream starting.
    let mut peaks: Vec<f32> = samples[RATE / 5..]
        .as_chunks::<{ RATE / 20 }>()
        .0
        .iter()
        .map(|frame| frame.iter().fold(0f32, |peak, s| peak.max(s.abs())))
        .collect();
    ensure!(peaks.len() >= 20, "the recording is too short");
    peaks.sort_by(f32::total_cmp);
    let db = |fraction: f32| {
        20.0 * peaks[((peaks.len() - 1) as f32 * fraction) as usize]
            .max(1e-6)
            .log10()
    };
    let (quiet, loud) = (db(0.05), db(0.97));
    if loud - quiet < 15.0 {
        bail!("no speech heard");
    }
    Ok((gain_db + TARGET_PEAK_DB - loud).round().clamp(0.0, MAX_DB))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_matches_the_values_wireplumber_saved_for_this_mic() {
        assert_eq!(volume_to_db(1.0), 36.0);
        assert!((db_to_wpctl(6.0) - 0.316).abs() < 0.001);
        assert!((volume_to_db(db_to_wpctl(20.0).powi(3)) - 20.0).abs() < 0.01);
    }

    #[test]
    fn finds_the_mic_among_other_nodes() {
        let dump = serde_json::json!([
            {"id": 3, "info": {"props": {"node.name": "alsa_output.pci"}}},
            {"id": 70, "info": {"props": {"node.name": "alsa_input.usb-R__DE_R__DE_XDM-100_X-00.mono-fallback"},
                "params": {"Props": [{"channelVolumes": [1.000046]}, {"params": []}]}}}
        ]);
        let source = find(dump.as_array().unwrap()).unwrap();
        assert_eq!((source.id, source.gain_db), (70, 36.0));
    }

    fn speech(level: f32) -> Vec<f32> {
        // One second of tone, one second of near silence, for six seconds.
        (0..RATE * 6)
            .map(|i| {
                if (i / RATE).is_multiple_of(2) {
                    level * (i as f32 * 0.05).sin()
                } else {
                    0.0001
                }
            })
            .collect()
    }

    #[test]
    fn suggests_the_gain_that_puts_peaks_at_the_target() {
        // Peaks at -20 dBFS need 11 dB more.
        assert_eq!(suggest(&speech(0.1), 12.0).unwrap(), 23.0);
        assert_eq!(suggest(&speech(1.0), 20.0).unwrap(), 11.0);
        assert_eq!(suggest(&speech(0.1), 30.0).unwrap(), MAX_DB);
    }

    #[test]
    fn a_silent_room_gives_no_suggestion() {
        assert!(suggest(&vec![0.001; RATE * 6], 36.0).is_err());
    }
}
