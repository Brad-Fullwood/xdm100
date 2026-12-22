# xdm100

Native Linux software for the RØDE XDM-100 USB microphone, built in Rust as a standalone replacement for RØDE UNIFY.

It controls the microphone's onboard APHEX DSP over HID and provides a dynamic PipeWire virtual mixer, software Voice FX, 64 SMART Pads, stereo/multitrack WAV recording, EBU R128 platform export, and a verified offline-tested firmware updater.

## Features

- **Onboard XDM-100 DSP & hardware control (`xdm100-gui` / `xdm100d`)**
  - Input gain (0–36 dB) and 8-second Gain Assist
  - High-pass filter (Off / 75 Hz / 150 Hz), Noise Gate, Compressor, Aural Exciter, and Big Bottom with live pre/post meters
  - Mic knob button mode (Mute vs. Monitoring toggle) and direct headphone monitoring level (firmware 1.1.0+)
  - Built-in (`Clean`, `RØDE factory`) and custom saved presets
  - Persistent user daemon (`xdm100.service`) that maintains the HID keepalive and reapplies saved settings on reconnect or resume
- **Dynamic PipeWire Virtual Mixer (UNIFY parity, zero static config files)**
  - Leaves the hardware `RØDE XDM-100` microphone untouched and directly visible in PipeWire
  - When enabled, dynamically creates virtual PipeWire playback sinks (`UNIFY System`, `UNIFY Game`, `UNIFY Music`, `UNIFY Browser`, `UNIFY Chat`, `UNIFY Virtual 1`, `UNIFY Virtual 2`) and virtual capture sources (`UNIFY Stream`, `UNIFY Chat`) in memory — and tears them down cleanly when turned off
  - Supports up to 4 simultaneous microphones (XDM-100 onboard DSP + software APHEX DSP on additional PipeWire mics)
  - 8 independent submixes (`Stream`, `Chat`, `Recording`, `Monitor`, `Headphones 1–4`) with Linked (offset), Independent, and Off per-channel sends, Mix-Minus echo avoidance by default, Mute, Listen/Solo, Monitor auditioning, and Ultra-Low Latency mode (2.67 ms / 128-sample quantum)
- **Voice FX**
  - Reverb (5 room/hall sizes with low/high-cut filters), Echo, 3-mode Robot, Megaphone, Pitch Shifter (±12 semitones), and Disguise
- **SMART Pads (8 banks × 8 pads = 64 pads)**
  - Audio playback (WAV, MP3, OGG, FLAC, AAC via `symphonia`) with One-Shot, Toggle, and Hold modes, loop/resume, gain, and fade-in/out
  - Voice FX triggers (latching or momentary)
  - Mixer Actions: Censor (1 kHz bleep or custom audio), Trash-Talk, Fade, Backchannel, and Ducking
  - Virtual ALSA MIDI output (Note and CC messages on press/release)
- **Recorder & Platform Export**
  - Non-blocking 24-bit / 48 kHz Stereo and Multitrack WAV recording with live timestamped markers and Monitor audition playback
  - ITU-R BS.1770-4 / EBU R128 integrated loudness normalization with true-peak limiting for Spotify (-14 LUFS), Apple Podcasts (-16 LUFS), YouTube (-14 LUFS), SoundCloud (-14 LUFS), Twitch (-14 LUFS), and Broadcast (-23 LUFS)
  - Exports to 24-bit WAV, 16-bit WAV, FLAC, or 320 kbps MP3 (FLAC/MP3 require `ffmpeg` on `PATH`)
- **Firmware Updater & Bootloader Simulator (`crates/firmware`)**
  - Validates Cortex-M firmware images (`initial_sp`, Thumb reset vector, version header, SHA-256)
  - Full offline simulator (`SimulatedXdm100`) verifying exact wire bytes, multiple bootloader block sizes, mid-flash USB disconnect + bootloader (`19f7:0034`) recovery, and USB serial-number mismatch refusal without touching hardware
  - Hardware flashing is CLI-only and explicitly guarded by `--confirm-sha256` and an active-service check

## Dependencies

Build and runtime dependencies on Linux:

- PipeWire development libraries (`libpipewire-0.3`, `libspa-0.2`) and `wireplumber` (`wpctl`)
- ALSA development library (`alsa-lib` for MIDI output)
- `cmake`, `clang`, `wayland`, `libxkbcommon-x11`, and a Vulkan driver (for GPUI)
- Optional: `ffmpeg` (only needed when exporting recordings as FLAC or MP3)

## Install

```bash
./install.sh
```

`install.sh` builds the release binaries, installs `xdm100d` and `xdm100-gui` into `~/.local/bin`, installs the desktop entry and user systemd unit, copies `udev/70-rode-xdm100.rules` to `/etc/udev/rules.d/` (prompts for `sudo` only if missing or changed), and starts `xdm100.service`.

## CLI Usage

```bash
xdm100d status
xdm100d mute on|off|toggle
xdm100d gain [0..36]
xdm100d mixer on|off
xdm100d devices
xdm100d pad press|release <0..63>
xdm100d pad stop
xdm100d record start [stereo|multi] [name]
xdm100d record marker "Topic change"
xdm100d record stop
xdm100d record list
xdm100d export <mix.wav> <out.wav> spotify wav24
```

### Firmware Verification & Update

```bash
# 1. Inspect a firmware binary offline
xdm100d firmware inspect /path/to/xdm100-v1.1.0.bin

# 2. Run the full offline bootloader + disconnect-recovery simulation (never touches hardware)
xdm100d firmware simulate /path/to/xdm100-v1.1.0.bin

# 3. Flash hardware only after verification (stop the daemon first and confirm SHA-256)
systemctl --user stop xdm100.service
xdm100d firmware flash /path/to/xdm100-v1.1.0.bin --confirm-sha256 <sha256>
systemctl --user start xdm100.service
```

Firmware binaries are proprietary to RØDE and are not distributed in this repository.

## Workspace Layout

- `crates/core`: HID protocol, value encoding, settings, mixer/pad/recording models, WirePlumber gain, Unix socket IPC
- `crates/audio`: Real-time Rust DSP, Voice FX, SMART Pads, WAV recorder, EBU R128 exporter, and dynamic PipeWire backend
- `crates/firmware`: Firmware image parser, bootloader protocol, flasher state machine, and `SimulatedXdm100` fault-injection simulator
- `crates/cli`: `xdm100d` daemon and CLI client
- `crates/gui`: `xdm100-gui` native GPUI desktop application
- `docs/protocol.md`, `docs/firmware.md`, `docs/THIRD-PARTY.md`: Protocol notes, bootloader specification, and third-party notices

Configuration is stored under `~/.config/xdm100/` (`settings.json`, `presets.json`, `mixer.json`, `pads.json`) and recordings under `~/.local/share/xdm100/recordings/`.

## Licence

MIT — see [LICENSE](LICENSE) and [docs/THIRD-PARTY.md](docs/THIRD-PARTY.md).
