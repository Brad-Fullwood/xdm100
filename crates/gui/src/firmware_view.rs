//! Firmware tab: inspect an XDM-100 firmware image, run the full offline bootloader simulator
//! (clean upgrade across block sizes, mid-flash USB disconnect recovery, serial-mismatch guard),
//! and display the guarded CLI flash command. Real hardware is never flashed from the GUI.
use crate::{
    app::{InputField, MicApp},
    controls::{accent_button, button, heading, panel},
    theme,
    workers::FirmwareRequest,
};
use gpui::{Context, Div, Window, div, prelude::*, px};
use std::path::PathBuf;
use xdm100_core::protocol::Firmware;

pub fn render(app: &MicApp, window: &Window, cx: &mut Context<MicApp>) -> Div {
    let status_card = match app.firmware() {
        Some(fw) if fw >= Firmware::CURRENT => panel().child(heading(
            format!("Connected XDM-100: firmware {fw} (up to date)"),
            "All onboard features including noise gate parameters and direct monitoring are supported.",
        )),
        Some(fw) => panel().child(heading(
            format!("Connected XDM-100: firmware {fw} (update available: {})", Firmware::CURRENT),
            "Firmware 1.1.0 unlocks onboard noise gate parameter tuning and direct monitoring control.",
        )),
        None => panel().child(heading(
            "No XDM-100 connected",
            "Offline image inspection and full bootloader simulation work without hardware attached.",
        )),
    };

    let mut sim_card = panel()
        .child(heading(
            "Offline image validation & bootloader simulation",
            "Validates Cortex-M headers, version, SHA-256 and runs the full SimulatedXdm100 test suite without opening /dev/hidraw*.",
        ))
        .child(div().text_xs().text_color(theme::dim()).child("Firmware image path (.bin)"))
        .child(app.text_input_box(
            "fw-path-input",
            InputField::FirmwarePath,
            "/path/to/xdm100-v1.1.0.bin",
            px(520.),
            window,
            cx,
        ))
        .child(
            div()
                .flex()
                .gap_2()
                .child(button(
                    "fw-inspect",
                    if app.firmware_busy { "Working..." } else { "Inspect image" },
                    false,
                    cx,
                    |app, _, cx| {
                        let path = app.firmware_path.trim().to_owned();
                        if path.is_empty() {
                            app.firmware_report = Some(Err("enter a firmware image path".into()));
                        } else if !app.firmware_busy {
                            app.firmware_busy = true;
                            let _ = app
                                .workers
                                .firmware
                                .send(FirmwareRequest::Inspect(PathBuf::from(path)));
                        }
                        cx.notify();
                    },
                ))
                .child(accent_button(
                    "fw-simulate",
                    if app.firmware_busy {
                        "Simulating..."
                    } else {
                        "Run full simulation"
                    },
                    true,
                    theme::ok(),
                    cx,
                    |app, _, cx| {
                        let path = app.firmware_path.trim().to_owned();
                        if path.is_empty() {
                            app.firmware_report = Some(Err("enter a firmware image path".into()));
                        } else if !app.firmware_busy {
                            app.firmware_busy = true;
                            let _ = app
                                .workers
                                .firmware
                                .send(FirmwareRequest::Simulate(PathBuf::from(path)));
                        }
                        cx.notify();
                    },
                )),
        );

    if let Some(report) = &app.firmware_report {
        match report {
            Ok(rep) => {
                let mut results = div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_3()
                    .rounded_md()
                    .bg(theme::surface())
                    .border_1()
                    .border_color(theme::ok())
                    .child(div().text_sm().child(format!(
                        "Valid XDM-100 firmware {} ({} bytes){}",
                        rep.summary.version,
                        rep.summary.size,
                        if rep.simulated_ok { " — Simulation PASSED" } else { "" }
                    )))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme::dim())
                            .child(format!("SHA-256: {}", rep.summary.sha256)),
                    )
                    .child(div().text_xs().text_color(theme::dim()).child(format!(
                        "SP: 0x{:08x} · Reset: 0x{:08x}",
                        rep.summary.initial_sp, rep.summary.reset_handler
                    )));

                for line in &rep.simulation_lines {
                    results = results.child(div().text_xs().text_color(theme::ok()).child(line.clone()));
                }

                let cli_cmd = format!(
                    "systemctl --user stop xdm100.service && xdm100d firmware flash '{}' --confirm-sha256 {} && systemctl --user start xdm100.service",
                    rep.path.display(),
                    rep.summary.sha256
                );
                results = results
                    .child(
                        div()
                            .pt_2()
                            .text_xs()
                            .text_color(theme::dim())
                            .child("When you are ready to flash real hardware (requires stopping xdm100.service and matching the SHA-256):"),
                    )
                    .child(
                        div()
                            .p_2()
                            .rounded_sm()
                            .bg(theme::background())
                            .text_xs()
                            .child(cli_cmd),
                    );
                sim_card = sim_card.child(results);
            }
            Err(err) => {
                sim_card = sim_card.child(
                    div()
                        .p_3()
                        .rounded_md()
                        .border_1()
                        .border_color(theme::muted())
                        .text_xs()
                        .child(format!("Error: {err}")),
                );
            }
        }
    }

    let safety_card = panel().child(heading(
        "Hardware safety guarantees",
        "Flashing requires the explicit CLI command with --confirm-sha256 and xdm100.service stopped. The bootloader (19f7:0034) is verified by USB serial number before any erase or program command is sent, and an interrupted flash can be retried directly from the bootloader.",
    ));

    div()
        .flex()
        .flex_col()
        .gap_3()
        .child(status_card)
        .child(sim_card)
        .child(safety_card)
}
