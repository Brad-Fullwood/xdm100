//! Recordings & Export tab: Stereo/Multitrack transport, live markers, audition playback,
//! and EBU R128 loudness-normalized platform export.
use crate::{
    app::{InputField, MicApp},
    controls::{accent_button, button, format_duration, heading, panel},
    theme,
};
use gpui::{Context, Div, Window, div, prelude::*, px};
use std::path::PathBuf;
use xdm100_core::{
    ipc::Request,
    mixer::Tracks,
    recording::{ExportFormat, ExportPreset},
};

pub fn render(app: &MicApp, window: &Window, cx: &mut Context<MicApp>) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_3()
        .child(recorder_card(app, window, cx))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_start()
                .gap_3()
                .child(recordings_list(app, cx))
                .child(export_card(app, window, cx)),
        )
}

fn recorder_card(app: &MicApp, window: &Window, cx: &mut Context<MicApp>) -> Div {
    let rec = &app.state.recorder;
    let mut card = panel().child(
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_3()
            .child(heading(
                if rec.recording {
                    format!(
                        "Recording ({:?}) — {}",
                        rec.tracks,
                        format_duration(rec.elapsed_secs)
                    )
                } else {
                    "Recorder".into()
                },
                "Records 24-bit / 48 kHz WAV directly from the Recording submix (plus per-channel tracks in Multitrack mode)",
            ))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .when(!rec.recording, |s| {
                        s.child(accent_button(
                            "rec-start-stereo",
                            "Record stereo",
                            false,
                            theme::muted(),
                            cx,
                            |app, _, _| {
                                let _ = app.workers.service.send(Request::RecordStart {
                                    tracks: Tracks::Stereo,
                                    name: None,
                                });
                            },
                        ))
                        .child(accent_button(
                            "rec-start-multi",
                            "Record multitrack",
                            false,
                            theme::muted(),
                            cx,
                            |app, _, _| {
                                let _ = app.workers.service.send(Request::RecordStart {
                                    tracks: Tracks::Multi,
                                    name: None,
                                });
                            },
                        ))
                    })
                    .when(rec.recording, |s| {
                        s.child(accent_button(
                            "rec-stop",
                            "Stop recording",
                            true,
                            theme::muted(),
                            cx,
                            |app, _, _| {
                                let _ = app.workers.service.send(Request::RecordStop);
                            },
                        ))
                    }),
            ),
    );

    if rec.recording {
        let mut marker_row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(app.text_input_box(
                "rec-marker-input",
                InputField::MarkerLabel,
                "Marker label (optional)",
                px(240.),
                window,
                cx,
            ))
            .child(button("rec-add-marker", "Drop marker", false, cx, |app, _, cx| {
                let label = app.marker_input.trim().to_owned();
                app.marker_input.clear();
                let _ = app.workers.service.send(Request::RecordMarker(label));
                cx.notify();
            }));
        if !rec.markers.is_empty() {
            marker_row = marker_row.child(div().text_xs().text_color(theme::dim()).child(format!(
                "{} marker(s) dropped",
                rec.markers.len()
            )));
        }
        card = card.child(marker_row);
    }

    card
}

fn recordings_list(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    let mut card = panel().flex_1().min_w(px(460.)).child(
        div()
            .flex()
            .items_center()
            .justify_between()
            .child(heading(
                format!("Saved recordings ({})", app.recordings.len()),
                "Stored in ~/.local/share/xdm100/recordings",
            ))
            .child(button("rec-refresh", "Refresh", false, cx, |app, _, _| {
                let _ = app.workers.service.send(Request::ListRecordings);
            })),
    );

    if app.recordings.is_empty() {
        return card.child(
            div()
                .text_color(theme::dim())
                .child("No recordings yet. Enable the mixer and click Record stereo or Record multitrack above."),
        );
    }

    for (idx, entry) in app.recordings.iter().enumerate() {
        let selected = app.selected_recording == Some(idx);
        let playing = app
            .state
            .recorder
            .playing
            .as_deref()
            .is_some_and(|p| p == entry.mix_file.to_string_lossy());
        let mix_file = entry.mix_file.clone();
        let dir = entry.dir.clone();
        let mode = match entry.tracks {
            Tracks::Stereo => "Stereo".into(),
            Tracks::Multi => format!("Multitrack ({} tracks)", entry.track_files.len()),
        };

        let mut row = div()
            .p_3()
            .rounded_md()
            .bg(if selected {
                theme::surface()
            } else {
                theme::background()
            })
            .border_1()
            .border_color(if selected {
                theme::live()
            } else {
                theme::border()
            })
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .child(div().text_sm().child(entry.name.clone()))
                            .child(div().text_xs().text_color(theme::dim()).child(format!(
                                "{} · {} · {} marker(s)",
                                mode,
                                format_duration(entry.duration_secs),
                                entry.markers.len()
                            ))),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_1()
                            .child(accent_button(
                                format!("rec-play-{idx}"),
                                if playing { "Stop" } else { "Play" },
                                playing,
                                theme::ok(),
                                cx,
                                move |app, _, _| {
                                    let req = if playing {
                                        Request::PlayRecording(None)
                                    } else {
                                        Request::PlayRecording(Some(mix_file.clone()))
                                    };
                                    let _ = app.workers.service.send(req);
                                },
                            ))
                            .child(button(
                                format!("rec-select-{idx}"),
                                if selected { "Selected" } else { "Export" },
                                selected,
                                cx,
                                move |app, _, cx| {
                                    app.select_recording(idx, cx);
                                },
                            ))
                            .child(accent_button(
                                format!("rec-del-{idx}"),
                                "Delete",
                                false,
                                theme::muted(),
                                cx,
                                move |app, _, _| {
                                    let _ = app
                                        .workers
                                        .service
                                        .send(Request::DeleteRecording(dir.clone()));
                                },
                            )),
                    ),
            );

        if !entry.markers.is_empty() {
            let mut chips = div().flex().flex_wrap().gap_1();
            for m in &entry.markers {
                chips = chips.child(
                    div()
                        .px_2()
                        .py_0p5()
                        .rounded_sm()
                        .bg(theme::track())
                        .text_xs()
                        .child(format!("{} {}", format_duration(m.time_secs), m.label)),
                );
            }
            row = row.child(chips);
        }

        card = card.child(row);
    }

    card
}

fn export_card(app: &MicApp, window: &Window, cx: &mut Context<MicApp>) -> Div {
    let selected = app
        .selected_recording
        .and_then(|i| app.recordings.get(i))
        .cloned();

    let mut card = panel().w(px(440.)).child(heading(
        "Platform export",
        "ITU-R BS.1770-4 / EBU R128 loudness normalization + true-peak limiting",
    ));

    let Some(entry) = selected else {
        return card.child(
            div()
                .text_color(theme::dim())
                .child("Select a recording from the list to configure platform loudness export."),
        );
    };

    let mut presets = div().flex().flex_wrap().gap_1();
    for preset in ExportPreset::BUILTIN {
        presets = presets.child(button(
            format!("exp-preset-{}", preset.label()),
            preset.label(),
            app.export_preset == preset,
            cx,
            move |app, _, cx| {
                app.export_preset = preset;
                app.refresh_export_output();
                cx.notify();
            },
        ));
    }

    let mut formats = div().flex().flex_wrap().gap_1();
    for fmt in ExportFormat::ALL {
        formats = formats.child(button(
            format!("exp-fmt-{}", fmt.label()),
            fmt.label(),
            app.export_format == fmt,
            cx,
            move |app, _, cx| {
                app.export_format = fmt;
                app.refresh_export_output();
                cx.notify();
            },
        ));
    }

    let src = entry.mix_file.clone();
    card = card
        .child(div().text_xs().text_color(theme::dim()).child(format!("Source: {}", entry.name)))
        .child(div().text_xs().text_color(theme::dim()).child("Target loudness"))
        .child(presets)
        .child(div().text_xs().text_color(theme::dim()).child("Format"))
        .child(formats)
        .child(div().text_xs().text_color(theme::dim()).child("Output file"))
        .child(app.text_input_box(
            "export-output-path",
            InputField::ExportOutput,
            "/path/to/export.wav",
            px(400.),
            window,
            cx,
        ))
        .child(accent_button(
            "export-run",
            "Export recording",
            true,
            theme::live(),
            cx,
            move |app, _, cx| {
                let output = PathBuf::from(app.export_output.trim());
                if output.as_os_str().is_empty() {
                    app.export_status = Some(Err("enter an output file path".into()));
                } else {
                    app.export_status = Some(Ok("Exporting...".into()));
                    let _ = app.workers.service.send(Request::ExportRecording {
                        source: src.clone(),
                        output,
                        preset: app.export_preset,
                        format: app.export_format,
                    });
                }
                cx.notify();
            },
        ));

    if let Some(status) = &app.export_status {
        let (col, text) = match status {
            Ok(msg) => (theme::ok(), msg.clone()),
            Err(err) => (theme::muted(), format!("Export failed: {err}")),
        };
        card = card.child(
            div()
                .px_3()
                .py_2()
                .rounded_md()
                .border_1()
                .border_color(col)
                .text_xs()
                .child(text),
        );
    }

    card
}
