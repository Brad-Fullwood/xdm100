# RØDE XDM-100 control protocol

How RØDE UNIFY turns its on-screen values into the bytes it sends to the XDM-100 (USB 19f7:0033), written for an independent Linux app.

## Sources and how to read this

Three sources were read, all without touching the microphone:

- `RodeUnify.exe`, static analysis. Addresses written `U:0x...` are offsets from the image base (add 0x140000000).
- The XDM-100 1.1.0 firmware image inside that exe (offset 0x2982300, 37904 bytes). Addresses written `F:0x...` are Cortex-M addresses, load base 0x08004000.
- Values read earlier from the owner's microphone, which runs firmware 1.0.0 (USB `bcdDevice` 0x0100).

"Confirmed" means traced in code or equal to a stored value. "Inferred" means it fits the evidence but was not traced. **Every `F:` fact is confirmed for firmware 1.1.0 and inferred for 1.0.0**, because no 1.0.0 image was available.

Byte positions count from the report id, which is byte 0, as Linux hidraw does. All numbers are little endian. Tables are in `crates/core/src/luts.json`.

## What the app has to get right

1. **Send a heartbeat.** `08 06 00 00` about once a second. On firmware 1.1.0 the saved effect switches and high-pass setting are loaded by the first heartbeat, and everything is turned off 3 to 3.5 seconds after the last one. See [Heartbeat](#heartbeat).
2. **Check the firmware version before writing noise gate values.** The formulas below are confirmed for 1.1.0. The 1.0.0 gate stores a different scale, and two of its fields are not understood. See [Noise gate](#noise-gate-effect-1).
3. **Do not include device parameter 9 in a loop that reads every parameter.** It restores factory defaults even when the message is a read.
4. **Do not flash or send report 2 commands.** Several have side effects. See [Firmware](#firmware).

## Messages

| Purpose | Request | Reply |
|---|---|---|
| Effect parameter | `04 effect op param value...` | `03 effect status value...` |
| Meter | `06 selector` | `05 selector status` + three u32 |
| Device parameter | `08 param op value` | `07 param status value` |

- Report 4 has 28 bytes and report 8 has 27, padded with zeros. These lengths are from the notes supplied with the task and it was not checked whether they count the report id. Take the lengths from the HID report descriptor.
- Effect `op`: 2 sets, 3 gets. Device `op`: 0 sets, 1 gets.
- Status is byte 2: `41` accepted, `4e` not accepted, `45` value out of range. The value starts at byte 3.
- Firmware 1.1.0 does not check effect values. It stores what it receives and answers `41`, so the app must limit the range. Use only op 2 and op 3.
- UNIFY sends only the parameters that changed, and waits up to 500 ms for each reply (2000 ms for device parameters).

Evidence: confirmed. `U:0x802160`, `U:0x7b7410`, `U:0x7b7570`, `F:0x08004884` (dispatcher), `F:0x08004a40`, `F:0x080049f4`, `F:0x08004f14`.

Effects: 0 compressor, 1 noise gate, 2 Aural Exciter, 3 Big Bottom. Parameter 0 of each is a u8, 1 on and 0 off. The audio passes through high-pass, gate, compressor, then exciter and Big Bottom (confirmed, calls at `F:0x08005d02` to `F:0x08005dbc`).

## Effect parameters

### Table index

Every parameter except the gate's uses an index from 0 to 255:

    index = truncate(position * 255)      position runs from 0 to 1

UNIFY truncates and does not round. To show a stored value, find its index and apply the inverse with `position = index / 255`. Add 0.000001 before truncating in double precision, so that an index decoded this way encodes back to itself. The check below passed for all 256 indices of all eight mappings.

### Compressor (effect 0)

| Param | UI name | Range | Default | Bytes | Position |
|---|---|---|---|---|---|
| 1 | Threshold | -60 to 0 dB | -25 | i32 `CompThreshold[index]` | `-dB / 60` |
| 2 | Ratio (sent as a shape value) | 1.5 to 4.5 | 2.0 | u8 index | `(ratio - 1.5) / 3` |
| 3 | Attack | 0.1 to 10 ms | 0.7 | i32 `CompAttack[index]` | `log10(ms / 0.1) / 2` |
| 4 | Release | 5 to 200 ms | 21 | i32 `CompRelease[index]` | `log(ms / 5) / log(40)` |
| 5 | Gain | 0 to 9 dB | 3 | i32 `CompGain[index]` | `dB / 9` |

Confirmed: setter `U:0x801210`, getter `U:0x800320`, defaults `U:0x558100`.

The firmware applies `CompGain` as a linear gain of `1 + value / 2^30` (`F:0x0800562c`). This is within 0.13 dB of the UI value.

### Aural Exciter (effect 2)

| Param | UI name | Range | Default | Bytes | Position |
|---|---|---|---|---|---|
| 1 | Harmonics (mix) | 0 to 100 % | 85 | i32 `Mix[index]`, u8 index | `percent / 100` |
| 2 | Tune | 600 to 5000 Hz | 3500 | i32 `TuneA[index]`, i32 `TuneB[index]`, u8 index | `(Hz - 600) / 4400` |
| 3 | not shown | | stored 31 | u8 | |

Confirmed: setter `U:0x7fe1f0`, getter `U:0x7fde50`, defaults `U:0x5584d0`. UNIFY does not write parameter 3 on the XDM-100, and no use of it was found in the 1.1.0 audio code. Leave it alone.

### Big Bottom (effect 3)

| Param | UI name | Range | Default | Bytes | Position |
|---|---|---|---|---|---|
| 1 | Drive | 0 to 100 % | 80 | i32 `Mix[index]`, u8 index | `percent / 100` |
| 2 | Tune | 60 to 312 Hz | 90 | u8 index | `(Hz - 60) / 252` |
| 3 | not shown | | stored 31 | u8 | |

Confirmed: setter `U:0x7fd810`, getter `U:0x7fd4e0`, defaults `U:0x558650`. Drive uses the exciter's `Mix` table. Parameter 3 has the same status as the exciter's.

### Noise gate (effect 1)

All six parameters are i32, computed as `truncate(x * 2^31)` and limited to `7fffffff`. The sample rate is 48000.

| Param | UI name | Range | Default | x |
|---|---|---|---|---|
| 1 | Threshold | -60 to 0 dB | -40 | `10^(dB / 20)` |
| 2 | Attack | 0.1 to 1000 ms | 30 | see below |
| 3 | Hold | 0.05 to 2 s | 0.05 | `1 / (seconds * 48000)` |
| 4 | Release | 0.05 to 2 s | 0.2 | `1 / (seconds * 48000)` |
| 5 | Range | 0 to 100 dB of cut | 9 | `10^(-range / 20)` |
| 6 | Hysteresis | 0 to 1 | 0.2 | `10^((-1 - 7 * h) / 20)` |

Attack is a smoothing coefficient:

    w = 5000 / (ms * 48000)      radians
    c = cos(w)
    x = sqrt(c*c - 4*c + 3) + c - 1

To decode it, take `k = x*x / (2 * (1 - x))`, then `ms = 5000 / (48000 * acos(1 - k))`.

Range is negative inside UNIFY (-9) and the UI multiplies it by -1. Hysteresis 0 to 1 is a factor of -1 to -8 dB, which puts the closing level that far below the threshold (inferred from the formula). The gate is off by default.

Confirmed for 1.1.0: setter `U:0x7ff580`, getter `U:0x7fe830`, attack `U:0x57d2f0`, scale choice `U:0x57cfd0`, defaults `U:0x558380`, UI ranges `U:0x8ce2e0` (class `AphexNoiseGateProcessing`), firmware use `F:0x08006098`. The firmware's own defaults decode with these formulas to -45.0 dB, 30.2 ms, 54 ms, 196 ms, 8.0 dB and 0.2.

**Firmware 1.0.0 appears to use another scale (inferred).** The owner's stored values make sense only when divided by 2^16. UNIFY has a branch that uses 2^16, for product 0015 up to version 2.1.2 and product 001c up to version 1.0.3 (`U:0x57cfd0`, confirmed), so older firmware on related microphones used it:

| Param | Stored | Divided by 2^16 | Compared with UNIFY's defaults |
|---|---|---|---|
| 1 | `8f 02` | -40.0 dB | matches exactly |
| 2 | `e1` (225) | 30.3 ms | formula gives 227 for 30 ms |
| 3 | `1b` | 0.051 s | matches exactly (0.05 s) |
| 4 | `06` | 0.228 s | matches exactly (0.2 s, truncated) |
| 5 | `34 e9` | 0.911, or 0.8 dB of cut | **does not match** (9 dB gives `d5 5a`) |
| 6 | `33 33` | 0.2 | matches the plain number 0.2, does not match the formula |

This is good enough to display parameters 1 to 4. It is not a tested recipe for writing. UNIFY makes no version check: it uses the 2^31 scale for every XDM-100. When hold or release decode outside 0.05 to 2 s, it overwrites the whole gate block with its defaults in that scale (`U:0x7fe830`). The owner's stored values decode outside that range, so connecting UNIFY to the 1.0.0 microphone would change them.

Suggested rule: on `bcdDevice` 0x0110 or higher use 2^31. On 0x0100 show the gate as read only.

### Stored values decoded and encoded again

Each stored value matches exactly one table index. Decoding it to a UI value and encoding that again gave identical bytes for all nine.

| Parameter | Stored bytes | Index | UI value |
|---|---|---|---|
| Compressor threshold | `00 00 97 0a` | 106 | -24.9 dB |
| Compressor ratio | `2a` | 42 | 1.99 |
| Compressor attack | `3d 4a 27 05` | 15 | 0.13 ms |
| Compressor release | `14 1c 14 00` | 20 | 6.7 ms |
| Compressor gain | `dd e6 8d 1b` | 85 | 3.0 dB |
| Exciter harmonics | `00 ec e2 29 d8` | 216 | 84.7 % |
| Exciter tune | `92 24 89 34 db b6 ad 34 a8` | 168 | 3499 Hz |
| Big Bottom drive | `00 f2 e5 23 cc` | 204 | 80 % |
| Big Bottom tune | `1e` | 30 | 89.6 Hz |

Attack and release differ from UNIFY's defaults of 0.7 and 21 ms. Indices 15 and 20 are what a linear scale gives for 0.7 and 21 ms, so the 1.0.0 factory values were probably computed that way (inferred). The logarithmic scale is what UNIFY uses, and the 1.1.0 firmware defaults decode with it to 0.7 and 21 ms.

### Test vectors

Bytes UNIFY's formulas give for its XDM-100 defaults:

    compressor  -25 dB   00 00 97 0a      2.0     2a
                0.7 ms   a3 30 5c 00      21 ms   f0 93 04 00
                3 dB     dd e6 8d 1b
    exciter     85 %     00 ec e2 29 d8   3500 Hz 92 24 89 34 db b6 ad 34 a8
    big bottom  80 %     00 f2 e5 23 cc   90 Hz   1e
    gate 1.1.0  -40 dB   14 ae 47 01      30 ms   92 94 71 00
                0.05 s   40 a7 0d 00      0.2 s   d0 69 03 00
                9 dB     6f 86 6a 2d      0.2     ea 11 19 61

The gate rows were computed in double precision. UNIFY uses single precision in places, so its lowest bits may differ.

## Device parameters (report 8)

| Param | Meaning | Values | Status |
|---|---|---|---|
| 1 | High-pass filter | 0 off, 1 75 Hz, 2 150 Hz | confirmed |
| 3 | Direct monitoring (mic to headphones) | 0, 1 | confirmed, `F:0x08005e44` |
| 4 | Direct monitoring level | 0 to 100 | confirmed, `F:0x080070f4` |
| 5 | Blink the status light | 1 starts, 0 stops | confirmed that it toggles the same output pins as mute and monitoring every 500 ms (`F:0x08007404`), "status light" inferred |
| 6 | Heartbeat | 0 only, set only | confirmed, `F:0x080080dc` |
| 7 | Raw coefficients of four filter stages | index 0 to 3, then six i32 | confirmed, `F:0x08006e44`. Do not write |
| 8 | Input mute | 0, 1 | confirmed |
| 9 | Restore factory defaults | any op, takes effect at once | confirmed, `F:0x08007fd4` |

Parameter 2 is answered with `4e`.

Parameter 4 is a level in dB: `truncate(value * 66 / 100) - 60`, from -60 to +6 dB. The stored `5b` (91) is 0 dB. Mute is parameter 8.

Parameter 7 reads its value from bytes 7 to 30 of the request, past the end of a report 8 message, so a write would load undefined data. UNIFY does not use it.

### Heartbeat

Confirmed for 1.1.0, `F:0x080080dc` and `F:0x08008120`:

- The first `08 06 00 00` starts a session. It loads the saved high-pass setting and the four saved on/off switches.
- A timer runs every 500 ms (`F:0x08008de6` sets it, `F:0x08008570` handles it) and counts only during a session. After seven ticks without a heartbeat, 3 to 3.5 seconds, the microphone turns the high-pass filter and all four effects off, sets the monitoring level to 91, unmutes the input, stops blinking and ends the session.
- At power-up the switches stay off until the first heartbeat (inferred from the start-up code).
- Switch and high-pass changes are saved only during a session (`F:0x08007e78`). Other effect values are saved at any time.
- Outside a session, a switch command still takes effect and has no timeout. It is not saved, and the next first heartbeat replaces it with the saved switch.

UNIFY sends the heartbeat on connecting and then from a timer that lets at least 1000 ms pass between sends (`U:0x7b73a0`, `U:0x7b82b0`). It makes no firmware version check there. A Linux app that keeps the saved effects active therefore needs a background process that sends it. Sending the switches once after each power-up, without any heartbeat, should also work on 1.1.0 (inferred, untested).

After a break, read the high-pass and switch values again after the first new heartbeat.

### Saving

Settings are kept in RAM and written to flash when the supply voltage drops (`F:0x08007a68`, from the interrupt vector at image offset 0x44) or on the reboot command. No save command is needed. Confirmed in code for 1.1.0, the interrupt's cause is inferred from its vector position.

### High-pass filter

UNIFY shows OFF, 75Hz and 150Hz (`U:0x933e60`). It shows 60Hz only for the PodMic USB. It shows no slope.

The firmware's coefficients (`F:0x0800cb28` and `F:0x0800cb10`) describe one second-order filter, 12 dB per octave, with -3 dB points at 71 and 144 Hz. The filter has three more stages, which parameter 7 can load. The slope is inferred because their start values were not checked.

## Meters (report 6)

The reply holds three u32 peaks, 12 bytes from byte 3. Reading clears them, so each value is the highest sample since the last read. Convert to dBFS with `20 * log10(value / 2^31)`, which follows from the full scale of 2^31 in the notes supplied with the task (inferred).

| Selector | First | Second | Third |
|---|---|---|---|
| 0 | Compressor input | Compressor output | not written |
| 1 | Gate input | Gate output | Gate gain, where 2^31 is fully open (inferred) |
| 2 and 3 | Exciter and Big Bottom stage input | Output of that stage | not written |

Confirmed: `F:0x0800562c`, `F:0x08006098`, `F:0x080059a0`. "Not written" is from the code that was read.

- Selectors 2 and 3 return the same data, so reading one clears the other.
- Selectors 0 and 1 stay at zero while their effect is off. Selector 2 always updates. Its second value is the finished signal, which makes it the one to use for a level meter.

UNIFY does not send report 6 to the XDM-100 (confirmed by checking every HID send). Its level display must come from the audio stream (inferred).

## Simple mode

UNIFY hides the Depth, Sparkle and Punch sliders for the XDM-100 and shows the full effect pages (`U:0x92cfb0`, `U:0x92ea80`). The mapping it uses for the PodMic USB and NT1 5th Generation could still be offered. With `p` as the slider position from 0 to 1:

| Slider | Sets |
|---|---|
| Depth | Big Bottom on, drive `90 * p` % |
| Sparkle | Exciter on, harmonics `90 * p` % |
| Punch | Compressor on, threshold `-14 - 16 * p` dB, gain `3 * p` dB, gate threshold `-45 + 10 * p` dB, gate range `13 * p` dB of cut |

Punch also turns the gate on, but only when a product mode field is 0. Starting positions for Depth, Sparkle and Punch are 75, 80, 70 (PodMic USB) and 70, 74, 70 (NT1 5th Generation).

Confirmed: `U:0x7bbdd0`, `U:0x7bcc50`.

## Presets

No named presets for USB microphones were found. The preset names in UNIFY belong to voice effects on mixer channels, and to camera presets for the Wireless GO II.

There are two sets of default values:

| | UNIFY for the XDM-100 | Firmware 1.1.0 factory |
|---|---|---|
| Compressor | -25 dB, 2.0, 0.7 ms, 21 ms, 3 dB | -20 dB, 2.0, 0.7 ms, 21 ms, 2 dB, on |
| Gate | -40 dB, 30 ms, 0.05 s, 0.2 s, 9 dB, 0.2, off | -45 dB, 30 ms, 0.054 s, 0.196 s, 8 dB, 0.2, off |
| Exciter | 85 %, 3500 Hz | 55 %, 3500 Hz, on |
| Big Bottom | 80 %, 90 Hz | 55 %, 91 Hz, on |
| Device | | high-pass 75 Hz, monitoring on at 91, input unmuted |

Confirmed: UNIFY defaults at the addresses given above, firmware defaults at `F:0x08007fd4`.

## Input gain and Gain Assist

UNIFY changes input gain through the Windows volume interface `IAudioEndpointVolumeEx`, in dB (`U:0x790ef0` sets, `U:0x790fc0` reads, confirmed). No HID message is involved. On Linux this is the standard USB audio volume control, available through ALSA or PipeWire (inferred, the control was not opened).

Gain Assist belongs to UNIFY's wireless microphone classes (`U:0x9328d0`). No XDM-100 message for it was found in UNIFY or in the firmware's command list (inferred that the XDM-100 has none).

## Firmware

**Reading the version.** UNIFY uses the USB `bcdDevice` number, which Windows reports as the HID version (near `U:0x80402d`, confirmed). The high byte is the major version and the next two hex digits are minor and patch: 0x0110 is 1.1.0. On Linux read `bcdDevice` in sysfs. Firmware 1.1.0 also answers command `V` (`02 56`) with the same u16 at bytes 3 and 4 (`F:0x080049aa`). UNIFY's normal version check does not need it.

**Flashing.** UNIFY does everything over HID reports. It opens neither the vendor interface (class ff/01/00) nor a DFU interface. The microphone returns with a different product id while it is being flashed. Confirmed in `U:0x57c130`, `U:0x7ec430`, `U:0x7ec990`, `U:0x7ed050`, `U:0x7ed2a0`:

1. UNIFY sends `R` (0x52) on report 2. The microphone saves its settings and restarts.
2. It returns as the bootloader, 19f7:0034, and UNIFY matches the serial number.
3. `I` (0x49) reads the bootloader version and block size.
4. `E` (0x45) erases a block and `P` (0x50) writes data, sent on report 3.
5. `R` restarts it, and it returns as 19f7:0033.

The image holds its version word at offset 0x20 and a checksum in its last 4 bytes. What the vendor interface is for was not found.

Do not experiment with report 2 on a working microphone. In 1.1.0, `R` restarts it, `E` rebuilds the settings storage, `L` runs the routine meant for power loss and then loops until power is cycled, `S` writes an audio codec register, and `T` enters a test mode with all processing off (`F:0x080048f4`).

## Tables

`crates/core/src/luts.json` has seven tables of 256 signed 32-bit values. No closed formula reproduces any of them exactly:

- `CompGain`, `TuneA` and `TuneB` follow 9 to 13 straight segments to within 1 unit. The other four need at least 164, so listing segments saves nothing.
- The ideal gain curve `(10^(dB/20) - 1) * 2^30` misses `CompGain` by up to 0.13 dB.

The gate, `(value * 66 / 100) - 60`, and every index use formulas.

The same tables are published in RodePodMicUSB-linux (`rode_podmic/dsp_luts.json`, MIT licence, Copyright (c) 2026 Michał Leniec) and all 1792 values equal those in UNIFY. `TuneA` drops at index 255, so decode by exact match and not by ordered search. Keep the licence notice with the file. The clone's `BBDrive` table is not used by UNIFY for this microphone and is left out.

## Unresolved

- Gate parameters 5 and 6 on firmware 1.0.0, and which release changed the scale.
- Whether firmware 1.0.0 has the same heartbeat timeout, blink, defaults and meter layout as 1.1.0.
- Parameter 3 of the exciter and Big Bottom.
- The purpose of the vendor interface.
