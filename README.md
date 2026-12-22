# xdm100

Linux control for the RØDE XDM-100 USB microphone, in place of RØDE UNIFY. It sets the effects that run inside the mic.

- `xdm100-gui`: the window, built with GPUI. Gain, gain assist, level meters, high-pass filter, noise gate, compressor, Aural Exciter, Big Bottom, direct monitoring, mute and presets.
- `xdm100d service`: the user service that owns the mic. The mic turns its effects off about three seconds after software stops talking to it, and its button mutes only while software is talking to it. The service keeps both working and applies the saved settings when the mic is plugged in.
- `xdm100d status`, `set`, `mute on|off`, `gain`, `meters`: the same from a terminal.

## Install

`./install.sh` builds a release, installs it under `~/.local`, enables `xdm100.service`, and adds the udev rule that gives the logged-in user access to the mic. The rule needs sudo the first time.

GPUI needs `cmake`, `clang`, `wayland`, `libxkbcommon-x11` and a Vulkan driver to build and run.

## Firmware

Firmware 1.0.0 stores noise gate values in a scale that is not fully understood and refuses the direct monitoring switch, so the window offers neither. Firmware 1.1.0 supports both. RØDE's own app installs it.

## Layout

- `crates/core`: HID protocol, value encoding, settings, gain through WirePlumber, socket messages
- `crates/cli`: `xdm100d`
- `crates/gui`: the window
- `docs/protocol.md`: the mic's protocol, with the evidence for each part
- `docs/reference`: settings and effect measurements read from a mic on firmware 1.0.0

Settings are in `~/.config/xdm100/settings.json` and presets in `presets.json` beside it.

UNIFY's mixer, sound pads, voice effects and recorder are not part of this. PipeWire and other programs cover those.
