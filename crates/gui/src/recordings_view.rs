//! The Library: record, find a recording, listen, read, and save a copy to share.
use crate::{
    bar::Scrolls,
    app::{Confirm, InputField, MicApp, Page, SILENT},
    controls::{
        Control, Look, blocked, button, choices, dial, duration, icon, lamp, led_row, menu, note, on_rack, panel, tip,
        title,
    },
    calls_view, followup_view, lab_view,
    page::{self, Width, filled},
    said_view, theme, transcript_view, when,
};
use gpui::{
    Bounds, Context, Div, FontWeight, Hsla, MouseButton, MouseDownEvent, Role, Stateful, Window, canvas,
    div, fill, point, prelude::*, px, relative, size,
};
use std::path::PathBuf;
use xdm100_core::{
    ipc::Request,
    marks,
    mixer::{Mix, Tracks},
    recording::{ExportFormat, ExportPreset, RecordingEntry},
    words::{Said, Transcript, Who},
};

/// Which recordings the list shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    All,
    Calls,
    Yours,
}

pub fn render(app: &MicApp, window: &Window, cx: &mut Context<MicApp>) -> Div {
    let width = Width::of(window);
    let entry = app.recording();
    let making = app.state.recorder.recording && !(app.beside_take && entry.is_some());
    if let Some(entry) = entry.filter(|_| page::grand(window) && !making && !app.reading.is_bare()) {
        let huge = crate::header::huge(window);
        // The wave over the whole width, and under it the text with what belongs to it.
        let voice = huge.then(|| lab_view::on_library(app, window, cx)).flatten();
        let wave = panel().gap_4().child(head(app, Some(entry), vec![], window, cx)).child(listen(app, entry, if huge { 280. } else { 170. }, voice.is_some(), cx));
        let text = panel().child(
            transcript_view::render(app, entry, window, cx).pt_0().border_0().id("what-was-said").anchor_scroll(Some(app.finding.text.clone())),
        );
        // A short text needs no box to the foot of the window.
        let text = if transcript_view::fits(app, window) { text.self_start() } else { text };
        let share = (!app.state.recorder.recording || app.beside_take).then(|| share(app, entry, huge, cx).flex_none());
        // The facts stand under the name. Only a recording that kept the plain voice has more to say.
        let more = (entry.voice_file.is_some() && !huge).then(|| about(entry, cx).flex_none());
        let after = followup_view::card(app, entry, window, cx).map(|(card, _)| card);
        let side: Vec<Div> = if huge {
            // The voice takes what the cards leave of the column. Its page has the other sounds.
            after.into_iter().chain(share).chain(voice.map(|voice| filled(panel().child(voice)))).collect()
        } else {
            after.into_iter().chain(share).chain(more).collect()
        };
        return page::columns().child(library_column(app, window, cx)).child(
            page::column("library-main", None)
                .child(wave.flex_none())
                .child(page::beside(text, followup_view::beside_width(window), side))
                .scrolls("library-main"),
        );
    }
    let compact = width == Width::Small || (width == Width::Middle && !page::tall(window));
    // Without a text the voice itself fills a high page.
    let voice = (page::tall(window) && width != Width::Small && !making && app.reading.is_bare()).then(|| lab_view::on_library(app, window, cx)).flatten();
    let landscape = voice.is_some();
    let main = match entry {
        // A recording that was opened meanwhile is shown: the card beside it still counts and stops the new one.
        _ if making => now(app, window, cx),
        Some(entry) => panel()
            .gap_4()
            .child(head(app, Some(entry), vec![], window, cx))
            .when(compact && app.reading.export_open, |s| s.child(share(app, entry, true, cx).p_0().flex_none()))
            .child(listen(app, entry, if landscape { 170. } else { wave_height(app, width, window) }, landscape, cx))
            .child(transcript_view::render(app, entry, window, cx).id("what-was-said").anchor_scroll(Some(app.finding.text.clone())))
            .children(voice),
        None => panel()
            .items_center()
            .justify_center()
            .py_8()
            .child(icon("audio-lines", 44., theme::dim()))
            .map(|s| match (app.recordings_error.is_some(), app.recordings_loaded, app.connected) {
                (_, _, false) => s.child(title("Waiting for the service", 26.)),
                (true, _, _) => s.child(title("Library unavailable", 26.)).child(note("Refresh to check again.")),
                (_, false, _) => s.child(title("Looking for recordings", 26.)),
                _ => s.child(title("Nothing recorded yet", 28.)).child(note("Press the red button, say something, and press it again. It shows up here.")),
            }),
    };
    // A long text scrolls in what is left of the window. Without one the panel ends where its words end.
    let main = if app.reading.is_bare() && !making && !landscape { main.flex_none() } else { filled(main) };
    // A copy of what is still being recorded cannot be made.
    let share = entry.filter(|_| !making && !compact).map(|entry| share(app, entry, width == Width::Middle, cx));
    match width {
        Width::Small => page::stack().child(recorder(app, true, cx)).child(if !making && (app.list_open || (entry.is_none() && !app.recordings.is_empty())) { shelf(app, true, window, cx) } else { main.flex_none() }),
        Width::Middle => page::columns()
            .child(library_column(app, window, cx))
            .child(page::column("library-main", None).child(main).children(share.map(Styled::flex_none)).scrolls("library-main")),
        Width::Large => page::columns()
            .child(library_column(app, window, cx))
            .child(page::column("library-main", None).child(main).scrolls("library-main"))
            .children(share.zip(entry).map(|(share, entry)| {
                // What a call left to do is worth more than its facts, which stand under the name then.
                let beside = followup_view::card(app, entry, window, cx).map_or_else(|| about(entry, cx).flex_none(), |(card, _)| card);
                page::column("library-share", Some(410.)).child(beside).child(share.flex_none()).scrolls("library-share")
            })),
    }
}

/// How high the wave is. Without a transcript nothing else fills the page, so the wave takes the room.
fn wave_height(app: &MicApp, width: Width, window: &Window) -> f32 {
    let usual = if width == Width::Small || crate::header::low(window) { 78. } else { 132. };
    if !app.reading.is_bare() || width == Width::Small {
        return usual;
    }
    // What the strip, the heading, the play row and the offer of a transcript take.
    (f32::from(window.viewport_size().height) - 470.).clamp(usual, 280.)
}

/// Recording and all recordings, beside what is open.
pub fn library_column(app: &MicApp, window: &Window, cx: &mut Context<MicApp>) -> Stateful<Div> {
    page::column("library-list", Some(340.))
        .child(recorder(app, false, cx).flex_none())
        .child(shelf(app, false, window, cx).flex_none())
        .scrolls("library-list")
}

fn recorder(app: &MicApp, compact: bool, cx: &mut Context<MicApp>) -> Div {
    let state = &app.state.recorder;
    let on = state.recording;
    let kinds = [(Tracks::Stereo, "One file".into()), (Tracks::Multi, "Each channel too".into())];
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
        .size(px(if compact { 44. } else { 68. }))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(theme::well())
        .border_3()
        .border_color(theme::raised())
        .cursor_pointer()
        .hover(|s| s.border_color(theme::line()))
        .focus_visible(|s| s.border_color(theme::text()))
        .on_click(cx.listener(|app, _, _, _| {
            if app.state.recorder.recording {
                app.stop_recording();
            } else {
                app.start_recording(app.tracks, None);
            }
        }))
        .relative()
        // Dark glass that lights up while it records.
        .child(lamp(on, theme::red(), if compact { 32. } else { 52. }))
        .child(
            div().absolute().inset_0().flex().items_center().justify_center().child(if on {
                div().size(px(18.)).rounded_sm().bg(theme::well())
            } else {
                div().size(px(20.)).rounded_full().bg(theme::red())
            }),
        );
    let (head, words) = if on {
        (duration(state.elapsed_secs), "Recording. Press to stop.")
    } else if app.mixer.enabled {
        ("Record".into(), "The mixer's Recording mix.")
    } else {
        ("Record".into(), "Your mic. Turn on the mixer to add music or a call.")
    };
    let type_of_take = (!on).then(|| choices("tracks", kinds, &app.tracks, theme::cream(), cx, |app, to, cx| {
        app.tracks = to;
        cx.notify();
    }));
    let controls = div().flex().items_center().gap_3().child(big).child(
        div()
            .flex_1()
            .min_w_0()
            .child(title(head, if compact { 21. } else { 26. }).when(on, |s| s.text_color(theme::red())))
            .child(note(words).text_size(px(13.5)).line_height(px(18.))),
    ).when(app.connected, |s| s.child(
        button("refresh-library", Some("refresh-cw"), "", Look::Quiet, cx, |app, _, cx| app.refresh_library(cx))
            .aria_label("Refresh recordings")
            .tooltip(tip("Refresh recordings, including any restored from the Trash")),
    ));
    let meter = led_row(level[0], level[1]);
    let card = if compact {
        panel().gap_2().py_2().child(div().flex().items_center().gap_3().child(controls.flex_1().min_w_0()).children(type_of_take)).child(meter)
    } else {
        panel().child(controls).child(meter).children(type_of_take)
    };
    card
        .when_some(app.recordings_error.as_ref(), |s, why| s.child(note(why.clone())))
        .when(app.state.moving_to_trash.is_some(), |s| s.child(note("Moving a recording to the Trash…")))
        .when(app.muted(), |s| s.child(muted_warning("You are muted, so your voice is not recorded.", cx)))
        .when(!app.connected, |s| {
            s.child("The mic is not connected, so your voice is not recorded.")
        })
}

/// The recording that is being made.
fn now(app: &MicApp, window: &Window, cx: &mut Context<MicApp>) -> Div {
    let state = &app.state.recorder;
    let levels = app.history.borrow().latest(160);
    let mut flags = div().flex().flex_wrap().gap_2();
    for marker in &state.markers {
        let label = if marker.label.is_empty() { "Marker" } else { &marker.label };
        flags = flags.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .px_3()
                .py_1()
                .rounded_md()
                .bg(theme::raised())
                .child(icon("flag", 15., theme::exciter()))
                .child(format!("{label} {}", duration(marker.time_secs))),
        );
    }
    panel()
        .gap_4()
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap_4()
                .child(lamp(true, theme::red(), 20.))
                .child(div().flex_1().child(title("Recording", 28.)).child(note("It is saved as you go, and opens here when you stop.")))
                .child(title(duration(state.elapsed_secs), 56.).text_color(theme::red())),
        )
        .child(filled(div()).min_h(px(150.)).max_h(px(420.)).p_3().rounded_md().bg(theme::well()).child(
            // Against full scale, so that a quiet voice looks quiet.
            waveform_to(1.0, levels, None, theme::compressor(), vec![], vec![], vec![]),
        ))
        .child(
            div()
                .flex()
                .flex_none()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(app.text_field("marker", InputField::MarkerLabel, "Marker name (optional)", px(260.), window, cx))
                .child(
                    button("add-marker", Some("flag"), "Mark this moment", Look::Lit(theme::amber()), cx, |app, _, cx| {
                        app.accept(InputField::MarkerLabel, cx)
                    })
                    .tooltip(tip("Puts a flag on the recording, so you can find this place later.")),
                ),
        )
        .when(!state.markers.is_empty(), |s| s.child(flags.flex_none()))
        .child(div().flex_1())
}

/// Says what a muted mic means here, with the way out next to it.
pub fn muted_warning(text: &'static str, cx: &mut Context<MicApp>) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_3()
        // The sign stays beside its words when they wrap.
        .child(
            div()
                .flex()
                .flex_1()
                .min_w(px(180.))
                .items_center()
                .gap_3()
                .child(div().flex_none().child(icon("mic-off", 20., theme::red())))
                .child(div().flex_1().min_w_0().font_weight(FontWeight::SEMIBOLD).child(text)),
        )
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

pub(crate) fn loudest(peaks: &[f32]) -> f32 {
    peaks.iter().copied().fold(0.0f32, f32::max).max(0.02)
}

/// Who speaks when in the open recording, in the colours of the call.
pub(crate) fn voices(app: &MicApp, length: f64) -> Vec<([f32; 2], Hsla)> {
    let Some(transcript) = &app.reading.transcript else { return vec![] };
    let part = |said: &Said| {
        let (from, to) = (said.words.first()?.start, said.words.last()?.end);
        let colour = if said.who? == Who::You { calls_view::you() } else { calls_view::them() };
        Some(([(from / length) as f32, (to / length) as f32], colour))
    };
    let mut parts: Vec<_> = transcript.said.iter().filter_map(part).collect();
    parts.sort_by(|a, b| a.0[0].total_cmp(&b.0[0]));
    parts
}

/// The shape of the sound. `played` is how far through it is, from 0 to 1.
pub fn waveform(peaks: Vec<f32>, played: Option<f32>, colour: Hsla, markers: Vec<f32>, cuts: Vec<[f32; 2]>) -> impl IntoElement {
    // Drawn relative to its own loudest part, so a quiet recording is still visible.
    let top = loudest(&peaks);
    waveform_to(top, peaks, played, colour, markers, cuts, vec![])
}

/// The same, with `top` as the peak that fills the height, and parts in a colour of their own, in order.
pub(crate) fn waveform_to(
    top: f32,
    peaks: Vec<f32>,
    played: Option<f32>,
    colour: Hsla,
    markers: Vec<f32>,
    cuts: Vec<[f32; 2]>,
    parts: Vec<([f32; 2], Hsla)>,
) -> impl IntoElement {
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
            // Someone who falls in for a word shows, although the longer turn goes on around it.
            let part = parts.partition_point(|([from, _], _)| *from <= at);
            let colour = parts[..part].iter().rev().take(4).find(|([_, to], _)| at < *to).map_or(colour, |(_, own)| *own);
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

/// The name of what is open, what it is looked at as, and what can be done with it.
/// `between` stands in the same row, where the window is wide enough.
pub fn head(app: &MicApp, entry: Option<&RecordingEntry>, between: Vec<Div>, window: &Window, cx: &mut Context<MicApp>) -> Div {
    let views = [(Page::Recordings, "Listen and read".into()), (Page::Voice, "Voice".into())];
    let view = choices("library-view", views, &app.page, theme::cream(), cx, |app, page, cx| app.open_page(page, cx));
    let row = div().flex().flex_none().flex_wrap().items_center().justify_between().gap_3();
    let Some(entry) = entry else {
        return row.child(title("Your voice", 26.)).children(between).child(view);
    };
    let can_move = app.can_trash(&entry.dir);
    let sure = can_move && app.confirm == Some(Confirm::DeleteRecording(entry.dir.clone()));
    let (folder, doomed) = (entry.dir.clone(), entry.dir.clone());
    let name = if app.renaming.is_some() {
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(app.text_field("recording-name", InputField::RecordingName, "Name", px(280.), window, cx))
            .child(button("rename-save", Some("check"), "Save", Look::Lit(theme::amber()), cx, |app, _, cx| {
                app.accept(InputField::RecordingName, cx)
            }))
    } else {
        let current = entry.name.clone();
        div().flex().items_center().gap_2().min_w_0().child(title(entry.name.clone(), 26.).min_w_0().truncate()).child(
            button("rename", Some("pencil"), "", Look::Quiet, cx, move |app, window, cx| {
                app.renaming = Some(current.clone());
                app.type_over(InputField::RecordingName, window, cx);
            })
            .tooltip(tip("Rename")),
        )
    };
    let mut facts = vec![format!("{}, {}", when::day(entry.created_unix), when::clock(entry.created_unix)), duration(entry.duration_secs)];
    if is_call(app, entry) {
        facts.push("from a call".into());
    }
    if entry.tracks == Tracks::Multi {
        facts.push(format!("{} channel files", entry.track_files.len()));
    }
    let beside = page::grand(window) && !app.reading.is_bare();
    if Width::of(window) == Width::Large && app.page == Page::Recordings && (beside || followup_view::any(app)) {
        facts.extend(entry.loudness.map(|l| if l < -60.0 { "silent".into() } else { format!("{l:.0} LUFS") }));
        facts.push(format!("{:.0} kHz, 24 bit", f64::from(entry.sample_rate) / 1000.0));
    }
    let actions = if sure {
        div()
            .flex()
            .items_center()
            .gap_2()
            .child("Move it to the Trash?")
            .child(button("delete-yes", None, "Move it", Look::Lit(theme::red()), cx, move |app, _, cx| {
                app.confirm = None;
                if app.can_trash(&doomed) {
                    app.send(Request::TrashRecording(doomed.clone()));
                }
                cx.notify();
            }))
            .child(button("delete-no", None, "Keep it", Look::Quiet, cx, |app, _, cx| {
                app.confirm = None;
                cx.notify();
            }))
    } else {
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(view)
            .when(app.page == Page::Recordings && (crate::header::narrow(window) || (Width::of(window) == Width::Middle && !page::tall(window))), |s| {
                let (label, look) = if app.reading.export_open { ("Close export", Look::Quiet) } else { ("Save a copy", Look::Lit(theme::compressor())) };
                s.child(button("show-export", Some("upload"), label, look, cx, |app, _, cx| {
                    app.reading.export_open = !app.reading.export_open;
                    app.menu = None;
                    cx.notify();
                }))
            })
            .child(
                button("show-folder", Some("folder-open"), "", Look::Quiet, cx, move |_, _, cx| cx.reveal_path(&folder))
                    .tooltip(tip("Show the files")),
            )
            .when(can_move, |s| s.child(
                button("delete", Some("trash-2"), "", Look::Quiet, cx, move |app, _, cx| {
                    app.confirm = Some(Confirm::DeleteRecording(doomed.clone()));
                    cx.notify();
                })
                .aria_label("Move this recording to the Trash")
                .tooltip(tip("Move this recording to the Trash")),
            ))
    };
    let others = (crate::header::narrow(window) && app.page == Page::Recordings && app.recordings.len() > 1).then(|| {
        button("show-list", Some("search"), "Find another", Look::Quiet, cx, |app, _, cx| {
            app.list_open = true;
            cx.notify();
        })
    });
    row.child(div().min_w_0().child(name).child(note(facts.join(", ")))).children(others).children(between).child(actions)
}

/// Whether it holds the notes of a call.
fn is_call(app: &MicApp, entry: &RecordingEntry) -> bool {
    app.past_calls.iter().any(|call| call.recording.as_ref() == Some(&entry.dir))
}

/// Whether the list shows this kind of recording now.
pub fn of_kind(app: &MicApp, entry: &RecordingEntry) -> bool {
    match app.library_kind {
        Kind::All => true,
        Kind::Calls => is_call(app, entry),
        Kind::Yours => !is_call(app, entry),
    }
}

/// Seconds between the numbers along a recording of this length.
fn step(length: f64) -> f64 {
    const STEPS: [f64; 13] = [1., 2., 5., 10., 15., 30., 60., 120., 300., 600., 900., 1800., 3600.];
    STEPS.into_iter().find(|step| length / step <= 9.0).unwrap_or(7200.)
}

/// The recording to click in, with times under it, and what plays it. `landscape` says that a part of it is shown as a
/// landscape on the same page, and the wave says which part.
pub fn listen(app: &MicApp, entry: &RecordingEntry, height: f32, landscape: bool, cx: &mut Context<MicApp>) -> Div {
    let played = progress(app, entry);
    let length = entry.duration_secs.max(0.01);
    let markers = entry.markers.iter().map(|m| (m.time_secs / length).clamp(0.0, 1.0) as f32).collect();
    let cuts = app.reading.cuts().iter().map(|cut| cut.map(|t| (t / length) as f32)).collect();
    let sound = entry.mix_file.clone();
    let area = std::rc::Rc::new(std::cell::Cell::new(Bounds::default()));
    let seen = area.clone();
    let wave = div()
        .id("wave")
        .debug_selector(|| "wave".into())
        .relative()
        .h(px(height))
        .w_full()
        .p_3()
        .rounded_md()
        .bg(theme::well())
        .cursor_pointer()
        .tooltip(tip(if played.is_some() { "Click to jump to this place" } else { "Click to play from this place" }))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |app, event: &MouseDownEvent, _, _| {
                let area: Bounds<gpui::Pixels> = area.get();
                let at = (event.position.x - area.left()) / area.size.width.max(px(1.));
                app.play_from(at.clamp(0.0, 1.0) as f64 * length);
            }),
        )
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
                .child(canvas(move |bounds, _, _| seen.set(bounds), |_, (), _, _| {}).absolute().inset_0())
                .child(waveform_to(loudest(&entry.peaks), entry.peaks.clone(), played, theme::compressor(), markers, cuts, voices(app, length)))
                .when(played.is_none(), |s| s.child(div().absolute().left_0().top_0().bottom_0().w(px(2.)).bg(theme::text())))
                .children(app.lab.part().filter(|_| landscape).map(|[from, to]| {
                    let [from, to] = [from, to].map(|t| (t / length).clamp(0.0, 1.0) as f32);
                    div()
                        .debug_selector(|| "shown-part".into())
                        .absolute()
                        .top(px(-6.))
                        .bottom(px(-6.))
                        .left(relative(from))
                        .w(relative(to - from))
                        .rounded_md()
                        .border_1()
                        .border_color(theme::cream().opacity(0.8))
                        .bg(theme::cream().opacity(0.10))
                }))
                .into_any_element()
        });
    let by = step(length);
    let ruler = div().relative().mx_3().h(px(16.)).children((0..=(length / by) as usize).map(|i| i as f64 * by).filter(|at| at / length < 0.97).map(
        |at| {
            let mark = div()
                .absolute()
                .left(relative((at / length) as f32))
                .text_size(px(12.))
                .line_height(px(14.))
                .text_color(theme::dim())
                .child(duration(at));
            if at > 0.0 { mark.ml(px(-20.)).w(px(40.)).text_center() } else { mark }
        },
    ));
    let play = if app.state.recorder.recording && played.is_none() {
        // The recording that is being made would hear it.
        blocked("play", "Play", "Stop the recording first. It would record this too.")
    } else if played.is_some() {
        button("play", Some("square"), "Stop", Look::Lit(theme::amber()), cx, |app, _, _| {
            app.send(Request::PlayRecording(None))
        })
    } else {
        button("play", Some("play"), "Play", Look::Lit(theme::amber()), cx, move |app, _, _| {
            app.send(Request::PlayRecording(Some(sound.clone())))
        })
    };
    let still = app.state.recorder.recording && played.is_none();
    let now = played.map_or(0.0, |p| p as f64 * length);
    let hop = |id: &'static str, name: &'static str, by: f64, what: &'static str, cx: &mut Context<MicApp>| {
        button(id, None, name, Look::Quiet, cx, move |app, _, _| app.play_from((now + by).clamp(0.0, (length - 0.1).max(0.0)))).tooltip(tip(what))
    };
    let hops = (!still && length > 20.0).then(|| {
        div().flex().gap_1()
            .child(hop("play-back", "-10 s", -10.0, "Ten seconds back", cx))
            .child(hop("play-on", "+10 s", 10.0, "Ten seconds on", cx))
    });
    let speed = app.play_speed();
    let speeds = (!still).then(|| {
        let name = |speed: f64| format!("{speed}x");
        let items = SPEEDS.map(|s| (name(s).into(), s == speed)).to_vec();
        menu(app, "play-speed", name(speed), items, cx, |app, i, cx| app.set_play_speed(SPEEDS[i], cx))
    });
    let time = format!("{} / {}", duration(played.map_or(0.0, |p| p as f64 * length)), duration(length));
    let mut row = div().flex().flex_wrap().items_center().gap_2().child(play.min_h(px(36.)).px(px(16.))).children(hops).children(speeds).child(title(time, 21.).mx_2());
    for (i, marker) in entry.markers.iter().enumerate() {
        let at = marker.time_secs;
        let marks::Named { label, from } = marks::name(marker, i, app.reading.transcript.as_ref());
        let name = if from < at { label } else { format!("{label} {}", duration(at)) };
        let flag = button(format!("marker-{i}"), Some("flag"), name, Look::Quiet, cx, move |app, _, _| {
            app.play_from(from)
        }).tooltip(tip(if from < at { "Play the words before this mark" } else { "Play from here" }));
        row = row.child(div().flex().flex_wrap().items_center().child(flag).when(from < at, |s| {
            s.child(button(format!("marker-time-{i}"), None, duration(at), Look::Quiet, cx, move |app, _, _| {
                app.play_from(at)
            }).tooltip(tip("Play from the exact mark")))
        }));
    }
    // Copies are saved in the Library, so only there it helps to know.
    let loudness = describe_loudness(entry).filter(|_| app.page != Page::Calls);
    div()
        .flex()
        .flex_col()
        .flex_none()
        .gap_2()
        .child(wave)
        .child(ruler)
        .child(row.child(div().flex_1()).child(div().max_w_full().text_color(theme::dim()).children(loudness.map(|words| {
            // What to do about it stands on the same page.
            let louder = entry.loudness.is_some_and(|l| l > -60.0 && l < -20.0 && app.export_target().loudness().0 > l + 2.0);
            if louder { format!("{words}. Save a copy makes it louder.") } else { words }
        }))))
}

/// How fast a recording can play, with the pitch it was spoken at.
const SPEEDS: [f64; 4] = [1.0, 1.25, 1.5, 2.0];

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

/// What is known about a recording, for the column beside it.
fn about(entry: &RecordingEntry, cx: &mut Context<MicApp>) -> Div {
    let fact = |name: &'static str, value: String, why: Option<String>| {
        div()
            .flex()
            .flex_col()
            .child(div().text_size(px(13.5)).text_color(theme::dim()).child(name))
            .child(title(value, 19.))
            .children(why.map(|why| note(why).text_size(px(13.5)).line_height(px(18.))))
    };
    let files = match entry.track_files.len() {
        0 => "One, with everything in it".into(),
        n => format!("{}, one for each channel too", n + 1),
    };
    let levelled = entry.levelled_db.filter(|db| db.abs() >= 0.5).map(|db| {
        format!("{} by {:.0} dB after you stopped, so it is not too quiet or too loud.", if db > 0.0 { "Raised" } else { "Lowered" }, db.abs())
    });
    let started = format!("{}, {}", when::day(entry.created_unix), when::clock(entry.created_unix));
    panel()
        .gap_4()
        .child(title("About this recording", 22.))
        .child(fact("Recorded", started, None))
        .children(entry.loudness.map(|l| fact("Loudness", if l < -60.0 { "Silent".into() } else { format!("{l:.0} LUFS") }, levelled)))
        .child(fact("Files", files, None))
        .child(fact("Quality", format!("{:.0} kHz, 24 bit", f64::from(entry.sample_rate) / 1000.0), None))
        .when(entry.voice_file.is_some(), |s| {
            s.child(div().flex_none().h(px(1.)).bg(theme::line())).child(
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap_2()
                    .child(note("Your plain voice is kept too, so you can hear this recording with another sound."))
                    .child(button("try-sound", Some("audio-lines"), "Try another sound", Look::Quiet, cx, |app, _, cx| {
                        app.open_page(Page::Voice, cx)
                    })),
            )
        })
}

/// Speech at a comfortable level for sharing, using the service's existing custom export.
const SPEECH: ExportPreset = ExportPreset::Custom { target_lufs: -16., true_peak_db: -1. };

impl MicApp {
    pub(crate) fn export_target(&self) -> ExportPreset {
        if !self.reading.export_chosen && self.recording().is_some_and(|entry| is_call(self, entry)) {
            SPEECH
        } else {
            self.export_preset
        }
    }
}

/// Save a copy at the loudness a service expects. `strip` puts everything beside each other.
fn share(app: &MicApp, entry: &RecordingEntry, strip: bool, cx: &mut Context<MicApp>) -> Div {
    let from_call = is_call(app, entry);
    let colleague = from_call && !app.reading.export_chosen;
    let (loudness, peak) = app.export_target().loudness();
    let custom = ExportPreset::Custom {
        target_lufs: loudness,
        true_peak_db: peak,
    };
    let is_custom = !colleague && matches!(app.export_preset, ExportPreset::Custom { .. });
    let presets: Vec<ExportPreset> = ExportPreset::BUILTIN.into_iter().chain([custom]).collect();
    let formats = [ExportFormat::Mp3 { kbps: 320 }, ExportFormat::Flac, ExportFormat::Wav16, ExportFormat::Wav24];
    let mut for_items: Vec<_> = presets.iter().map(|p| (service(*p).into(), !colleague && *p == app.export_preset)).collect();
    if from_call {
        for_items.push(("A colleague".into(), colleague));
    }
    let as_items = formats.iter().map(|f| (file_kind(*f).into(), *f == app.export_format)).collect();
    let skin = on_rack(theme::compressor());
    let field = |name: &'static str| div().flex().flex_col().gap_1().child(div().text_size(px(13.5)).text_color(theme::dim()).child(name));
    let length = duration(crate::transcript_view::left_over(app.reading.cuts(), entry.duration_secs));
    let target = if colleague { "A colleague" } else { service(app.export_preset) };
    let goes = field("Prepare for")
        .child(menu(app, "export-for", target, for_items, cx, move |app, i, cx| {
            app.reading.export_chosen = i < presets.len();
            if let Some(preset) = presets.get(i) {
                app.export_preset = *preset;
            }
            cx.notify();
        }))
        .child(
            note(if colleague {
                format!("As loud as other speech online ({loudness:.0} LUFS). Saves locally.")
            } else if ExportPreset::BUILTIN.contains(&app.export_preset) {
                format!("Set to {loudness:.0} LUFS, the loudness it wants.")
            } else {
                format!("Set to {loudness:.0} LUFS, the loudness you chose.")
            })
            .text_size(px(13.5)),
        );
    let kind = field("Kind of file").child(menu(app, "export-as", file_kind(app.export_format), as_items, cx, move |app, i, cx| {
        app.export_format = formats[i];
        cx.notify();
    }));
    let long = field("Length").child(title(length, 21.)).when(!app.reading.cuts().is_empty(), |s| {
        s.child(note("Without the parts you left out of the text.").text_size(px(13.5)))
    });
    let dials = is_custom.then(|| {
        div()
            .flex()
            .gap_3()
            .child(dial(Control::ExportLoudness, Some(loudness), 64., skin, cx))
            .child(dial(Control::ExportPeak, Some(peak), 64., skin, cx))
    });
    let compact = !strip && followup_view::any(app);
    let details = !compact || app.reading.export_open;
    let page = panel().gap_4().when(compact, |s| s.gap_2().p_3()).child(
        div().flex().justify_between().items_center().child(title("Save a copy to share", 22.))
            .when(compact, |s| s.child(button("share-details", None, if details { "Less" } else { "Details" }, Look::Quiet, cx, |app, _, cx| {
                app.reading.export_open = !app.reading.export_open;
                cx.notify();
            }))),
    );
    let page = if strip {
        page.child(
            div()
                .flex()
                .items_start()
                .flex_wrap()
                .gap_4()
                .child(goes.flex_1().min_w(px(150.)))
                .children(dials)
                .child(kind.flex_1().min_w(px(210.)))
                .child(long.flex_none().min_w(px(90.))),
        )
    } else if !details {
        page
    } else {
        page.child(goes).children(dials).child(kind).child(long)
    };
    page
        .child(div().flex().items_center().gap_2()
            .when(!details, |s| s.child(div().flex_1().min_w_0().text_size(px(14.)).child(format!("{target}, {}", file_kind(app.export_format)))))
            .when(strip, |s| s.justify_end())
            .child(if app.copies.audio.get(&entry.dir).is_some_and(|job| job.saving()) {
                blocked("export", "Saving", "This takes a few seconds").into_any_element()
            } else if !app.library_supported() {
                blocked("export", "Save a copy", "Reconnect to the updated service before saving a copy").into_any_element()
            } else if !app.copy_ready() {
                blocked("export", "Save a copy", "Wait for the transcript and edits to load").into_any_element()
            } else {
                button("export", Some("upload"), "Save a copy", Look::Lit(theme::compressor()), cx, |app, _, cx| app.export(cx))
                    .min_h(px(38.))
                    .when(strip, |s| s.px_5())
                    .into_any_element()
            }))
        .children(app.copies.audio.get(&entry.dir).and_then(|job| job.result()).map(transcript_view::result_line))
}

/// Every recording, by day, with a way to find one.
/// How the talk in it begins.
pub fn opening(transcript: &Transcript) -> Option<String> {
    let words = transcript.said.iter().map(Said::text).find(|text| !text.trim().is_empty())?;
    Some(words.trim().chars().take(120).collect())
}

/// The list shows as many recordings with their first words. Older ones only have a name.
const OPENINGS: usize = 60;

impl MicApp {
    fn can_trash(&self, dir: &PathBuf) -> bool {
        self.library_supported() && self.recordings_loaded && self.state.moving_to_trash.is_none()
            && self.state.recorder.dir.as_ref() != Some(dir) && self.selected_recording.as_ref() == Some(dir)
    }

    pub(crate) fn refresh_library(&mut self, cx: &mut Context<Self>) {
        self.recordings_error = None;
        self.confirm = None;
        self.send(Request::ListRecordings);
        cx.notify();
    }

    /// Reads how the newest recordings begin, away from the window's own thread.
    pub(crate) fn read_openings(&mut self, cx: &mut Context<Self>) {
        let missing = self.recordings.iter().take(OPENINGS).map(|r| r.dir.clone()).filter(|dir| !self.openings.contains_key(dir));
        let missing: Vec<_> = missing.collect();
        if missing.is_empty() {
            return;
        }
        let read = cx.background_executor().spawn(async move {
            let one = |dir: PathBuf| {
                let text = std::fs::read(dir.join("transcript.json")).ok()?;
                let transcript = serde_json::from_slice(&text).ok()?;
                Some((dir, opening(&transcript)?, crate::followup_view::open_ones(&transcript)))
            };
            missing.into_iter().filter_map(one).collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let read = read.await;
            let _ = this.update(cx, |app, cx| {
                for (dir, words, open) in read {
                    if !app.recordings.iter().any(|entry| entry.dir == dir) {
                        continue;
                    }
                    app.openings.insert(dir.clone(), words);
                    app.to_do.insert(dir, open);
                }
                cx.notify();
            });
        })
        .detach();
    }
}

fn shelf(app: &MicApp, small: bool, window: &Window, cx: &mut Context<MicApp>) -> Div {
    let wanted = app.library_search.trim().to_lowercase();
    let fits = |entry: &RecordingEntry| {
        of_kind(app, entry) && (wanted.is_empty() || entry.name.to_lowercase().contains(&wanted)
            || entry.markers.iter().any(|m| m.label.to_lowercase().contains(&wanted)))
    };
    let found: Vec<(usize, &RecordingEntry)> = app.recordings.iter().enumerate().filter(|(_, r)| fits(r)).collect();
    let kinds = [(Kind::All, "All".into()), (Kind::Yours, "Yours".into()), (Kind::Calls, "Calls".into())];
    let roomy = page::tall(window);
    let mut list = div().flex().flex_col().gap(px(if roomy { 8. } else { 4. }));
    let mut day = String::new();
    for (i, entry) in &found {
        let i = *i;
        let this = when::day(entry.created_unix);
        if this != day {
            list = list.child(
                div().px_2().pt_2().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).text_color(theme::dim()).child(this.clone()),
            );
            day = this;
        }
        let open = app.selected_recording.as_ref() == Some(&entry.dir) && !(app.page == Page::Voice && app.lab.live);
        let dir = entry.dir.clone();
        let soft = if open { theme::ink() } else { theme::dim() };
        list = list.child(
            div()
                .id(("recording", i))
                .debug_selector(move || format!("recording-{i}"))
                .role(Role::ListItem)
                .tab_index(0)
                .flex()
                .flex_col()
                .flex_none()
                .gap_1()
                .px_2()
                .py(px(6.))
                .rounded_md()
                .cursor_pointer()
                .when(open, |s| s.bg(theme::cream()).text_color(theme::ink()))
                .when(!open, |s| s.hover(|s| s.bg(theme::raised())))
                .focus_visible(|s| s.border_2().border_color(theme::text()))
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.select_recording(Some(dir.clone()), cx);
                    if app.lab.live {
                        app.go_live(false, cx);
                    }
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .when(is_call(app, entry), |s| s.child(icon("phone", 14., soft)))
                        .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).child(entry.name.clone()))
                        .child(div().text_size(px(13.)).text_color(soft).child(format!("{}, {}", when::clock(entry.created_unix), duration(entry.duration_secs)))),
                )
                .when(!wanted.is_empty(), |s| {
                    s.children(entry.markers.iter().filter(|m| m.label.to_lowercase().contains(&wanted)).map(|m| {
                        div().w_full().truncate().text_size(px(13.5)).text_color(soft)
                            .child(format!("{}  {}", duration(m.time_secs), m.label))
                    }))
                })
                .children(app.openings.get(&entry.dir).filter(|_| !small).map(|words| {
                    div().w_full().truncate().text_size(px(13.5)).line_height(px(18.)).text_color(soft).child(words.clone())
                }))
                // The first words tell one recording from the next. The wave stands in where there is no text.
                .when(small || !app.openings.contains_key(&entry.dir), |s| {
                    s.child(div().w_full().h(px(22.)).child(waveform(entry.peaks.clone(), None, soft, vec![], vec![])))
                }),
        );
    }
    let some = app.recordings.len() > 1;
    let said = said_view::render(app, !found.is_empty(), cx);
    panel()
        .debug_selector(|| "recordings-panel".into())
        .when(some, |s| {
            s.child(
                div()
                    .flex()
                    .flex_none()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(title("Recordings", 22.))
                    .child(choices("library-kind", kinds, &app.library_kind, theme::cream(), cx, |app, to, cx| {
                        app.library_kind = to;
                        app.ask_said();
                        cx.notify();
                    })),
            )
            .child(app.text_field("library-search", InputField::Library, "Name, marker or words", if small { px(260.) } else { px(308.) }, window, cx))
        })
        .when(!some, |s| s.child(title("Recordings", 22.)))
        .child(match found.len() {
            0 if app.recordings.is_empty() => note("Each recording is listed here."),
            0 if said.is_some() => div().hidden(),
            0 => note("Nothing fits this search."),
            _ => list,
        })
        .children(said)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ruler_has_few_numbers() {
        for length in [0.5, 7.0, 61.0, 648.0, 3700.0, 40_000.0] {
            let count = length / step(length);
            assert!((0.4..=9.0).contains(&count) || length < 1.0, "{count} numbers in {length} s");
        }
    }
}
