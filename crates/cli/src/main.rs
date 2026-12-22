//! `xdm100d`: the service that owns the XDM-100 + UNIFY audio engine, and its CLI client.
mod service;

use anyhow::{Context, Result, bail, ensure};
use std::{
    io::Write,
    path::{Path, PathBuf},
    time::Duration,
};
use xdm100_audio::{export::export_recording, pipewire_backend::list_audio_devices};
use xdm100_core::{
    gain,
    ipc::{Client, Event, Request, State},
    mixer::Tracks,
    protocol::Firmware,
    recording::{self, ExportFormat, ExportPreset},
};
use xdm100_firmware::{
    flasher::{FlashOptions, flash},
    image::FirmwareImage,
    simulator::{Fault, SimulatedXdm100},
    transport::HidrawBus,
};

const USAGE: &str = "usage: xdm100d <command>
  service                           own the mic, virtual mixer, SMART pads and recorder
  status                            print full mic, mixer, pads and recorder state as JSON
  watch                             print one JSON line on each state change
  set <file|->                      apply and save hardware mic settings from JSON
  mute on|off|toggle                mute or unmute the XDM-100
  gain [dB]                         print or set input gain, 0 to 36
  meters                            stream finished mic peak in dBFS
  mixer on|off                      enable or disable the PipeWire virtual mixer
  devices                           list available PipeWire input and output devices
  pad press|release <0..63>         trigger or release a SMART pad
  pad stop                          stop all active pads
  record start [stereo|multi] [name]
  record stop
  record marker <label>
  record list
  export <src.wav> <out> <spotify|apple|youtube|soundcloud|twitch|broadcast> [wav24|wav16|flac|mp3]
  firmware inspect <image.bin>      validate a firmware image and print its version and SHA-256
  firmware simulate <image.bin>     run full simulated upgrade + fault-recovery verification (no hardware touched)
  firmware flash <image.bin> --confirm-sha256 <hex> [--allow-reinstall] [--allow-downgrade]";

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let strs: Vec<&str> = args.iter().map(String::as_str).collect();
    match strs.as_slice() {
        ["service"] => service::run(),
        ["status"] => print_state(&ask(Request::Get)?),
        ["set", path] => {
            let text = if *path == "-" {
                std::io::read_to_string(std::io::stdin())?
            } else {
                std::fs::read_to_string(path)?
            };
            print_state(&ask(Request::Set(
                serde_json::from_str(&text).context("read the settings")?,
            ))?)
        }
        ["watch"] => watch(),
        ["mute", on @ ("on" | "off")] => print_state(&ask(Request::Mute(*on == "on"))?),
        ["mute", "toggle"] => {
            let muted = ask(Request::Get)?
                .mic
                .context("the mic is not connected")?
                .muted;
            print_state(&ask(Request::Mute(!muted))?)
        }
        ["gain"] => {
            println!("{:.1}", gain_source()?.gain_db);
            Ok(())
        }
        ["gain", db] => gain::set(
            &gain_source()?,
            db.parse().context("the gain is a number of dB")?,
        ),
        ["meters"] => meters(),
        ["mixer", on @ ("on" | "off")] => {
            let mut mixer = ask(Request::Get)?.mixer;
            mixer.enabled = *on == "on";
            print_state(&ask(Request::SetMixer(mixer))?)
        }
        ["devices"] => {
            println!("{}", serde_json::to_string_pretty(&list_audio_devices())?);
            Ok(())
        }
        ["pad", "press", id] => {
            let id: u8 = id.parse().context("pad id must be 0..63")?;
            ensure!(id < 64, "pad id must be 0..63");
            print_state(&ask(Request::PadPress(id))?)
        }
        ["pad", "release", id] => {
            let id: u8 = id.parse().context("pad id must be 0..63")?;
            ensure!(id < 64, "pad id must be 0..63");
            print_state(&ask(Request::PadRelease(id))?)
        }
        ["pad", "stop"] => print_state(&ask(Request::PadStopAll)?),
        ["record", "start", rest @ ..] => {
            let tracks = match rest.first().copied() {
                Some("multi") => Tracks::Multi,
                _ => Tracks::Stereo,
            };
            let name = rest.get(1).map(|s| (*s).to_owned());
            print_state(&ask(Request::RecordStart { tracks, name })?)
        }
        ["record", "stop"] => print_state(&ask(Request::RecordStop)?),
        ["record", "marker", label @ ..] => {
            print_state(&ask(Request::RecordMarker(label.join(" ")))?)
        }
        ["record", "list"] => {
            let list = recording::list_recordings()?;
            println!("{}", serde_json::to_string_pretty(&list)?);
            Ok(())
        }
        ["export", src, out, preset, rest @ ..] => {
            let preset = match *preset {
                "spotify" => ExportPreset::Spotify,
                "apple" => ExportPreset::ApplePodcasts,
                "youtube" => ExportPreset::YouTube,
                "soundcloud" => ExportPreset::SoundCloud,
                "twitch" => ExportPreset::Twitch,
                "broadcast" => ExportPreset::Broadcast,
                other => bail!("unknown export preset '{other}'"),
            };
            let format = match rest.first().copied() {
                None | Some("wav24") => ExportFormat::Wav24,
                Some("wav16") => ExportFormat::Wav16,
                Some("flac") => ExportFormat::Flac,
                Some("mp3") => ExportFormat::Mp3 { kbps: 320 },
                Some(other) => bail!("unknown export format '{other}'"),
            };
            let written = export_recording(&PathBuf::from(src), &PathBuf::from(out), preset, format)?;
            println!("exported {}", written.display());
            Ok(())
        }
        ["firmware", "inspect", path] => {
            let img = FirmwareImage::from_file(&PathBuf::from(path))?;
            println!("{}", serde_json::to_string_pretty(&img.summary)?);
            Ok(())
        }
        ["firmware", "simulate", path] => simulate_firmware(&PathBuf::from(path)),
        ["firmware", "flash", path, rest @ ..] => flash_firmware(&PathBuf::from(path), rest),
        _ => bail!("{USAGE}"),
    }
}

fn simulate_firmware(path: &Path) -> Result<()> {
    let img = FirmwareImage::from_file(path)?;
    println!(
        "Image OK: version {}, {} bytes, sha256 {}",
        img.summary.version, img.summary.size, img.summary.sha256
    );
    let opts = FlashOptions {
        allow_downgrade: true,
        allow_reinstall: true,
        reenum_timeout: Duration::from_secs(2),
        poll_interval: Duration::from_millis(5),
    };

    // 1. Clean 1.0.0 -> image version flash across 512 and 1024-byte block sizes
    for bs in [512u16, 1024u16] {
        let mut sim = SimulatedXdm100::new("SIM-XDM100", Firmware(0x0100), bs, 256);
        let outcome = flash(&mut sim, &img, &opts, |_| {})?;
        ensure!(
            &sim.flash_memory()[..img.bytes().len()] == img.bytes(),
            "simulated flash memory mismatch for block size {bs}"
        );
        println!(
            "PASS clean upgrade (block_size={bs}): {} -> {} ({} blocks written, verified byte-for-byte)",
            outcome.previous_version.unwrap(),
            outcome.new_version,
            outcome.blocks_written
        );
    }

    // 2. Mid-flash USB disconnect at block 7 followed by bootloader recovery
    let mut sim = SimulatedXdm100::new("SIM-RECOVER", Firmware(0x0100), 512, 256)
        .with_fault(Fault::DisconnectOnProgram(7));
    ensure!(
        flash(&mut sim, &img, &opts, |_| {}).is_err(),
        "expected mid-flash disconnect failure"
    );
    sim.clear_faults();
    sim.reconnect_bootloader();
    let rec = flash(&mut sim, &img, &opts, |_| {})?;
    ensure!(rec.recovered_from_bootloader && rec.new_version == img.summary.version);
    ensure!(&sim.flash_memory()[..img.bytes().len()] == img.bytes());
    println!(
        "PASS mid-flash disconnect + bootloader recovery: recovered to {}",
        rec.new_version
    );

    // 3. Wrong serial number in bootloader must refuse to flash
    let mut wrong = SimulatedXdm100::new("SIM-A", Firmware(0x0100), 512, 256)
        .with_fault(Fault::WrongSerialInBootloader("SIM-B".into()));
    ensure!(
        flash(&mut wrong, &img, &opts, |_| {}).is_err(),
        "expected serial mismatch rejection"
    );
    println!("PASS serial-number mismatch safety check");
    println!("ALL FIRMWARE SIMULATIONS PASSED (zero real hardware touched)");
    Ok(())
}

fn flash_firmware(path: &Path, flags: &[&str]) -> Result<()> {
    let mut confirm_sha: Option<&str> = None;
    let mut allow_reinstall = false;
    let mut allow_downgrade = false;
    let mut i = 0;
    while i < flags.len() {
        match flags[i] {
            "--confirm-sha256" => {
                confirm_sha = flags.get(i + 1).copied();
                i += 2;
            }
            "--allow-reinstall" => {
                allow_reinstall = true;
                i += 1;
            }
            "--allow-downgrade" => {
                allow_downgrade = true;
                i += 1;
            }
            other => bail!("unknown flag '{other}'"),
        }
    }

    let img = FirmwareImage::from_file(path)?;
    let expected = confirm_sha.context(
        "hardware flashing requires --confirm-sha256 <hex> (run `xdm100d firmware inspect` and `simulate` first)",
    )?;
    ensure!(
        expected.eq_ignore_ascii_case(&img.summary.sha256),
        "SHA-256 mismatch: image is {}, you passed {expected}",
        img.summary.sha256
    );
    ensure!(
        Client::connect().is_err(),
        "xdm100.service is running; stop it first (`systemctl --user stop xdm100.service`) before flashing"
    );

    let opts = FlashOptions {
        allow_downgrade,
        allow_reinstall,
        ..FlashOptions::default()
    };
    let mut bus = HidrawBus;
    let outcome = flash(&mut bus, &img, &opts, |p| {
        eprintln!("[{:5.1}%] {}", p.percent, p.message);
    })?;
    println!("{}", serde_json::to_string_pretty(&outcome)?);
    Ok(())
}

fn gain_source() -> Result<gain::Source> {
    gain::source()?.context("PipeWire has no XDM-100")
}

fn connect() -> Result<Client> {
    Client::connect().context("the xdm100 service is not running (systemctl --user start xdm100)")
}

fn ask(request: Request) -> Result<State> {
    let mut client = connect()?;
    client.send(&request)?;
    loop {
        if let Event::State(state) = client.wait()? {
            return Ok(state);
        }
    }
}

fn print_state(state: &State) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(state)?);
    if let Some(error) = &state.error {
        bail!("{error}");
    }
    Ok(())
}

/// For status bars. A line with no mic is printed while the service is down.
fn watch() -> Result<()> {
    let mut out = std::io::stdout().lock();
    let mut last = None;
    let mut print = |state: State| {
        if last.as_ref() == Some(&state) {
            return Ok(());
        }
        xdm100_core::ipc::send(&mut out, &state)?;
        out.flush()?;
        last = Some(state);
        Ok::<(), std::io::Error>(())
    };
    loop {
        if let Ok(mut client) = Client::connect()
            && client.send(&Request::Get).is_ok()
        {
            while let Ok(event) = client.wait() {
                if let Event::State(state) = event {
                    print(state)?;
                }
            }
        }
        print(State::default())?;
        std::thread::sleep(std::time::Duration::from_secs(1));
    }
}

fn meters() -> Result<()> {
    let mut client = connect()?;
    client.send(&Request::Meters(true))?;
    loop {
        if let Event::Meters(meters) = client.wait()? {
            println!("{:.1}", 20.0 * meters.output.max(1e-6).log10());
        }
    }
}
