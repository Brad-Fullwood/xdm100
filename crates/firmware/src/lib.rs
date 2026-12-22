//! Verified firmware updater and simulator for the RØDE XDM-100.
pub mod download;
pub mod flasher;
pub mod image;
pub mod preflight;
pub mod protocol;
pub mod simulator;
pub mod transport;
pub mod update;

#[cfg(test)]
mod tests {
    use crate::{
        flasher::{FlashOptions, Stage, flash},
        image::FirmwareImage,
        protocol::{
            APP_PID, BOOTLOADER_PID, CMD_ERASE, CMD_INFO, CMD_PROGRAM_ACK, CMD_REBOOT, REPORT_CMD,
            REPORT_DATA,
        },
        simulator::{Fault, Mode, SimulatedXdm100, WireEvent, synthetic_image},
        transport::output_report_len,
    };
    use std::time::Duration;
    use xdm100_core::protocol::Firmware;

    fn fast_opts() -> FlashOptions {
        FlashOptions {
            allow_downgrade: false,
            allow_reinstall: false,
            reenum_timeout: Duration::from_secs(2),
            poll_interval: Duration::from_millis(10),
        }
    }

    #[test]
    fn exact_wire_bytes_match_rode_unify_and_flash_completes_cleanly() {
        // Non-block-aligned size (37904 bytes = exact size of XDM-100 1.1.0!) with 512-byte blocks
        let img = synthetic_image(Firmware(0x0110), 37_904);
        let mut sim = SimulatedXdm100::new("SIM-0001", Firmware(0x0100), 512, 128);
        let mut stages = vec![];

        let out = flash(&mut sim, &img, &fast_opts(), |p| {
            if stages.last() != Some(&p.stage) {
                stages.push(p.stage);
            }
        })
        .expect("simulated flash succeeds");

        assert_eq!(out.previous_version, Some(Firmware(0x0100)));
        assert_eq!(out.new_version, Firmware(0x0110));
        assert_eq!(out.blocks_written, 75); // ceil(37904 / 512) = 75
        assert!(!out.recovered_from_bootloader);
        assert_eq!(sim.mode(), Mode::App);

        // Verify exact flash bytes written (payload + 0xFF tail padding to 75 * 512 = 38400)
        let flash_mem = sim.flash_memory();
        assert_eq!(&flash_mem[..img.bytes().len()], img.bytes());
        assert!(flash_mem[img.bytes().len()..75 * 512].iter().all(|&b| b == 0xff));

        // Verify exact HID wire sequence matches RodeUnify.exe disassembly:
        // 1) App PID: Report 2 'R' (10 bytes, zero-padded)
        // 2) Bootloader PID: Report 2 'I' (10 bytes)
        // 3) For block 0..75: Report 2 'E' lo hi (10 bytes) + Report 3 <512 raw bytes> (513 bytes)
        // 4) Bootloader PID: Report 2 'R' (10 bytes)
        let out_events: Vec<&WireEvent> = sim
            .transcript()
            .into_iter()
            .filter(|e| matches!(e, WireEvent::Out { .. }))
            .collect::<Vec<_>>()
            .leak()
            .iter()
            .collect();
        assert_eq!(out_events.len(), 1 + 1 + 75 * 2 + 1);
        assert_eq!(
            out_events[0],
            &WireEvent::Out {
                pid: APP_PID,
                report: vec![REPORT_CMD, CMD_REBOOT, 0, 0, 0, 0, 0, 0, 0, 0]
            }
        );
        assert_eq!(
            out_events[1],
            &WireEvent::Out {
                pid: BOOTLOADER_PID,
                report: vec![REPORT_CMD, CMD_INFO, 0, 0, 0, 0, 0, 0, 0, 0]
            }
        );
        assert_eq!(
            out_events[2],
            &WireEvent::Out {
                pid: BOOTLOADER_PID,
                report: vec![REPORT_CMD, CMD_ERASE, 0, 0, 0, 0, 0, 0, 0, 0]
            }
        );
        let WireEvent::Out { pid, report } = out_events[3] else {
            panic!();
        };
        assert_eq!(*pid, BOOTLOADER_PID);
        assert_eq!(report.len(), 513);
        assert_eq!(report[0], REPORT_DATA);
        assert_eq!(&report[1..], &img.bytes()[..512]);

        // Last block (74) must be 0xFF-padded after byte 16 (37904 - 74*512 = 16 bytes? 74*512=37888, 37904-37888=16!)
        let WireEvent::Out { report: last_erase, .. } = out_events[2 + 74 * 2] else {
            panic!();
        };
        assert_eq!(last_erase, &vec![REPORT_CMD, CMD_ERASE, 74, 0, 0, 0, 0, 0, 0, 0]);
        let WireEvent::Out { report: last_prog, .. } = out_events[3 + 74 * 2] else {
            panic!();
        };
        assert_eq!(last_prog[0], REPORT_DATA);
        assert_eq!(&last_prog[1..17], &img.bytes()[37_888..37_904]);
        assert!(last_prog[17..].iter().all(|&b| b == 0xff));

        assert_eq!(
            out_events.last().copied().unwrap(),
            &WireEvent::Out {
                pid: BOOTLOADER_PID,
                report: vec![REPORT_CMD, CMD_REBOOT, 0, 0, 0, 0, 0, 0, 0, 0]
            }
        );
        assert_eq!(
            stages,
            vec![
                Stage::Validating,
                Stage::EnteringBootloader,
                Stage::WaitingForBootloader,
                Stage::QueryingBootloader,
                Stage::Flashing,
                Stage::Rebooting,
                Stage::Verifying,
                Stage::Done,
            ]
        );
    }

    #[test]
    fn works_across_multiple_bootloader_block_sizes_and_padded_report3() {
        for (bs, report3_len) in [(64u16, 64usize), (256, 256), (512, 1024), (1024, 1024), (2048, 2048)]
        {
            let img = synthetic_image(Firmware(0x0110), 10_000);
            let mut sim = SimulatedXdm100::new("SIM-BS", Firmware(0x0100), bs, 512)
                .with_report3_len(report3_len);
            let out = flash(&mut sim, &img, &fast_opts(), |_| {}).unwrap();
            assert_eq!(out.new_version, Firmware(0x0110));
            assert_eq!(&sim.flash_memory()[..img.bytes().len()], img.bytes());
        }
    }

    #[test]
    fn recovers_cleanly_after_mid_flash_usb_disconnect() {
        let img = synthetic_image(Firmware(0x0110), 8192);
        let mut sim = SimulatedXdm100::new("SIM-REC", Firmware(0x0100), 512, 64)
            .with_fault(Fault::DisconnectOnProgram(5));

        let err = flash(&mut sim, &img, &fast_opts(), |_| {}).unwrap_err();
        assert!(format!("{err:#}").contains("program block 5"));
        assert_eq!(sim.mode(), Mode::Disconnected);

        // User replugs the mic: it enumerates in bootloader mode (0034).
        sim.clear_faults();
        sim.reconnect_bootloader();

        let out = flash(&mut sim, &img, &fast_opts(), |_| {}).expect("recovery flash succeeds");
        assert!(out.recovered_from_bootloader);
        assert_eq!(out.previous_version, None);
        assert_eq!(out.new_version, Firmware(0x0110));
        assert_eq!(sim.mode(), Mode::App);
        assert_eq!(&sim.flash_memory()[..img.bytes().len()], img.bytes());
    }

    #[test]
    fn fault_injection_refusals_timeouts_and_wrong_serial_fail_safely() {
        let img = synthetic_image(Firmware(0x0110), 2048);

        // Wrong serial in bootloader -> refuses to touch another device
        let mut sim = SimulatedXdm100::new("MIC-A", Firmware(0x0100), 512, 32)
            .with_fault(Fault::WrongSerialInBootloader("MIC-B".into()));
        let err = flash(&mut sim, &img, &fast_opts(), |_| {}).unwrap_err();
        assert!(format!("{err:#}").contains("timed out waiting for device 19f7:0034"));

        // Refused info / erase / program
        for fault in [
            Fault::RefuseInfo,
            Fault::RefuseErase(1),
            Fault::RefuseProgram(2),
            Fault::TimeoutOnCmd(CMD_INFO),
            Fault::TimeoutOnCmd(CMD_ERASE),
            Fault::TimeoutOnCmd(CMD_PROGRAM_ACK),
            Fault::ZeroBlockSize,
            Fault::StallBootloaderReenum,
            Fault::StallAppReenum,
        ] {
            let mut sim = SimulatedXdm100::new("SIM-F", Firmware(0x0100), 512, 32).with_fault(fault);
            assert!(flash(&mut sim, &img, &fast_opts(), |_| {}).is_err());
        }
    }

    #[test]
    fn a_block_is_sent_again_after_a_bad_or_missing_reply() {
        let img = synthetic_image(Firmware(0x0110), 4096);
        for cmd in [CMD_ERASE, CMD_PROGRAM_ACK] {
            for lost in [false, true] {
                let fault = |times| Fault::Passing {
                    cmd,
                    block: 3,
                    times,
                    lost,
                };
                let sends = |sim: &SimulatedXdm100| {
                    let erase = vec![REPORT_CMD, CMD_ERASE, 3, 0, 0, 0, 0, 0, 0, 0];
                    sim.transcript()
                        .iter()
                        .filter(|e| matches!(e, WireEvent::Out { report, .. } if *report == erase))
                        .count()
                };

                let mut sim =
                    SimulatedXdm100::new("SIM-R", Firmware(0x0100), 512, 32).with_fault(fault(3));
                flash(&mut sim, &img, &fast_opts(), |_| {}).expect("the third retry succeeds");
                assert_eq!(sends(&sim), 4);
                assert_eq!(&sim.flash_memory()[..4096], img.bytes());

                let mut sim =
                    SimulatedXdm100::new("SIM-R", Firmware(0x0100), 512, 32).with_fault(fault(4));
                assert!(flash(&mut sim, &img, &fast_opts(), |_| {}).is_err());
                assert_eq!(sends(&sim), 4);
                assert_eq!(sim.mode(), Mode::Bootloader);
            }
        }
    }

    #[test]
    fn rejects_invalid_images_and_blocks_accidental_downgrade_or_reinstall() {
        assert!(FirmwareImage::parse(vec![0; 16]).is_err());
        assert!(FirmwareImage::parse(vec![0xff; 1024]).is_err());
        let mut bad_magic = synthetic_image(Firmware(0x0110), 1024).bytes().to_vec();
        bad_magic[0x22] = 0x00;
        assert!(FirmwareImage::parse(bad_magic).is_err());

        let img = synthetic_image(Firmware(0x0110), 1024);
        let mut sim = SimulatedXdm100::new("SIM-VER", Firmware(0x0110), 512, 32);
        assert!(flash(&mut sim, &img, &fast_opts(), |_| {}).is_err());
        // Must not have sent ANY bytes before rejecting reinstall!
        assert!(sim.transcript().is_empty());

        let mut opts = fast_opts();
        opts.allow_reinstall = true;
        assert!(flash(&mut sim, &img, &opts, |_| {}).is_ok());
    }

    #[test]
    fn parses_real_xdm100_hid_report_descriptor_lengths() {
        // Real XDM-100 normal-mode descriptor (reports 1/2=9, 3/4=28, 5/6=14, 7/8=27)
        let desc = [
            0x06, 0x00, 0xff, 0x09, 0x01, 0xa1, 0x01, 0x75, 0x08, 0x15, 0x00, 0x25, 0xff, 0x09,
            0x02, 0x85, 0x01, 0x95, 0x09, 0x81, 0x02, 0x09, 0x03, 0x85, 0x02, 0x95, 0x09, 0x91,
            0x02, 0x09, 0x04, 0x85, 0x03, 0x95, 0x1c, 0x81, 0x02, 0x09, 0x05, 0x85, 0x04, 0x95,
            0x1c, 0x91, 0x02, 0x09, 0x06, 0x85, 0x05, 0x95, 0x0e, 0x81, 0x02, 0x09, 0x07, 0x85,
            0x06, 0x95, 0x0e, 0x91, 0x02, 0x09, 0x08, 0x85, 0x07, 0x95, 0x1b, 0x81, 0x02, 0x09,
            0x09, 0x85, 0x08, 0x95, 0x1b, 0x91, 0x02, 0xc0,
        ];
        assert_eq!(output_report_len(&desc, 2), Some(9));
        assert_eq!(output_report_len(&desc, 4), Some(28));
        assert_eq!(output_report_len(&desc, 6), Some(14));
        assert_eq!(output_report_len(&desc, 8), Some(27));
        assert_eq!(output_report_len(&desc, 3), None);
    }
}
