//! The Voice page: a recording of the voice as a landscape, the studio sound to try on it, and what it
//! says about the voice.
use crate::{
    bar::Scrolls,
    app::MicApp,
    controls::{
        Control, DIAL_WIDTH, Look, blocked, button, choices, dial_in, duration, icon, lamp, menu, note, on_plate,
        panel, plate, tip, title,
    },
    lab::{Land, Origin, presets},
    page::{self, Width},
    recordings_view,
    studio_view::Module,
    theme, tune_view,
};
use gpui::{
    AnyElement, App, Bounds, Context, Div, FontWeight, Hsla, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Role,
    SharedString, TextAlign, TextRun, Toggled, Window, canvas, div, fill, font, point, prelude::*, px, relative, size,
};
use std::{cell::Cell, rc::Rc};
use xdm100_core::{
    ipc::Request,
    mixer::Tracks,
    studio::{EQ_FREQ, SPECTRUM, spectrum_freq},
    study::{ENOUGH, PART, Study, Through},
    words::{Model, Who},
};

const TALL: f32 = 470.0;
const TALL_LIVE: f32 = 640.0;

fn before() -> Hsla {
    theme::amber()
}

fn after() -> Hsla {
    theme::paint(7)
}

pub fn render(app: &MicApp, window: &Window, cx: &mut Context<MicApp>) -> Div {
    let study = app.lab.study.as_deref().filter(|s| s.error.is_none() && !app.lab.live);
    let records = app.state.recorder.recording;
    let width = Width::of(window);
    // What it looks like, the dials, and what was measured. Without room for all three the last two take turns, so that
    // the landscape stays in sight while a dial is turned.
    let turns = !page::tall(window);
    let under = study.map(|study| {
        let measured = |cx: &mut Context<MicApp>| readings(app, study, if crate::header::huge(window) { 460. } else if turns || width == Width::Small { 340. } else { 420. }, cx);
        let stack = page::stack().gap(px(if turns { 12. } else { 16. }));
        if !turns {
            let huge = crate::header::huge(window);
            return stack.child(sounds(app, width == Width::Small, huge, if huge { 92. } else if width == Width::Large { 84. } else { 64. }, cx)).child(measured(cx));
        }
        let whose_voice = if study.speaker == Some(Who::Them) { "About their voice" } else { "About your voice" };
        // What was found stands on it, so that nobody has to guess what is behind it.
        let measured_voice = match study.portrait.pitch {
            Some([_, middle, _]) if width != Width::Small => format!("{whose_voice}: {}", kind_of_pitch(middle)),
            _ => whose_voice.to_owned(),
        };
        let parts = [(false, "Studio sound".into()), (true, measured_voice.into())];
        let tabs = choices("lab-part", parts, &app.lab.about, theme::cream(), cx, |app, about, cx| {
            app.lab.about = about;
            cx.notify();
        });
        let row = div().flex().flex_wrap().items_center().justify_between().gap_3().child(tabs);
        if app.lab.about {
            return stack.child(row).child(measured(cx));
        }
        stack.child(row.child(whose(app, false, cx))).child(sounds(app, width == Width::Small, false, 58., cx))
    });
    let (source, sides) = switches(app, window, cx);
    // One row for all switches where it is wide enough for them.
    // With something to play, the two sounds stand beside Play: they are switched while it plays.
    let (between, bar, sides) = match width {
        Width::Large if study.is_some() => (vec![source], None, Some(sides)),
        Width::Large => (vec![source, sides], None, None),
        _ => (vec![], Some((source, sides)), None),
    };
    let lab = page::stack()
        .gap(px(16.))
        .child(recordings_view::head(app, app.recording().filter(|_| !app.lab.live), between, window, cx))
        // Over the picture and not in it, where they would cover the pitch.
        .children(bar.map(|(source, sides)| div().flex().flex_wrap().flex_none().items_center().justify_between().gap_3().child(source).child(sides)))
        .child(stage(app, window, cx))
        .when(records, |s| s.child(script(app, cx)))
        .when(app.lab.live && !records, |s| s.child(invite(app, cx)))
        .children(study.map(|study| transport(app, study, sides, cx)))
        .children(under);
    if width == Width::Small {
        return lab;
    }
    page::columns()
        .child(recordings_view::library_column(app, window, cx))
        .child(page::column("voice-main", None).child(page::filled(lab)).scrolls("voice-main"))
}

/// Seconds between two words that start a new phrase under the landscape.
const PAUSE: f32 = 0.3;
/// On a low window the landscape takes at most this part of it, so that Play and the dials under it stay in sight.
const SHARE: f32 = 0.42;
/// Less on a laptop with a recording, so that the dials and the first measurements are in sight too.
const SHARE_LOW: f32 = 0.33;
const SHARE_LOWEST: f32 = 0.25;

/// On half of a large monitor, where the dials and the measurements stand under it in one narrow column.
const HALF: f32 = 360.;

fn stage_height(live: bool, half: bool, window: f32) -> f32 {
    if half && !live {
        return HALF;
    }
    let share = if live || window > 1300. { SHARE } else if window > 900. { SHARE_LOW } else { SHARE_LOWEST };
    (if live { TALL_LIVE } else { TALL }).min((window * share).max(196.))
}

/// The landscape of the recording that is open in the Library, for a page with room for it. A click plays from there.
pub fn on_library(app: &MicApp, _: &Window, cx: &mut Context<MicApp>) -> Option<Div> {
    if app.misses_landscape() {
        // A page cannot ask for anything while it is drawn.
        let this = cx.entity().downgrade();
        cx.defer(move |cx| {
            let _ = this.update(cx, |app, cx| app.look_from_library(cx));
        });
    }
    let lab = &app.lab;
    // One that cannot be shown leaves the page as it was.
    if lab.study.as_ref().is_some_and(|s| s.error.is_some()) {
        return None;
    }
    let shown = lab.part().map(|part| part.map(duration)).map(|[from, to]| format!("{from} to {to}, the part marked in the wave. Click to play from there, drag to turn it."));
    let row = div().flex().flex_none().items_center().gap_4()
        .child(title(if lab.speaker == Some(Who::Them) { "Their voice" } else { "The voice" }, 21.))
        .child(note(shown.unwrap_or_else(|| "Looking at the recording".into())).flex_1().min_w_0())
        .children(lab.speaker.map(|speaker| {
            let sides = [(Who::You, "You".into()), (Who::Them, "Them".into())];
            choices("lab-speaker", sides, &speaker, theme::cream(), cx, |app, who, cx| app.study_speaker(who, cx))
        }));
    Some(page::filled(div().flex().flex_col()).gap_3().child(row).child(page::filled(land(app, cx)).min_h(px(240.))))
}

/// The landscape. It takes the height the rest of the page leaves.
fn stage(app: &MicApp, window: &Window, cx: &mut Context<MicApp>) -> Div {
    let high = stage_height(app.lab.live && !app.state.recorder.recording, page::tall(window) && Width::of(window) == Width::Middle, f32::from(window.viewport_size().height));
    // In a narrow window more height would only be black above it.
    match Width::of(window) {
        Width::Small => land(app, cx).flex_none().h(px(high.min(330.))),
        _ => page::filled(land(app, cx)).min_h(px(high)),
    }
}

fn land(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    let lab = &app.lab;
    let (land, clock, ground) = (lab.land.clone(), app.clock(), [0.070, 0.063, 0.058]);
    let there = lab.live || lab.study.as_ref().is_some_and(|s| s.error.is_none());
    let words = if lab.live { vec![] } else { words(app) };
    let others = if lab.live { None } else { others(app) };
    let hover = lab.hover.filter(|_| there);
    let live = lab.live;
    let secs = lab.study.as_ref().map_or(PART, |s| s.secs);
    let from = lab.study.as_ref().map_or(0.0, |s| s.from);
    let picture = canvas(|_, _, _| (), move |area, (), window, cx| {
        let mut land = land.borrow_mut();
        land.paint(area, clock, ground, window);
        if there {
            paint_words(&land, &words, others.as_ref(), live, [from, secs], window, cx);
        }
        if let Some([x, y]) = hover.and_then(|at| land.surface(at)) {
            let centre = area.origin + point(px(x), px(y));
            let dot = Bounds::centered_at(centre, size(px(9.), px(9.)));
            window.paint_quad(fill(dot, theme::text()).corner_radii(px(5.)));
        }
    });
    div()
        .relative()
        .rounded_lg()
        .overflow_hidden()
        .bg(theme::well())
        .child(
            div()
                .id("land")
                .debug_selector(|| "land".into())
                .role(Role::Image)
                .aria_label("The voice as a landscape. Time runs to the right, low notes are at the back and loud is high.")
                .absolute()
                .inset_0()
                .when(there, |s| {
                    s.cursor_pointer()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|app, e: &MouseDownEvent, _, _| app.press_land(e.position)),
                        )
                        .on_mouse_move(cx.listener(|app, e: &MouseMoveEvent, _, cx| {
                            app.move_over_land(e.position, e.dragging(), cx);
                        }))
                        .on_mouse_up(
                            MouseButton::Left,
                            cx.listener(|app, e: &MouseUpEvent, _, cx| {
                                app.release_land(e.position, e.click_count, cx);
                            }),
                        )
                        .on_hover(cx.listener(|app, over: &bool, _, cx| {
                            if !over {
                                app.lab.hover = None;
                                cx.notify();
                            }
                        }))
                })
                .child(picture.size_full()),
        )
        .children(hover.map(|at| {
            div().absolute().top(px(14.)).left(px(18.)).max_w(px(400.)).child(place(app, at))
        }))
        .when(!there, |s| s.child(empty(app, cx)))
}

/// What is looked at, and which of the two sounds is seen and heard.
fn switches(app: &MicApp, window: &Window, cx: &mut Context<MicApp>) -> (Div, Div) {
    let lab = &app.lab;
    let sources = [(true, "Live".into()), (false, "A recording".into())];
    let names: Vec<(SharedString, bool)> = app
        .recordings
        .iter()
        .map(|r| (format!("{}, {}", r.name, duration(r.duration_secs)).into(), Some(&r.dir) == lab.dir.as_ref()))
        .collect();
    let left = div()
        .flex()
        .items_center()
        .gap_3()
        .child(choices("lab-source", sources, &lab.live, theme::cream(), cx, |app, live, cx| app.go_live(live, cx)))
        // The list of recordings stands beside the page in every window but a small one.
        .when(!lab.live && !names.is_empty() && Width::of(window) == Width::Small, |s| {
            let shown = app.recording().map_or("Choose a recording".into(), |r| r.name.clone());
            s.child(menu(app, "lab-recording", shown, names, cx, |app, i, cx| {
                let dir = app.recordings.get(i).map(|r| r.dir.clone());
                app.select_recording(dir, cx);
            }))
        })
        // A call has a track for each side. Its words, its sound and what is measured are always of one of them.
        .when_some(lab.speaker.filter(|_| !lab.live), |s, speaker| {
            let sides = [(Who::You, "You".into()), (Who::Them, "Them".into())];
            s.child(choices("lab-speaker", sides, &speaker, theme::cream(), cx, |app, who, cx| app.study_speaker(who, cx)))
        });
    let which = div()
        .flex()
        .gap(px(3.))
        .p(px(3.))
        .rounded_lg()
        .bg(theme::well())
        .child(side("lab-before", if lab.live { "The mic" } else { "As recorded" }, !lab.processed, before(), false, cx))
        .child(side("lab-after", "With studio sound", lab.processed, after(), true, cx));
    (left, which)
}

/// Whose sound the dials stand on, and the way to give it to everyone.
fn whose(app: &MicApp, dark: bool, cx: &mut Context<MicApp>) -> Div {
    let words = |words: String| div().min_w_0().text_size(px(14.5)).child(words);
    let row = div().flex().min_w_0().items_center().gap_3();
    if app.lab.studio == app.studio {
        let text = if app.lab.processed {
            "Your microphone has this sound now."
        } else {
            "Hearing As recorded. Turn a dial or pick a sound to try studio sound."
        };
        // It stands there from the start, so that nobody wonders whether a dial changes the microphone.
        let apply = blocked("use-try", "Apply to microphone", "This is the sound of your microphone already. Change something first.");
        // Half strength on the light sheet is too little to read.
        let apply = if dark { apply.opacity(1.).bg(gpui::transparent_black()).border_color(theme::ink().opacity(0.35)).text_color(theme::ink().opacity(0.72)) } else { apply };
        return row.child(words(text.into())).child(apply);
    }
    let name = match &app.lab.origin {
        Origin::Mine | Origin::Own => "your changed sound".to_owned(),
        Origin::Fitted => "the sound fitted to this voice".to_owned(),
        Origin::Preset(name) => format!("\"{name}\""),
    };
    let look = if dark { Look::InkChosen } else { Look::Lit(theme::amber()) };
    row.child(words(format!("Preview only: you hear {name}, others hear \"{}\".", app.sound_name().0))).child(
        button("use-try", Some("check"), "Apply to microphone", look, cx, |app, _, cx| app.use_try(cx))
            .tooltip(tip("Every app that uses the mic hears it from then on.")),
    )
}

/// One of the two sounds, large enough to hit without looking.
fn side(id: &'static str, name: &'static str, on: bool, colour: Hsla, processed: bool, cx: &mut Context<MicApp>) -> impl IntoElement {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .role(Role::RadioButton)
        .aria_label(name)
        .aria_toggled(if on { Toggled::True } else { Toggled::False })
        .tab_index(0)
        .flex()
        .items_center()
        .h(px(40.))
        .px_4()
        .rounded_md()
        .cursor_pointer()
        .bg(if on { colour } else { gpui::transparent_black() })
        .text_color(if on { theme::ink() } else { theme::text() })
        .when(!on, |s| s.hover(|s| s.bg(theme::raised())))
        .focus_visible(|s| s.border_2().border_color(theme::text()))
        .on_click(cx.listener(move |app, _, _, cx| app.show_processed(processed, cx)))
        .child(title(name, 19.))
}

/// What to do when there is nothing to see.
fn empty(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    let error = app.lab.study.as_ref().and_then(|s| s.error.clone());
    let there = app.connected && app.state.mic.is_some();
    let (head, about) = match error {
        Some(error) => ("This recording cannot be shown", error),
        None if app.lab.dir.is_some() => ("Looking at the recording", "This takes a moment.".into()),
        None => (
            "See your voice",
            "Record yourself for about 20 seconds. Your words become a landscape that you can listen to with \
             other settings, and the page tells you what your voice is like."
                .into(),
        ),
    };
    div()
        .absolute()
        .inset_0()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap_3()
        .child(title(head, 34.))
        .child(note(about).max_w(px(520.)).text_align(TextAlign::Center))
        .when(app.lab.dir.is_none(), |s| s.child(sample(there, cx)))
}

fn sample(there: bool, cx: &mut Context<MicApp>) -> impl IntoElement {
    if !there {
        return blocked("lab-record", "Record a sample", "The mic is not connected");
    }
    button("lab-record", Some("circle"), "Record a sample", Look::Quiet, cx, |app, _, cx| {
        app.play_taste(false, cx);
        app.go_live(true, cx);
        app.start_recording(Tracks::Stereo, Some("Voice sample".into()));
    })
    .tooltip(tip("Shows a text to read aloud. Stop when you are done, and it opens here."))
}

/// Under the live voice: what a recording adds.
fn invite(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    let there = app.connected && app.state.mic.is_some();
    panel().p_5().child(
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_5()
            .child(
                div().flex_1().min_w(px(360.)).flex().flex_col().gap_1().child(title("Get to know your voice", 26.)).child(note(
                    "Record yourself for about 20 seconds. You can then listen to it with other settings, on a call \
                     or through a colleague's laptop, and read what your voice is like.",
                )),
            )
            .child(sample(there, cx)),
    )
}

/// A text to read while the landscape grows.
fn script(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    let secs = app.state.recorder.elapsed_secs;
    panel()
        .p_6()
        .child(
            div()
                .flex()
                .items_center()
                .gap_4()
                .child(lamp(true, theme::red(), 16.))
                .child(title(format!("Recording {}", duration(secs)), 28.).flex_1())
                .child(button("lab-stop", Some("square"), "Stop and look at it", Look::Lit(theme::red()), cx, |app, _, cx| {
                    if app.stop_recording() {
                        app.go_live(false, cx);
                    }
                })),
        )
        .child(note("Read this aloud the way you talk on calls, or say anything you like for 20 seconds."))
        .child(div().max_w(px(860.)).text_size(px(24.)).line_height(px(37.)).child(tune_view::TEXT))
}

/// What the ear hears at this place.
fn part_of_voice(freq: f64) -> &'static str {
    match freq {
        f if f < 70.0 => "Below every voice: rumble",
        f if f < 170.0 => "The chest of a voice",
        f if f < 350.0 => "Warmth, and mud when there is too much",
        f if f < 900.0 => "The body of vowels",
        f if f < 2000.0 => "What tells vowels apart",
        f if f < 4500.0 => "Clarity, the edges of words",
        f if f < 9500.0 => "S, F and SH sounds",
        _ => "Breath and air",
    }
}

fn hertz(freq: f64) -> String {
    if freq < 1000.0 { format!("{:.0} Hz", (freq / 5.0).round() * 5.0) } else { format!("{:.1} kHz", freq / 1000.0) }
}

/// The words beside the dot under the mouse.
fn place(app: &MicApp, [time, note]: [f32; 2]) -> Div {
    let point = (note * (SPECTRUM - 1) as f32).round() as usize;
    let freq = spectrum_freq(point);
    let study = app.lab.study.as_ref().filter(|_| !app.lab.live);
    let when = study.map(|s| format!("{:.1} s, ", s.from + f64::from(time) * s.secs)).unwrap_or_default();
    let change = study.and_then(|s| {
        let at = (time * (s.rows() - 1) as f32).round() as usize * SPECTRUM + point;
        let (a, b) = (f32::from(*s.before.get(at)?) / 2.55 - 100.0, f32::from(*s.after.get(at)?) / 2.55 - 100.0);
        // Silence that gets more silent is nothing to talk about.
        if a.max(b) < -75.0 {
            return Some("Silence here".to_owned());
        }
        Some(match (b - a).round() as i32 {
            0 => "The same with studio sound".to_owned(),
            d if d > 0 => format!("{d} dB louder with studio sound"),
            d => format!("{} dB quieter with studio sound", -d),
        })
    });
    div()
        .child(title(format!("{when}{}", hertz(freq)), 22.))
        .child(div().text_size(px(15.)).child(part_of_voice(freq)))
        .children(change.map(|c| div().text_size(px(15.)).text_color(theme::dim()).child(c)))
}

/// Seconds without a word of the side that is heard, before the picture says who talks there.
const QUIET: f32 = 2.0;

/// What to call the other side of a call, and when it says something in the part on screen.
type Others = (SharedString, Vec<[f32; 2]>);

fn others(app: &MicApp) -> Option<Others> {
    let (study, transcript) = (app.lab.study.as_ref()?, app.reading.transcript.as_ref()?);
    let heard = study.speaker?;
    let told = if heard == Who::You { "They talk" } else { "You talk" };
    let said = transcript.said.iter().filter(|said| said.who.is_some_and(|who| who != heard)).flat_map(|said| &said.words);
    Some((told.into(), said.map(|w| [(w.start - study.from) as f32, (w.end - study.from) as f32]).collect()))
}

/// The words said in the part on screen: text, start and end in seconds of the part.
fn words(app: &MicApp) -> Vec<(SharedString, f32, f32)> {
    let (Some(study), Some(transcript)) = (&app.lab.study, &app.reading.transcript) else { return vec![] };
    let end = study.from + study.secs;
    transcript
        .said
        .iter()
        // Words of the side that is heard, and all of them where the recording has one track.
        .filter(|said| study.speaker.is_none() || said.who == study.speaker)
        .flat_map(|said| &said.words)
        .filter(|w| w.end > study.from && w.start < end)
        .map(|w| {
            let at = |t: f64| (t - study.from).clamp(0.0, study.secs) as f32;
            (w.text.trim().to_owned().into(), at(w.start), at(w.end))
        })
        .collect()
}

pub fn paint_text(text: SharedString, points: f32, colour: Hsla, at: [f32; 2], window: &mut Window, cx: &mut App) {
    let run = TextRun {
        len: text.len(),
        font: font(theme::LABEL).bold(),
        color: colour,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window.text_system().shape_line(text, px(points), &[run], None);
    let _ = line.paint(point(px(at[0]), px(at[1])), px(points * 1.2), TextAlign::Left, None, window, cx);
}

pub fn text_width(text: &SharedString, points: f32, window: &Window) -> f32 {
    let run = TextRun {
        len: text.len(),
        font: font(theme::LABEL).bold(),
        color: theme::text(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    f32::from(window.text_system().shape_line(text.clone(), px(points), &[run], None).width)
}

/// What the edges of a live land mean.
/// `part`: the pitches to mark on the scale beside the newest sound, with their colour.
pub fn paint_edges(land: &Land, part: Option<(Hsla, [f64; 2])>, window: &mut Window, cx: &mut App) {
    if let (Some((colour, part)), Some(camera)) = (part, land.camera) {
        let ends = part.map(|freq| camera.point(1.0, (EQ_FREQ.position(freq) as f32).clamp(0.0, 1.0), 0.0));
        let clear = scale_left(land, camera) - 9.0;
        let across = ends.map(|[_, y]| land.area.origin + point(px(clear), px(y)));
        crate::history::stroke(&across, 5.0, colour, window);
        for [x, y] in ends {
            let line = Bounds::new(land.area.origin + point(px(x + 4.0), px(y)), size(px((clear - x - 4.0).max(0.0)), px(1.)));
            window.paint_quad(fill(line, colour.opacity(0.8)));
        }
    }
    paint_words(land, &[], None, true, [0.0, 1.0], window, cx);
}

/// Where the names of the pitches start, from the left of the picture: clear of the hills in front.
fn scale_left(land: &Land, camera: crate::landscape::Camera) -> f32 {
    let front = camera.point(1.0, 0.97, 0.0)[0].max(camera.point(1.0, 0.0, 0.0)[0]);
    (front + 14.0).min(f32::from(land.area.size.width) - 92.0)
}

/// Where words begin that want their middles at these places, given as `(middle, width)`, inside `room`. Nothing when
/// they do not fit beside each other.
fn spread(words: &[(f32, f32)], gap: f32, room: [f32; 2]) -> Option<Vec<f32>> {
    let mut places = vec![];
    let mut free = room[0];
    for (middle, wide) in words {
        let x = (middle - wide / 2.0).max(free);
        places.push(x);
        free = x + wide + gap;
    }
    let mut end = room[1];
    for (x, (_, wide)) in places.iter_mut().zip(words).rev() {
        *x = x.min(end - wide);
        end = *x - gap;
    }
    places.first().is_some_and(|x| *x >= room[0] - 0.5).then_some(places)
}

/// Break at the last whole word that fits, keeping both rows inside this speaker's time.
pub(crate) fn wrap_at(widths: &[f32], gap: f32, room: f32) -> Option<usize> {
    let mut used = 0.;
    let mut split = None;
    for (i, width) in widths.iter().enumerate() {
        if *width > room {
            return None;
        }
        if used + width > room {
            if split.is_some() {
                return None;
            }
            split = Some(i);
            used = 0.;
        }
        used += width + gap;
    }
    Some(split.unwrap_or(widths.len()))
}

/// Words along the front edge, and what the edges mean.
fn paint_words(land: &Land, words: &[(SharedString, f32, f32)], others: Option<&Others>, live: bool, [from, secs]: [f64; 2], window: &mut Window, cx: &mut App) {
    let Some(camera) = land.camera else { return };
    let (left, top) = (f32::from(land.area.left()), f32::from(land.area.top()));
    let on = |time: f32, note: f32, height: f32| {
        let [x, y] = camera.point(time, note, height);
        [x + left, y + top]
    };
    for (freq, name) in [(100.0, "Low, 100 Hz"), (1000.0, "Vowels, 1 kHz"), (7000.0, "S, 7 kHz")] {
        let note = EQ_FREQ.position(freq) as f32;
        // All at one distance, clear of the hills in front, with a line to the edge.
        let [x, y] = on(1.0, note, 0.0);
        let clear = left + scale_left(land, camera);
        let line = Bounds::new(point(px(x + 6.0), px(y)), size(px((clear - x - 12.0).max(0.0)), px(1.)));
        window.paint_quad(fill(line, theme::text().opacity(0.22)));
        paint_text(name.into(), 14.5, theme::dim(), [clear, y - 9.0], window, cx);
    }
    {
        // How loud a height is, over the corner at the back. On the other side than the pitches, so that nobody reads
        // the two as one scale.
        let mut under = f32::MAX;
        for db in [-50.0, -35.0, -20.0] {
            let [x, y] = on(0.0, 0.0, crate::landscape::rise(db));
            // The heading of a live picture stands in this corner, and the pitch of a recording has its own name.
            let pitch = on(0.0, 0.0, crate::landscape::MELODY)[1];
            if under - y < 20.0 || (live && y < top + 82.0) || (!live && (pitch - y).abs() < 20.0) {
                continue;
            }
            under = y;
            let text = SharedString::from(format!("{db:.0} dB"));
            // At the very edge, clear of the hills, which come closer to it in front.
            let from = left + 26.0 + text_width(&text, 13.0, window);
            let line = Bounds::new(point(px(from), px(y)), size(px((x - from - 4.0).max(0.0)), px(1.)));
            window.paint_quad(fill(line, theme::text().opacity(0.16)));
            paint_text(text, 13.0, theme::dim(), [left + 18.0, y - 8.0], window, cx);
        }
    }
    if live {
        let [x, y] = on(1.0, 1.0, 0.0);
        let text: SharedString = "Now".into();
        let wide = text_width(&text, 16.0, window);
        paint_text(text, 16.0, theme::text(), [x - wide, y + 5.0], window, cx);
        let [x, y] = on(0.0, 1.0, 0.0);
        paint_text("12 seconds ago".into(), 14.5, theme::dim(), [x, y + 5.0], window, cx);
        for ago in [8.0, 4.0] {
            let [x, y] = on(1.0 - ago / 12.0, 1.0, 0.0);
            paint_text(format!("{ago:.0}").into(), 14.5, theme::dim(), [x - 4.0, y + 5.0], window, cx);
        }
        return;
    }
    {
        // The pitch has a band of its own over the hills, with the notes at its edges.
        let [low, high] = land.pitches;
        let middle = on(0.0, 0.0, crate::landscape::MELODY)[1];
        for (edge, name) in [(crate::landscape::BAND[0], format!("{low:.0} Hz")), (crate::landscape::BAND[1], format!("{high:.0} Hz"))] {
            let ([x, y], [end, low]) = (on(0.0, 0.0, edge), on(1.0, 0.0, edge));
            crate::history::stroke(&[point(px(x), px(y)), point(px(end), px(low))], 1.0, theme::text().opacity(0.20), window);
            if (y - middle).abs() < 17.0 {
                continue;
            }
            let text = SharedString::from(name);
            paint_text(text.clone(), 13.0, theme::dim(), [(x - text_width(&text, 13.0, window) - 10.0).max(left + 10.0), y - 8.0], window, cx);
        }
        let x = on(0.0, 0.0, crate::landscape::MELODY)[0];
        let text = SharedString::from("Pitch");
        paint_text(text.clone(), 14.5, theme::text(), [(x - text_width(&text, 14.5, window) - 10.0).max(left + 10.0), middle - 9.0], window, cx);
    }
    if words.is_empty() {
        for second in (0..=secs as usize).step_by(2) {
            let [x, y] = on(second as f32 / secs as f32, 1.0, 0.0);
            let text = SharedString::from(duration(from + second as f64));
            let wide = text_width(&text, 14.5, window);
            paint_text(text, 14.5, theme::dim(), [x - wide / 2.0, y + 6.0], window, cx);
        }
        return;
    }
    let edge = f32::from(land.area.right()) - 8.0;
    let points = 16.0;
    let gap = 6.0;
    let front = |t: f32| on(t / secs as f32, 1.0, 0.0);
    let colour = |start, end| theme::mix(theme::dim(), gpui::white(), land.lit(start, end));
    // Each word stands under its own sound, or as near to it as its neighbours let it. A phrase without room for all
    // its words on one line wraps under the same section of the landscape.
    let phrases: Vec<_> = words.chunk_by(|a, b| b.1 - a.2 < PAUSE).collect();
    for (i, phrase) in phrases.iter().enumerate() {
        let [x, y] = front(phrase[0].1);
        let x = x.max(left + 8.0);
        let next = phrases.get(i + 1).map(|next| next[0].1);
        let mut end = next.map_or(edge, |next| front(next)[0] - 14.0);
        // A long gap in one side of a call is the other side talking.
        let quiet = phrase[phrase.len() - 1].2;
        if let (Some(next), Some((told, said))) = (next, others) && next - quiet > QUIET && said.iter().any(|[a, b]| *a < next && *b > quiet) {
            let wide = text_width(told, 14.5, window);
            let [middle, low] = front((quiet + next) / 2.0);
            paint_text(told.clone(), 14.5, theme::dim(), [middle - wide / 2.0, low + 5.0], window, cx);
            end = middle - wide / 2.0 - 14.0;
        }
        let wide: Vec<_> = phrase.iter().map(|w| (front((w.1 + w.2) / 2.0)[0], text_width(&w.0, points, window))).collect();
        if let Some(places) = spread(&wide, gap, [x, end]) {
            for ((text, start, end), x) in phrase.iter().zip(places) {
                paint_text(text.clone(), points, colour(*start, *end), [x, y + 4.0], window, cx);
            }
            continue;
        }
        let widths: Vec<_> = wide.iter().map(|(_, w)| *w).collect();
        if let Some(split) = wrap_at(&widths, 4., end - x) {
            let mut at = x;
            for (j, ((word, start, stop), width)) in phrase.iter().zip(widths).enumerate() {
                if j == split {
                    at = x;
                }
                paint_text(word.clone(), points, colour(*start, *stop), [at, y + if j < split { 4. } else { 23. }], window, cx);
                at += width + 4.;
            }
            continue;
        }
        let Some(text) = (1..=phrase.len()).rev().find_map(|count| {
            let said: Vec<_> = phrase[..count].iter().map(|w| w.0.as_ref()).collect();
            let text = SharedString::from(said.join(" ") + if count < phrase.len() { "…" } else { "" });
            (x + text_width(&text, points, window) <= end).then_some(text)
        }) else {
            continue;
        };
        paint_text(text, points, colour(phrase[0].1, phrase[phrase.len() - 1].2), [x, y + 4.0], window, cx);
    }
}

/// Play, the whole recording, and what it is heard through.
fn transport(app: &MicApp, study: &Study, sides: Option<Div>, cx: &mut Context<MicApp>) -> Div {
    let on = app.lab.playing;
    let play = div()
        .id("lab-play")
        .debug_selector(|| "lab-play".into())
        .role(Role::Button)
        .aria_label(if on { "Stop" } else { "Play" })
        .tab_index(0)
        .flex_none()
        .size(px(64.))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(if on { theme::raised() } else { theme::cream() })
        .cursor_pointer()
        .hover(|s| s.opacity(0.88))
        .focus_visible(|s| s.border_2().border_color(theme::text()))
        .on_click(cx.listener(move |app, _, _, cx| app.play_taste(!on, cx)))
        .child(icon(if on { "square" } else { "play" }, 26., if on { theme::text() } else { theme::ink() }));
    let through = [
        (Through::Plain, "As it is".into()),
        (Through::Call, "A call".into()),
        (Through::Laptop, "A colleague's laptop".into()),
        (Through::Phone, "A phone".into()),
    ];
    let about = match app.lab.through {
        _ if on && app.lab.through == Through::Plain => "Switch between the two sounds. Both are equally loud.",
        Through::Plain => "Play, or click the landscape to hear that place. Drag to turn it.",
        Through::Call => "As a call in a browser sends it, to good headphones.",
        Through::Laptop => "A call on small speakers, which have no low notes.",
        Through::Phone => "The narrow band of a telephone, 300 to 3400 Hz.",
    };
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_5()
        .child(play)
        .children(sides.map(Styled::flex_none))
        .when(study.total > study.secs + 1.0, |s| s.child(strip(app, study, cx)))
        .child(
            div()
                .flex_1()
                .min_w(px(446.))
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(title("Hear it through", 18.).flex_none())
                        .child(choices("lab-through", through, &app.lab.through, theme::cream(), cx, |app, through, cx| {
                            app.hear_through(through, cx)
                        })),
                )
                .child(note(about)),
        )
}

/// The whole recording, with the part that is on screen.
fn strip(app: &MicApp, study: &Study, cx: &mut Context<MicApp>) -> impl IntoElement {
    let peaks = app.recording().map(|r| r.peaks.clone()).filter(|p| !p.is_empty()).unwrap_or(vec![0.0; 2]);
    let (total, secs) = (study.total, study.secs);
    let (left, wide) = ((study.from / total) as f32, (secs / total) as f32);
    let area = Rc::new(Cell::new(Bounds::<Pixels>::default()));
    let seen = area.clone();
    let from = duration(study.from);
    let times = div().flex().justify_between().text_size(px(12.5)).line_height(px(15.)).text_color(theme::dim())
        .child(format!("Shown: {from} to {}", duration((study.from + secs).min(total)))).child(duration(total));
    let strip = div()
        .id("lab-strip")
        .debug_selector(|| "lab-strip".into())
        .relative()
        .h(px(50.))
        .p_1p5()
        .rounded_md()
        .bg(theme::well())
        .cursor_pointer()
        .tooltip(tip("The whole recording. Click to look at another part."))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |app, event: &MouseDownEvent, _, cx| {
                let area = area.get();
                let at = f64::from((event.position.x - area.left()) / area.size.width.max(px(1.)));
                app.show_part((at * total - secs / 2.0).clamp(0.0, total - secs), cx);
            }),
        )
        .child(recordings_view::waveform_to(recordings_view::loudest(&peaks), peaks, None, theme::dim(), vec![], vec![], recordings_view::voices(app, total)))
        .child(
            canvas(move |bounds, _, _| seen.set(bounds), move |area, (), window, _| {
                let x = area.left() + area.size.width * left;
                let part = Bounds::new(point(x, area.top()), size((area.size.width * wide).max(px(6.)), area.size.height));
                window.paint_quad(fill(part, theme::cream().opacity(0.22)).corner_radii(px(4.)).border_widths(px(1.5)).border_color(theme::cream()));
            })
            .absolute()
            .inset_0(),
        );
    div().flex().flex_col().flex_1().min_w(px(200.)).gap(px(2.)).child(strip).child(times)
}

/// The studio sound that is tried on the recording.
/// `side` is how wide a dial is. Small ones stand under a row that says whose sound it is, large ones say it here.
fn sounds(app: &MicApp, small: bool, huge: bool, side: f32, cx: &mut Context<MicApp>) -> Div {
    let lab = &app.lab;
    let study = lab.study.as_deref();
    let fitted = study.and_then(|s| s.fitted.clone());
    let presets = presets(app);
    // As recorded, nothing here is heard.
    let skin = on_plate().lit(lab.processed);
    let module = |module: Module| {
        let amount = module.read(&lab.studio);
        (Control::Try(module), if lab.studio.on && amount.on { amount.amount } else { 0.0 })
    };
    let band = |i: usize| (Control::TryBand(i), if lab.studio.on && lab.studio.eq.on { lab.studio.eq.bands[i].gain } else { 0.0 });
    let dials = [module(Module::Clean), module(Module::Deess), band(0), band(1), band(2), band(3), band(4), module(Module::Steady)]
        .map(|(control, value)| dial_in(side.max(DIAL_WIDTH), control, Some(value), side, skin, cx));
    // As recorded, none of them is heard.
    let chosen = |on: bool| if on && lab.processed { Look::InkChosen } else { Look::Ink };
    let mut row = div().flex().flex_wrap().items_center().gap_2().child(
        button("try-mine", None, "What everyone hears now", chosen(lab.origin == Origin::Mine), cx, |app, _, cx| {
            app.try_sound(app.studio.clone(), Origin::Mine, cx)
        }),
    );
    row = match fitted {
        Some(studio) => row.child(
            button("try-fitted", Some("wand"), "Fitted to this voice", chosen(lab.origin == Origin::Fitted), cx, move |app, _, cx| {
                app.try_sound(studio.clone(), Origin::Fitted, cx)
            })
            .tooltip(tip("Worked out from this recording: its tone against usual speech, its S sounds and its noise.")),
        ),
        None => row.child(
            blocked("try-fitted", "Fitted to this voice", format!("Needs {ENOUGH:.0} seconds of speech in the recording"))
                .border_color(theme::ink().opacity(0.35))
                .text_color(theme::ink().opacity(0.72)),
        ),
    };
    for (i, (name, studio)) in presets.into_iter().take(if small { 6 } else { 12 }).enumerate() {
        let origin = Origin::Preset(name.clone());
        let look = chosen(lab.origin == origin);
        row = row.child(button(format!("try-preset-{i}"), None, name, look, cx, move |app, _, cx| {
            app.try_sound(studio.clone(), origin.clone(), cx)
        }));
    }
    let surface = if lab.processed { after() } else { theme::faded(after()) };
    let deck = grouped(dials, small);
    if huge {
        return plate(surface)
            .p(px(20.))
            .flex_row()
            .items_center()
            .gap(px(24.))
            .child(
                div()
                    .flex_none()
                    .w(px(780.))
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(title("Try a studio sound", 26.))
                    .child(whose(app, true, cx))
                    .child(row),
            )
            .child(deck.flex_1().min_w_0());
    }
    plate(surface)
        .p(px(if side > 60. { 20. } else { 16. }))
        .gap(px(if side > 60. { 16. } else { 12. }))
        .when(side > 60., |s| {
            s.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .min_h(px(32.))
                    .gap_4()
                    .child(title("Try a studio sound", 26.).flex_none())
                    .child(whose(app, true, cx)),
            )
        })
        .child(row)
        .child(deck)
}

/// The dials by what they are for. Each takes the room of its dials, so that all of them are equally far apart.
fn grouped(dials: [AnyElement; 8], small: bool) -> Div {
    let mut dials = dials.into_iter();
    let mut group = |name: &'static str, count: usize, of: f32| {
        div()
            .flex_basis(relative(count as f32 / of))
            .flex_shrink_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_1()
            .px_1()
            .pt_1()
            .pb_2()
            .rounded_md()
            .border_1()
            .border_color(theme::ink().opacity(0.3))
            .child(div().px_1().text_size(px(13.5)).font_weight(FontWeight::SEMIBOLD).child(name))
            .child(div().flex().children(dials.by_ref().take(count).map(|d| div().flex_1().min_w_0().flex().justify_center().child(d))))
    };
    let of = if small { 3. } else { 8. };
    let (clean, tone, level) = (group("Clean up", 2, of), group("Tone", 5, if small { 5. } else { 8. }), group("Level", 1, of));
    if small {
        return div().flex().flex_col().gap_2().child(div().flex().gap_2().child(clean).child(level)).child(tone);
    }
    div().flex().gap_3().child(clean).child(tone).child(level)
}

struct Reading {
    name: &'static str,
    /// What was measured, in plain words.
    says: String,
    /// Positions from 0 to 1 with their colour, and the range around them.
    marks: Vec<(f32, Hsla)>,
    range: Option<[f32; 2]>,
    ends: [&'static str; 2],
    /// It says more about the words than about the voice.
    early: bool,
}

fn along(value: f32, low: f32, high: f32) -> f32 {
    ((value - low) / (high - low)).clamp(0.0, 1.0)
}

fn kind_of_pitch(middle: f32) -> &'static str {
    match middle {
        m if m < 100.0 => "deep",
        m if m < 135.0 => "low",
        m if m < 180.0 => "in the middle",
        m if m < 230.0 => "high",
        _ => "very high",
    }
}

fn list(study: &Study) -> Vec<Reading> {
    let (portrait, change) = (&study.portrait, &study.change);
    let early = !portrait.is_enough();
    let mut list = vec![];
    if let Some([low, middle, high]) = portrait.pitch {
        let kind = kind_of_pitch(middle);
        let at = |hz: f32| along(hz.ln(), 60f32.ln(), 350f32.ln());
        list.push(Reading {
            name: "Pitch",
            says: format!("{middle:.0} Hz, which is {kind}. It moves between {low:.0} and {high:.0} Hz."),
            marks: vec![(at(middle), theme::cream())],
            range: Some([at(low), at(high)]),
            ends: ["Deep", "High"],
            early: false,
        });
        let kind = match portrait.melody {
            m if m < 1.5 => "You stay close to one note, which can sound flat.",
            m if m < 3.0 => "A calm voice that rises and falls a little.",
            m if m < 5.0 => "A lively voice that is easy to listen to.",
            _ => "A very lively voice.",
        };
        list.push(Reading {
            name: "Melody",
            says: format!("{kind} Your pitch moves about {:.1} semitones from its middle.", portrait.melody),
            marks: vec![(along(portrait.melody, 0.0, 6.5), theme::cream())],
            range: None,
            ends: ["Flat", "Lively"],
            early,
        });
    }
    if let Some(pace) = portrait.pace {
        let kind = match pace {
            p if p < 3.2 => "Slow and deliberate.",
            p if p < 4.8 => "Easy to follow.",
            p if p < 6.0 => "Quick. Small speakers and people who listen in a second language need more time.",
            _ => "Very fast. Leave more pauses.",
        };
        list.push(Reading {
            name: "Pace",
            says: if early {
                format!("{kind} About {pace:.0} syllables a second.")
            } else {
                format!("{kind} About {pace:.0} syllables a second, and {:.0} pauses a minute.", portrait.pauses)
            },
            marks: vec![(along(pace, 1.5, 7.5), theme::cream())],
            range: None,
            ends: ["Slow", "Fast"],
            early,
        });
    }
    let [raw, clean] = change.noise;
    if raw > 0.0 {
        let kind = match raw {
            r if r < 20.0 => "The room is loud behind you.",
            r if r < 35.0 => "Some noise is heard between your words.",
            _ => "Quiet between your words.",
        };
        list.push(Reading {
            name: "Noise",
            says: format!(
                "{kind} Your voice is {raw:.0} dB louder than the noise, and {clean:.0} dB with studio sound.{}",
                if clean < raw - 0.5 { " Turn up De-noise: the other steps lift the noise too." } else { "" }
            ),
            marks: vec![(along(raw, 5.0, 75.0), before()), (along(clean, 5.0, 75.0), after())],
            range: None,
            ends: ["Noisy", "Silent"],
            early: false,
        });
    }
    if let Some([raw, soft]) = change.sharp {
        let kind = match raw {
            s if s > -11.0 => "Sharp.",
            s if s > -17.0 => "Clear, without being sharp.",
            _ => "Soft.",
        };
        list.push(Reading {
            name: "S sounds",
            says: format!("{kind} They are {:.0} dB under your voice, and {:.0} dB with studio sound.", -raw, -soft),
            marks: vec![(along(raw, -28.0, 0.0), before()), (along(soft, -28.0, 0.0), after())],
            range: None,
            ends: ["Soft", "Sharp"],
            early,
        });
    }
    if let Some(echo) = portrait.echo {
        let kind = match echo {
            e if e < 0.40 => "Little echo.",
            e if e < 0.70 => "Some echo. Sit closer to the mic.",
            _ => "A lot of echo. Sit closer, and put something soft behind the mic.",
        };
        list.push(Reading {
            name: "Room",
            says: if echo < 0.15 {
                "So little echo that it is too short to measure.".into()
            } else {
                format!("{kind} A sound dies away in {echo:.1} seconds. No setting takes echo out.")
            },
            marks: vec![(along(echo, 0.0, 1.2), theme::cream())],
            range: None,
            ends: ["Dry", "Echoing"],
            early: false,
        });
    }
    list
}

/// The same words about the other side of a call.
fn of_them(says: &str) -> String {
    says.replace("You stay", "They stay").replace("Your ", "Their ").replace("your ", "their ").replace("behind you", "behind them")
}

/// `least` is how narrow one may be: two stand beside each other on every window that has room for two.
fn readings(app: &MicApp, study: &Study, least: f32, cx: &mut Context<MicApp>) -> Div {
    let there = app.connected && app.state.mic.is_some();
    let theirs = study.speaker == Some(Who::Them);
    let mut list = list(study);
    if theirs {
        list.iter_mut().for_each(|reading| reading.says = of_them(&reading.says));
    }
    let heard = study.portrait.speech;
    let mut notes = vec![];
    if heard < ENOUGH {
        notes.push(format!(
            "There are only {heard:.0} seconds of speech in this recording. The dimmed lines describe the words as \
             much as the voice, so read a longer text for a fair answer."
        ));
    }
    if !study.untouched {
        notes.push(
            "This is an older recording or a call, so studio sound and voice effects that were on at the time are \
             already in it."
                .into(),
        );
    }
    let transcribes = app.reading.transcript.is_none() && matches!(app.state.words.model, Model::Ready);
    let head = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_3()
        .child(title(if theirs { "What this says about their voice" } else { "What this says about your voice" }, 26.).flex_1())
        .when(transcribes, |s| s.child(write_words(app, study, cx)))
        .child(sample(there, cx));
    if list.is_empty() {
        return panel().p_5().child(head).child(note("No voice was found in this part of the recording."));
    }
    panel()
        .p_5()
        .gap_4()
        .child(head)
        .children(notes.into_iter().map(note))
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap_x(px(48.))
                .children(list.into_iter().map(|reading| line(reading, least)))
                // They keep the last ones as wide as the others. On a row of their own they have no height.
                .children((0..4).map(|_| div().flex_1().min_w(px(least)))),
        )
        .when(!study.change.tone.is_empty(), |s| s.child(tone(study, theirs)))
}

fn write_words(app: &MicApp, study: &Study, cx: &mut Context<MicApp>) -> Div {
    let dir = study.dir.clone();
    let busy = app.state.words.working.as_ref().is_some_and(|(d, _)| *d == dir) || app.state.words.waiting.contains(&dir);
    div().child(if busy {
        div().text_size(px(14.5)).text_color(theme::dim()).child("Writing down the words").into_any_element()
    } else {
        button("lab-words", Some("captions"), "Show the words", Look::Quiet, cx, move |app, _, _| {
            app.send(Request::Transcribe(dir.clone()))
        })
        .tooltip(tip("Writes down what was said, on this computer. The words then stand along the landscape."))
        .into_any_element()
    })
}

fn line(reading: Reading, least: f32) -> Div {
    let Reading { name, says, marks, range, ends, early } = reading;
    let scale = canvas(|_, _, _| (), move |area, (), window, _| {
        let middle = area.center().y;
        let bar = |from: f32, to: f32, tall: f32, colour: Hsla| {
            let left = area.left() + area.size.width * from;
            let bounds = Bounds::new(point(left, middle - px(tall / 2.0)), size(area.size.width * (to - from), px(tall)));
            fill(bounds, colour).corner_radii(px(tall / 2.0))
        };
        window.paint_quad(bar(0.0, 1.0, 6.0, theme::well()));
        if let Some([from, to]) = range {
            window.paint_quad(bar(from, to, 6.0, theme::cream().opacity(0.45)));
        }
        if let [(a, _), (b, _)] = marks[..] {
            window.paint_quad(bar(a.min(b), a.max(b), 6.0, after().opacity(0.45)));
        }
        for (at, colour) in &marks {
            let centre = point(area.left() + area.size.width * *at, middle);
            window.paint_quad(fill(Bounds::centered_at(centre, size(px(16.), px(16.))), *colour).corner_radii(px(8.)));
        }
    });
    let end = |text: &'static str| div().text_size(px(13.)).text_color(theme::dim()).child(text);
    div()
        .flex_1()
        .min_w(px(least))
        .py_3()
        .when(early, |s| s.opacity(0.62))
        .child(
            div()
                .flex()
                .items_start()
                .gap_3()
                .child(title(name, 20.).w(px(78.)).flex_none())
                .child(div().flex_1().min_w_0().pt(px(2.)).text_size(px(15.)).child(says)),
        )
        .child(
            div()
                .pl(px(90.))
                .pt_2()
                .child(scale.w_full().h(px(18.)))
                .child(div().flex().justify_between().child(end(ends[0])).child(end(ends[1]))),
        )
}

/// How the voice differs from what is usual, from low to high notes.
fn tone(study: &Study, theirs: bool) -> Div {
    let tone = study.change.tone.clone();
    let average = |from: f32, to: f32, which: usize| {
        let part: Vec<f32> = tone.iter().filter(|(f, _)| (from..=to).contains(f)).map(|(_, v)| v[which]).collect();
        part.iter().sum::<f32>() / part.len().max(1) as f32
    };
    let parts = [
        ("bass", 100.0, 200.0),
        ("warmth", 250.0, 400.0),
        ("middle", 500.0, 1600.0),
        ("clarity", 2000.0, 4000.0),
        ("hiss and air", 5000.0, 10_000.0),
    ];
    let said: Vec<String> = parts
        .iter()
        .filter_map(|(name, from, to)| {
            let off = average(*from, *to, 0);
            (off.abs() >= 3.0).then(|| format!("{} {name}", if off > 0.0 { "more" } else { "less" }))
        })
        .collect();
    let says = match &said[..] {
        [] => "Close to the usual voice from low to high.".to_owned(),
        [one] => format!("Your voice has {one} than usual."),
        [first @ .., last] => format!("Your voice has {} and {last} than usual.", first.join(", ")),
    };
    let says = if theirs { of_them(&says) } else { says };
    let early = !study.portrait.is_enough();
    // Ten dB each way, unless this voice goes further.
    let reach: f32 = if tone.iter().any(|(_, v)| v.iter().any(|db| db.abs() > 11.0)) { 20.0 } else { 10.0 };
    let graph = canvas(|_, _, _| (), move |area, (), window, cx| {
        // The names of the levels stand left of the curves.
        const NAMES: f32 = 62.0;
        // And those of the notes under them.
        const FEET: f32 = 24.0;
        let wide = f32::from(area.size.width) - NAMES;
        let (low, high) = (tone[0].0.ln(), tone[tone.len() - 1].0.ln());
        let at = |freq: f32, db: f32| {
            let x = area.left() + px(NAMES + (freq.ln() - low) / (high - low) * wide);
            let y = area.top() + (area.size.height - px(FEET)) * (0.5 - (db / reach).clamp(-1.1, 1.1) / 2.4);
            point(x, y)
        };
        // Within 3 dB nobody would call it different.
        let usual = Bounds::from_corners(at(tone[0].0, 3.0), at(tone[tone.len() - 1].0, -3.0));
        window.paint_quad(fill(usual, theme::text().opacity(0.09)));
        for db in [-1.0, -0.5, 0.0, 0.5, 1.0].map(|part| part * reach) {
            let place = at(tone[0].0, db);
            let line = Bounds::new(place, size(px(wide), px(1.)));
            window.paint_quad(fill(line, theme::text().opacity(if db == 0.0 { 0.22 } else { 0.08 })));
            let label = if db == 0.0 { "0 dB".to_owned() } else { format!("{db:+.0} dB") };
            paint_text(label.into(), 13.5, theme::dim(), [f32::from(area.left()) + 10.0, f32::from(place.y) - 9.0], window, cx);
        }
        for (which, colour) in [(0, before()), (1, after())] {
            let mut path = gpui::PathBuilder::stroke(px(3.));
            for (i, (freq, db)) in tone.iter().enumerate() {
                let to = at(*freq, db[which]);
                if i == 0 { path.move_to(to) } else { path.line_to(to) }
            }
            if let Ok(path) = path.build() {
                window.paint_path(path, colour);
            }
        }
        for (freq, name) in [(100.0, "100 Hz"), (300.0, "300"), (1000.0, "1 kHz"), (3000.0, "3 kHz"), (8000.0, "8 kHz")] {
            let place = at(freq, -reach);
            paint_text(name.into(), 13.5, theme::dim(), [f32::from(place.x) + 4.0, f32::from(area.bottom()) - 19.0], window, cx);
        }
    });
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_3()
                .child(title("Tone", 20.).w(px(78.)).flex_none())
                .child(div().flex_1().min_w(px(300.)).text_size(px(15.)).child(says))
                .child(key("Usual speech, within 3 dB", theme::text().opacity(0.16), 12.))
                .child(key("As recorded", before(), 4.))
                .child(key("With studio sound", after(), 4.)),
        )
        .when(early, |s| s.opacity(0.75))
        .child(div().h(px(196.)).rounded_md().bg(theme::well()).overflow_hidden().child(graph.size_full()))
}

fn key(name: &'static str, colour: Hsla, high: f32) -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .text_size(px(14.))
        .child(div().w(px(18.)).h(px(high)).rounded(px(2.)).bg(colour))
        .child(name)
}

#[cfg(test)]
mod tests {
    use super::spread;

    #[test]
    fn words_stand_under_their_sounds_and_never_on_each_other() {
        assert_eq!(spread(&[(50.0, 20.0), (100.0, 20.0)], 6.0, [0.0, 200.0]), Some(vec![40.0, 90.0]));
        // The second gives way to the first, and the last to the end of the room.
        assert_eq!(spread(&[(50.0, 20.0), (55.0, 20.0)], 6.0, [0.0, 200.0]), Some(vec![40.0, 66.0]));
        assert_eq!(spread(&[(50.0, 20.0), (95.0, 20.0)], 6.0, [0.0, 100.0]), Some(vec![40.0, 80.0]));
        assert_eq!(spread(&[(50.0, 60.0), (60.0, 60.0)], 6.0, [0.0, 100.0]), None);
    }
}
