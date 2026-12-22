# XDM-100 Firmware Update Protocol

Notes on how RØDE UNIFY updates the RØDE XDM-100 firmware over USB HID (`crates/firmware`).

## USB identities

- Application mode: `19f7:0033`
- Bootloader mode: `19f7:0034`

The updater matches the device by USB serial number across the mode switch so a second connected microphone cannot be targeted by mistake.

## Sequence

1. **Image validation.** Read the image (`>= 64` bytes, multiple of 4 bytes), check the Cortex-M initial stack pointer (SRAM range, 4-byte aligned), Thumb reset vector (`>= 0x08004000`, bit 0 set), header marker `0xfeef` at offset `0x22`, and version word at offset `0x20` (`0x0110` for 1.1.0).
2. **Enter bootloader (skipped if already in `19f7:0034`).** Send report ID `0x02` with payload `[0x52 ('R'), 0..0]` (9 payload bytes, 10 bytes on `hidraw`). No reply is expected because the microphone saves its settings and reboots. Wait up to 20 seconds for `19f7:0034` with the same serial number.
3. **Query bootloader info.** Send report ID `0x02` with payload `[0x49 ('I'), 0..0]` and wait up to 250 ms for input report `0x01`:
   - Byte 1: `0x49` (`'I'`)
   - Byte 2: `0x41` (`'A'`, accepted)
   - Byte 3: `(minor << 4) | patch`
   - Byte 4: `major`
   - Bytes 5..6: `block_size` (little-endian `u16`)
   - Bytes 7..8: `max_blocks` (little-endian `u16`)
4. **Erase and program blocks.** For each block index `0..ceil(image_len / block_size)`:
   - Fill a `block_size`-byte buffer with `0xff`, then copy the next slice of image bytes into the start of the buffer.
   - Send Erase on report ID `0x02`: `[0x45 ('E'), block_lo, block_hi, 0..0]` and wait up to 250 ms for `[0x01, 'E', 'A', ...]`.
   - Send Program on report ID `0x03`: `[0x03, <raw block bytes>]` (zero-padded if the HID output report length exceeds `block_size`) and wait up to 500 ms for `[0x01, 'P', 'A', ...]`.
5. **Reboot and verify.** Send `R` on report ID `0x02` (no reply expected), wait up to 20 seconds for `19f7:0033` with the same serial number, and verify `bcdDevice` matches the flashed version.

## Commands

- `xdm100d firmware check [--json]` reports the connected version, the newest version this app knows and whether the computer is ready. It reads only, and does not use the network.
- `xdm100d firmware fetch [--json]` downloads and checks the firmware.
- `xdm100d firmware install-rules [--json]` installs `udev/70-rode-xdm100.rules` through `pkexec`.
- `xdm100d firmware update [--json] [--simulate] [--yes]` does the whole update. Without `--yes` it refuses to touch a real microphone.
- `xdm100d firmware flash <image> --confirm-sha256 <sha256>` writes one image file. Stop `xdm100.service` first, so that no other process holds the HID interface.

`check --json` prints one line:

```json
{"connected":"1.0.0","update_mode":false,"latest":"1.1.0","cached":true,"newer_untested":false,"checks":[{"name":"microphone","ok":true,"detail":"The XDM-100 is connected."}]}
```

`connected` is `null` when no microphone is found or it is in update mode. The checks are `microphone`, `permission`, `power` and `in_use`. `newer_untested` is `false` here, because only a download can find a newer version.

`fetch`, `install-rules` and `update` print one line for each step:

```json
{"stage":"write","percent":41,"message":"Writing part 2 of 38","done":false,"error":null}
```

The stages are `download`, `permission`, `check`, `prepare`, `write`, `restart`, `verify` and `done`. The last line has `done` set to `true`. If the command failed, `error` holds a sentence for the user, `stage` is the step that failed, and the exit code is not 0.

## Download

RØDE does not publish the image on its own. `fetch` downloads `https://update.rode.com/unify_new/UnifyInstaller.zip` (59 MB) and finds the image inside `RodeUnify.exe` by its header. The installer is held in unnamed temporary files in the cache folder, which the system removes when the command ends.

Only an image whose SHA-256 is in `KNOWN` (`crates/firmware/src/download.rs`) is accepted. The image is saved as `$XDG_CACHE_HOME/xdm100/firmware/xdm100-<version>.bin` and its SHA-256 is checked again each time it is used. If RØDE ships a newer version, `fetch` says that this app has not been tested with it and saves nothing.

To support a new version, test it on a microphone first, then add it to `KNOWN`.

## What an update does

1. Get the image, from the cache if it is there.
2. Check that one microphone is connected, that the udev rule covers `19f7:0034`, that the computer has enough power and that no other program is using the microphone.
3. Block sleep, shutdown, idle and the lid switch with `systemd-inhibit`.
4. Stop `xdm100.service`, write the image, check the version, and start the service again. The service is started again after a failure too.

The write runs in a separate process that ignores `SIGHUP`, `SIGINT`, `SIGTERM` and a closed output pipe. Closing the window or the terminal does not interrupt it.

An erase or program command that gets no answer or is refused is retried from the erase, up to 3 times for each block. This is a choice of this app. RØDE UNIFY stops at the first failed block.

`--simulate` runs the same steps against a simulated microphone in about 10 seconds. It does not use the network, the service or a real microphone.

## Recovery and safety

- If an update is interrupted, the microphone stays in update mode as `19f7:0034`. Running the update again skips step 2 of the sequence and writes the image from the start.
- The udev rule must cover `19f7:0034` before the microphone is switched to update mode. Without it the app could not open the microphone to finish. Both `update` and `flash` refuse in that case.
- The simulator in `crates/firmware/src/simulator.rs` tests normal updates, several block sizes, USB disconnects and recovery, refused and lost replies, retries, wrong serial numbers and corrupt images. The download, the service handling and the write by this code have not been run together on a real microphone.
