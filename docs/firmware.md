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

## Recovery and safety

- If a flash is interrupted mid-way, the microphone stays in bootloader `19f7:0034`. Running the updater again skips step 2 and flashes directly from bootloader mode.
- The simulator in `crates/firmware/src/simulator.rs` tests normal flashing, multiple block sizes, mid-flash USB disconnects and recovery, NACKs, timeouts, wrong serial numbers, and corrupt images without touching hardware.
- Hardware flashing is strictly opt-in (`xdm100d firmware flash <image> --confirm-sha256 <sha256>`) and requires stopping `xdm100.service` first so no other process holds the HID interface.
