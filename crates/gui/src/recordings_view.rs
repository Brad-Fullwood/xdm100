//! The Recordings page: record, listen back, and save a copy to share.
use crate::{
    app::{Confirm, InputField, MicApp, SILENT},
    controls::{
        Control, Look, blocked, button, choices, dial, duration, icon, lamp, led_row, note, on_rack,
        panel, tip, title,
    },
    theme, transcript_view,
};
use gpui::{
    Bounds, Context, Div, FontWeight, Hsla, MouseButton, MouseDownEvent, Role, SharedString,
    Window, canvas, div, fill, point, prelude::*, px, size,
};
use std::time::{SystemTime, UNIX_EPOCH};
use xdm100_core::{
    ipc::Request,
    mixer::{Mix, Tracks},
    recording::{ExportFormat, ExportPreset, RecordingEntry},
};

pub fn render(app: &MicApp, window: &Window, cx: &mut Context<MicApp>) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_5()
        .child(recorder(app, window, cx))
        .child(match app.recording() {
            Some(entry) => player(app, entry, window, cx),
            None if app.state.recorder.recording => div(),
            None => panel()
                .items_center()
                .py_8()
                .child(icon("audio-lines", 44., theme::dim()))
                .child(title("Nothing recorded yet", 24.))
                .child(note("Press the red button, say something, and press it again. It shows up here.")),
        })
        .child(library(app, cx))
}

fn recorder(app: &MicApp, window: &Window, cx: &mut Context<MicApp>) -> Div {
    let state = &app.state.recorder;
    let on = state.recording;
    let kinds = [
        (Tracks::Stereo, "One file".into()),
        (Tracks::Multi, "One file for each channel too".into()),
    ];
    let level = app
        .mix_meters
        .get(&Mix::Recording)
        .map_or([app.output.level, app.output.held], |p| {
            [p[0].level.max(p[1].level), p[0].held.max(p[1].held)]
        });
    let level = if app.connected { level } else { [SILENT; 2] };
    let big = div()
        .id("big-record")
        .debug_selector(|| "big-record".into())
        .role(Role::Button)
        .aria_label(if on { "Stop recording" } else { "Start recording" })
        .tab_index(0)
        .flex_none()
        .size(px(96.))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(theme::well())
        .border_4()
        .border_color(theme::raised())
        .cursor_pointer()
        .hover(|s| s.border_color(theme::line()))
        .focus_visible(|s| s.border_color(theme::text()))
        .on_click(cx.listener(|app, _, _, _| {
            if app.state.recorder.recording {
                app.send(Request::RecordStop);
            } else {
                app.send(Request::RecordStart {
                    tracks: app.tracks,
                    name: None,
                });
            }
        }))
        .relative()
        // Dark glass that lights up while it records.
        .child(lamp(on, theme::red(), 74.))
        .child(
            div().absolute().inset_0().flex().items_center().justify_center().child(if on {
                div().size(px(24.)).rounded_sm().bg(theme::well())
            } else {
                div().size(px(26.)).rounded_full().bg(theme::red())
            }),
        );
    let right = if on {
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_end()
                    .gap_3()
                    .child(title(duration(state.elapsed_secs), 52.).text_color(theme::red()))
                    .child(div().pb_2().text_color(theme::dim()).child(match state.markers.len() {
                        0 => "Recording".to_owned(),
                        1 => "Recording, 1 marker".to_owned(),
                        n => format!("Recording, {n} markers"),
                    })),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(app.text_field(
                        "marker",
                        InputField::MarkerLabel,
                        "Marker name (optional)",
                        px(230.),
                        window,
                        cx,
                    ))
                    .child(
                        button("add-marker", Some("flag"), "Mark this moment", Look::Quiet, cx, |app, _, cx| {
                            app.accept(InputField::MarkerLabel, cx)
                        })
                        .tooltip(tip("Puts a flag on the recording, so you can find this place later.")),
                    ),
            )
    } else {
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(title("Record", 26.))
            .child(note(if app.mixer.enabled {
                "Records the mixer's Recording mix: your mic, and whatever else you put in it. \
                 When you stop, the volume is set to a normal listening level for you."
            } else {
                "Records your mic. When you stop, the volume is set to a normal listening level \
                 for you. Turn on the mixer to record music or a call with it."
            }))
            .child(choices("tracks", kinds, &app.tracks, theme::compressor(), cx, |app, to, cx| {
                app.tracks = to;
                cx.notify();
            }))
    };
    panel()
        .gap_4()
        .child(div().flex().items_center().gap_5().child(big).child(right.flex_1().min_w_0()))
        .child(led_row(level[0], level[1]))
        .when(app.state.mic.as_ref().is_some_and(|m| m.muted), |s| {
            s.child(muted_warning("Your mic is muted, so your voice is not recorded.", cx))
        })
        .when(!app.connected, |s| {
            s.child("The mic is not connected, so your voice is not recorded.")
        })
}

/// Says what a muted mic means here, with the way out next to it.
pub fn muted_warning(text: &'static str, cx: &mut Context<MicApp>) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_3()
        .child(icon("mic-off", 20., theme::red()))
        .child(div().font_weight(FontWeight::SEMIBOLD).child(text))
        .child(button("unmute-here", Some("mic"), "Unmute", Look::Lit(theme::amber()), cx, |app, _, _| {
            app.send(Request::Mute(false))
        }))
}

fn describe_loudness(entry: &RecordingEntry) -> Option<String> {
    let loudness = entry.loudness?;
    let words = match loudness {
        l if l < -60.0 => return Some("Silent: nobody spoke, or the mic was muted".into()),
        l if l < -30.0 => "very quiet",
        l if l < -20.0 => "a little quiet",
        l if l < -12.0 => "a normal level",
        _ => "loud",
    };
    Some(match entry.levelled_db.filter(|db| db.abs() >= 0.5) {
        Some(db) if db > 0.0 => format!("Volume: {words}, after raising it {db:.0} dB"),
        Some(db) => format!("Volume: {words}, after lowering it {:.0} dB", -db),
        None => format!("Volume: {words}"),
    })
}

pub(crate) fn age(created: u64) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let (minutes, plural) = (now.saturating_sub(created) / 60, |n: u64| if n == 1 { "" } else { "s" });
    match minutes {
        0 => "just now".into(),
        m @ 1..60 => format!("{m} minute{} ago", plural(m)),
        m if m < 60 * 24 => format!("{} hour{} ago", m / 60, plural(m / 60)),
        m => format!("{} day{} ago", m / 1440, plural(m / 1440)),
    }
}

/// The shape of the sound. `played` is how far through it is, from 0 to 1.
pub fn waveform(peaks: Vec<f32>, played: Option<f32>, colour: Hsla, markers: Vec<f32>, cuts: Vec<[f32; 2]>) -> impl IntoElement {
    // Drawn relative to its own loudest part, so a quiet recording is still visible.
    let top = peaks.iter().copied().fold(0.0f32, f32::max).max(0.02);
    canvas(|_, _, _| (), move |area, (), window, _| {
        let count = (f32::from(area.size.width) / 4.0) as usize;
        if count == 0 {
            return;
        }
        let middle = area.center().y;
        for i in 0..count {
            let from = i * peaks.len() / count;
            let to = ((i + 1) * peaks.len() / count).max(from + 1).min(peaks.len());
            let peak = peaks.get(from..to).map_or(0.0, |p| p.iter().copied().fold(0.0, f32::max));
            let height = (area.size.height * (peak / top)).max(px(2.));
            let past = played.is_some_and(|p| (i as f32) < p * count as f32);
            let bar = Bounds::new(
                point(area.left() + px(i as f32 * 4.0), middle - height / 2.),
                size(px(2.6), height),
            );
            let at = (i as f32 + 0.5) / count as f32;
            let cut = cuts.iter().any(|[from, to]| (*from..*to).contains(&at));
            let colour = if cut { colour.opacity(0.16) } else if past || played.is_none() { colour } else { colour.opacity(0.42) };
            window.paint_quad(fill(bar, colour).corner_radii(px(1.3)));
        }
        for marker in &markers {
            let x = area.left() + area.size.width * *marker;
            let flag = Bounds::new(point(x, area.top()), size(px(2.), area.size.height));
            window.paint_quad(fill(flag, theme::exciter()));
            let cloth = Bounds::new(point(x, area.top()), size(px(12.), px(9.)));
            window.paint_quad(fill(cloth, theme::exciter()).corner_radii(px(1.)));
        }
        if let Some(played) = played {
            let x = area.left() + area.size.width * played;
            let head = Bounds::new(point(x, area.top()), size(px(2.), area.size.height));
            window.paint_quad(fill(head, theme::text()));
        }
    })
    .size_full()
}

/// How far through this recording playback is, from 0 to 1, while it plays.
fn progress(app: &MicApp, entry: &RecordingEntry) -> Option<f32> {
    let state = &app.state.recorder;
    let playing = state.playing.as_deref()?;
    (entry.mix_file.to_string_lossy() == playing).then(|| {
        (state.play_position_secs / state.play_duration_secs.max(0.01)).clamp(0.0, 1.0) as f32
    })
}

fn player(app: &MicApp, entry: &RecordingEntry, window: &Window, cx: &mut Context<MicApp>) -> Div {
    let played = progress(app, entry);
    let length = entry.duration_secs.max(0.01);
    let markers = entry
        .markers
        .iter()
        .map(|m| (m.time_secs / length).clamp(0.0, 1.0) as f32)
        .collect();
    let cuts = app.reading.cuts().iter().map(|cut| cut.map(|t| (t / length) as f32)).collect();
    let sound = entry.mix_file.clone();
    let folder = entry.dir.clone();
    let doomed = entry.dir.clone();
    let sure = app.confirm == Some(Confirm::DeleteRecording(entry.dir.clone()));
    let area = std::rc::Rc::new(std::cell::Cell::new(Bounds::default()));
    let wave = div()
        .id("wave")
        .debug_selector(|| "wave".into())
        .relative()
        .h(px(130.))
        .w_full()
        .p_3()
        .rounded_md()
        .bg(theme::well())
        .when(played.is_some(), |s| {
            let area = area.clone();
            s.cursor_pointer()
                .tooltip(tip("Click to jump to this place"))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |app, event: &MouseDownEvent, _, _| {
                        let area: Bounds<gpui::Pixels> = area.get();
                        let at = (event.position.x - area.left()) / area.size.width.max(px(1.));
                        app.send(Request::SeekRecording(at.clamp(0.0, 1.0) as f64 * length));
                    }),
                )
        })
        .child(if entry.peaks.is_empty() {
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_color(theme::dim())
                .child("No picture for this recording")
                .into_any_element()
        } else {
            div()
                .size_full()
                .relative()
                .child(
                    canvas(move |bounds, _, _| area.set(bounds), |_, (), _, _| {})
                        .absolute()
                        .inset_0(),
                )
                .child(waveform(entry.peaks.clone(), played, theme::compressor(), markers, cuts))
                .into_any_element()
        });
    let name = if app.renaming.is_some() {
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(app.text_field(
                "recording-name",
                InputField::RecordingName,
                "Name",
                px(320.),
                window,
                cx,
            ))
            .child(button("rename-save", Some("check"), "Save", Look::Lit(theme::amber()), cx, |app, _, cx| {
                app.accept(InputField::RecordingName, cx)
            }))
    } else {
        let current = entry.name.clone();
        div()
            .flex()
            .items_center()
            .gap_2()
            .min_w_0()
            .child(title(entry.name.clone(), 26.).min_w_0().truncate())
            .child(
                button("rename", Some("pencil"), "", Look::Quiet, cx, move |app, window, cx| {
                    app.renaming = Some(current.clone());
                    app.type_into(InputField::RecordingName, window, cx);
                })
                .tooltip(tip("Rename")),
            )
    };
    let play = if played.is_some() {
        button("play", Some("square"), "Stop", Look::Lit(theme::amber()), cx, |app, _, _| {
            app.send(Request::PlayRecording(None))
        })
    } else {
        button("play", Some("play"), "Play", Look::Lit(theme::amber()), cx, move |app, _, _| {
            app.send(Request::PlayRecording(Some(sound.clone())))
        })
    };
    let time = match played {
        Some(p) => format!("{} / {}", duration(p as f64 * length), duration(length)),
        None => duration(length),
    };
    let mut flags = div().flex().flex_wrap().gap_2();
    for (i, marker) in entry.markers.iter().enumerate() {
        let at = marker.time_secs;
        let label = if marker.label.is_empty() { "Marker" } else { &marker.label };
        flags = flags.child(
            button(
                format!("marker-{i}"),
                Some("flag"),
                format!("{label} {}", duration(at)),
                Look::Quiet,
                cx,
                move |app, _, _| app.send(Request::SeekRecording(at)),
            )
            .tooltip(tip("Jump here while it plays")),
        );
    }
    panel()
        .gap_3()
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_3()
                .child(name)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(button("show-folder", Some("folder-open"), "Show the files", Look::Quiet, cx, move |_, _, cx| {
                            cx.reveal_path(&folder)
                        }))
                        .child(if sure {
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child("Delete it for good?")
                                .child(button("delete-yes", None, "Delete", Look::Lit(theme::red()), cx, move |app, _, cx| {
                                    app.confirm = None;
                                    app.send(Request::DeleteRecording(doomed.clone()));
                                    cx.notify();
                                }))
                                .child(button("delete-no", None, "Keep it", Look::Quiet, cx, |app, _, cx| {
                                    app.confirm = None;
                                    cx.notify();
                                }))
                        } else {
                            div().child(button("delete", Some("trash-2"), "Delete", Look::Quiet, cx, move |app, _, cx| {
                                app.confirm = Some(Confirm::DeleteRecording(doomed.clone()));
                                cx.notify();
                            }))
                        }),
                ),
        )
        .child(wave)
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_3()
                .child(play)
                .child(div().font_weight(FontWeight::SEMIBOLD).child(time))
                .child(div().text_color(theme::dim()).children(describe_loudness(entry))),
        )
        .when(!entry.markers.is_empty(), |s| s.child(flags))
        .child(transcript_view::render(app, entry, window, cx))
        .child(share(app, cx))
}

fn service(preset: ExportPreset) -> &'static str {
    match preset {
        ExportPreset::Spotify => "Spotify",
        ExportPreset::ApplePodcasts => "Apple Podcasts",
        ExportPreset::YouTube => "YouTube",
        ExportPreset::SoundCloud => "SoundCloud",
        ExportPreset::Twitch => "Twitch",
        ExportPreset::Broadcast => "TV and radio",
        ExportPreset::Custom { .. } => "Custom",
    }
}

fn file_kind(format: ExportFormat) -> &'static str {
    match format {
        ExportFormat::Mp3 { .. } => "MP3, small and plays anywhere",
        ExportFormat::Flac => "FLAC, full quality, half the size",
        ExportFormat::Wav16 => "WAV 16-bit",
        ExportFormat::Wav24 => "WAV 24-bit, for editing",
    }
}

/// Save a copy at the loudness a service expects.
fn share(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    let (loudness, peak) = app.export_preset.loudness();
    let custom = ExportPreset::Custom {
        target_lufs: loudness,
        true_peak_db: peak,
    };
    let is_custom = matches!(app.export_preset, ExportPreset::Custom { .. });
    let presets = ExportPreset::BUILTIN
        .into_iter()
        .chain([custom])
        .map(|p| (p, SharedString::from(service(p))));
    let formats = [
        ExportFormat::Mp3 { kbps: 320 },
        ExportFormat::Flac,
        ExportFormat::Wav16,
        ExportFormat::Wav24,
    ]
    .map(|f| (f, SharedString::from(file_kind(f))));
    let skin = on_rack(theme::compressor());
    div()
        .flex()
        .flex_col()
        .gap_3()
        .pt_3()
        .border_t_1()
        .border_color(theme::line())
        .child(title("Save a copy to share", 21.))
        .child(note("Each service wants a certain loudness. Pick where it is going and the copy is set to match."))
        .child(choices("export-for", presets, &app.export_preset, theme::compressor(), cx, |app, to, cx| {
            app.export_preset = to;
            cx.notify();
        }))
        .when(is_custom, |s| {
            s.child(
                div()
                    .flex()
                    .gap_3()
                    .child(dial(Control::ExportLoudness, Some(loudness), 64., skin, cx))
                    .child(dial(Control::ExportPeak, Some(peak), 64., skin, cx)),
            )
        })
        .child(choices("export-as", formats, &app.export_format, theme::compressor(), cx, |app, to, cx| {
            app.export_format = to;
            cx.notify();
        }))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_3()
                .child(if app.exporting {
                    blocked("export", "Saving", "This takes a few seconds").into_any_element()
                } else {
                    button("export", Some("upload"), "Save a copy", Look::Lit(theme::compressor()), cx, |app, _, cx| {
                        app.export(cx)
                    })
                    .into_any_element()
                })
                .when(!app.reading.cuts().is_empty(), |s| {
                    s.child(note("Without the parts you left out of the text above."))
                })
                .children(app.export_result.as_ref().map(transcript_view::result_line)),
        )
}

fn library(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    let mut list = div().flex().flex_col().gap_1();
    for (i, entry) in app.recordings.iter().enumerate() {
        let chosen = app.selected_recording.as_ref() == Some(&entry.dir);
        let dir = entry.dir.clone();
        let mut facts = vec![duration(entry.duration_secs), age(entry.created_unix)];
        if entry.tracks == Tracks::Multi {
            facts.push(format!("{} channel files", entry.track_files.len()));
        }
        list = list.child(
            div()
                .id(("recording", i))
                .debug_selector(move || format!("recording-{i}"))
                .role(Role::ListItem)
                .tab_index(0)
                .flex()
                .items_center()
                .gap_4()
                .px_3()
                .py_2()
                .rounded_md()
                .cursor_pointer()
                .bg(if chosen { theme::raised() } else { gpui::transparent_black() })
                .hover(|s| s.bg(theme::raised()))
                .focus_visible(|s| s.bg(theme::line()))
                .on_click(cx.listener(move |app, _, _, cx| app.select_recording(Some(dir.clone()), cx)))
                .child(
                    div()
                        .w(px(300.))
                        .min_w_0()
                        .child(div().font_weight(FontWeight::SEMIBOLD).truncate().child(entry.name.clone()))
                        .child(div().text_size(px(13.)).text_color(theme::dim()).child(facts.join(", "))),
                )
                .child(div().flex_1().h(px(34.)).child(waveform(
                    entry.peaks.clone(),
                    None,
                    if chosen { theme::compressor() } else { theme::dim() },
                    Vec::new(),
                    Vec::new(),
                ))),
        );
    }
    div()
        .when(app.recordings.len() > 1, |s| {
            s.flex()
                .flex_col()
                .gap_2()
                .child(title(format!("All {} recordings", app.recordings.len()), 22.))
                .child(list)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ages_read_naturally() {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
        assert_eq!(age(now), "just now");
        assert_eq!(age(now - 60), "1 minute ago");
        assert_eq!(age(now - 7200), "2 hours ago");
        assert_eq!(age(now - 86400 * 3), "3 days ago");
    }
}
