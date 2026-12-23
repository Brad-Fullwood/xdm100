//! What every page has: the rail with the places, and the strip that says what others hear now.
use crate::{
    app::{MicApp, Page},
    controls::{Look, button, duration, icon, lamp, menu, tip, title},
    history,
    light::{self, Way},
    sound_view::Step,
    theme,
    voice::Pedal,
};
use gpui::{
    Context, Div, FontWeight, Hsla, Role, SharedString, Stateful, Toggled, Window, canvas, div, prelude::*, px,
};
use xdm100_core::ipc::Request;

/// Under this width the rail has no words and the strip leaves out what is only nice to have.
const NARROW: f32 = 1100.0;

pub fn narrow(window: &Window) -> bool {
    f32::from(window.viewport_size().width) < NARROW
}

pub fn rail_width(window: &Window) -> f32 {
    if narrow(window) { 60.0 } else { 92.0 }
}

struct Status {
    lamp: Hsla,
    lit: bool,
    title: &'static str,
    detail: &'static str,
}

fn status(app: &MicApp) -> Status {
    let status = |lamp, lit, title, detail| Status { lamp, lit, title, detail };
    match &app.state.mic {
        _ if !app.connected => status(theme::amber(), false, "Starting", "Waiting for the service"),
        None => status(theme::amber(), false, "No mic", "Plug it into USB"),
        Some(mic) if mic.muted => status(theme::red(), true, "Muted", "Click to be heard"),
        Some(_) => status(theme::live(), true, "Live", "Click to mute"),
    }
}

/// The last few seconds of the mic as light, newest on the left.
fn scope(app: &MicApp, colour: Hsla, ground: Hsla) -> impl IntoElement {
    let (trail, screen, clock) = (app.output_trail.clone(), app.ribbon.clone(), app.clock());
    let way = Way {
        start: 0.0,
        colour: light::rgb(colour),
        stops: vec![],
        studio: [2.0, 3.0],
        effects: None,
        ends: None,
        live: app.state.mic.as_ref().is_some_and(|m| !m.muted),
        swing: 0.42,
        ground: light::rgb(ground),
    };
    div()
        .id("scope")
        .flex_1()
        .min_w(px(80.))
        .h(px(46.))
        .tooltip(tip("What the mic hears now. When you talk the light should swing widely."))
        .child(
            canvas(|_, _, _| (), move |area, (), window, _| {
                light::paint_way(area, 0.5, &way, &trail.borrow(), clock, &screen, window);
            })
            .size_full(),
        )
}

/// Places, not pages: Recordings and Voice are both looked at in the Library.
fn places(app: &MicApp) -> [(Page, &'static str, &'static str, bool, Option<Hsla>); 6] {
    let on = |pages: &[Page]| pages.contains(&app.page);
    let recording = app.state.recorder.recording.then(theme::red);
    let call = app.call.as_ref().map(|_| theme::live());
    [
        (Page::Mic, "mic", "Sound", on(&[Page::Mic]), None),
        (Page::Calls, "phone", "Calls", on(&[Page::Calls]), call),
        (Page::Recordings, "audio-lines", "Library", on(&[Page::Recordings, Page::Voice]), recording),
        (Page::Dictation, "keyboard", "Dictate", on(&[Page::Dictation]), None),
        (Page::Mixer, "sliders-vertical", "Mixer", on(&[Page::Mixer, Page::Pads]), None),
        (Page::Firmware, "gauge", "Settings", on(&[Page::Firmware]), None),
    ]
}

pub fn page_at(app: &MicApp, place: usize) -> Option<Page> {
    places(app).get(place).map(|p| p.0)
}

pub fn rail(app: &MicApp, window: &Window, cx: &mut Context<MicApp>) -> Div {
    let small = narrow(window);
    let mut rail = div()
        .flex_none()
        .w(px(rail_width(window)))
        .h_full()
        .flex()
        .flex_col()
        .gap_1()
        .p(px(if small { 6. } else { 8. }))
        .bg(theme::rail());
    for (i, (page, glyph, name, on, mark)) in places(app).into_iter().enumerate() {
        if page == Page::Firmware {
            rail = rail.child(div().flex_1());
        }
        rail = rail.child(place(i, page, glyph, name, on, mark, small, cx));
    }
    rail
}

#[expect(clippy::too_many_arguments, reason = "one call, in the loop above")]
fn place(
    i: usize,
    page: Page,
    glyph: &'static str,
    name: &'static str,
    on: bool,
    mark: Option<Hsla>,
    small: bool,
    cx: &mut Context<MicApp>,
) -> Stateful<Div> {
    let ink = if on { theme::ink() } else { theme::text() };
    let id = format!("tab-{}", page.name());
    div()
        .id(SharedString::from(id.clone()))
        .debug_selector(move || id)
        .role(Role::Tab)
        .aria_label(name)
        .aria_toggled(if on { Toggled::True } else { Toggled::False })
        .tab_index(0)
        .relative()
        .flex_none()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap_1()
        .h(px(if small { 48. } else { 68. }))
        .rounded_md()
        .cursor_pointer()
        .text_color(ink)
        .bg(if on { theme::cream() } else { gpui::transparent_black() })
        .when(!on, |s| s.hover(|s| s.bg(theme::raised())))
        .focus_visible(|s| s.border_2().border_color(theme::amber()))
        .tooltip(tip(format!("{name}, Ctrl+{}", i + 1)))
        .on_click(cx.listener(move |app, _, _, cx| app.open_page(page, cx)))
        .child(icon(glyph, if small { 22. } else { 25. }, ink))
        .when(!small, |s| {
            s.child(
                div()
                    .font_family(theme::LABEL)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(16.))
                    .line_height(px(18.))
                    .child(name),
            )
        })
        .children(mark.map(|colour| div().absolute().top(px(5.)).right(px(7.)).child(lamp(true, colour, 11.))))
}

/// What others hear, the same on every page. The whole strip turns red while you are muted.
pub fn strip(app: &MicApp, window: &Window, cx: &mut Context<MicApp>) -> Div {
    let small = narrow(window);
    let status = status(app);
    let muted = app.state.mic.as_ref().is_some_and(|m| m.muted);
    let ground = if muted { theme::mix(theme::rail(), theme::red(), 0.34) } else { theme::rail() };
    let there = app.connected && app.state.mic.is_some();
    let dark = theme::well();
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(if small { 8. } else { 12. }))
        .h(px(62.))
        .px(px(if small { 10. } else { 16. }))
        .bg(ground)
        .border_b_2()
        .border_color(if muted { theme::red() } else { theme::well() })
        .child(state(status, muted, there, cx))
        .when(!small, |s| {
            s.child(if muted {
                div()
                    .flex_1()
                    .min_w(px(80.))
                    .child(title("Nobody can hear you", 24.).truncate())
                    .into_any_element()
            } else {
                scope(app, theme::glow(), dark).into_any_element()
            })
            .child(level(app, there && !muted))
        })
        .when(small, |s| s.child(div().flex_1()))
        .children(effects(app, cx))
        .child(who(app, small, cx))
        .child(sound(app, small, cx))
        .child(record(app, cx))
}

fn state(status: Status, muted: bool, there: bool, cx: &mut Context<MicApp>) -> Stateful<Div> {
    let ink = if muted { theme::ink() } else { theme::text() };
    div()
        .id("mute")
        .debug_selector(|| "mute".into())
        .role(Role::Switch)
        .aria_label(if muted { "Unmute" } else { "Mute" })
        .aria_toggled(if muted { Toggled::True } else { Toggled::False })
        .flex()
        .flex_none()
        .items_center()
        .gap_3()
        .w(px(176.))
        .h(px(46.))
        .px_3()
        .rounded_md()
        .border_1()
        .border_color(if muted { theme::red() } else { theme::line() })
        .bg(if muted { theme::red() } else { theme::raised() })
        .text_color(ink)
        .when(there, |s| {
            s.tab_index(0)
                .cursor_pointer()
                .hover(|s| s.border_color(theme::text()))
                .focus_visible(|s| s.border_2().border_color(theme::text()))
                .tooltip(tip("Mutes the mic itself, so every app goes silent. Ctrl+M does the same."))
                .on_click(cx.listener(move |app, _, _, _| app.send(Request::Mute(!muted))))
        })
        .child(if muted {
            icon("mic-off", 24., ink).into_any_element()
        } else {
            lamp(status.lit, status.lamp, 20.).into_any_element()
        })
        .child(
            div()
                .min_w_0()
                .child(title(status.title, 23.))
                .child(div().text_size(px(12.5)).line_height(px(15.)).truncate().opacity(0.8).child(status.detail)),
        )
}

/// The loudest moment just now, as a number.
fn level(app: &MicApp, live: bool) -> Div {
    let held = app.output.held;
    let (number, colour) = match held {
        _ if !live => ("off".to_owned(), theme::dim()),
        db if db <= history::FLOOR => ("silent".to_owned(), theme::dim()),
        db if db > -3.0 => (format!("{db:.0} dB"), theme::red()),
        db => (format!("{:.0} dB", db.min(-1.0)), theme::text()),
    };
    div()
        .flex_none()
        .w(px(66.))
        .child(title(number, 21.).text_color(colour))
        .child(div().text_size(px(12.5)).line_height(px(15.)).text_color(theme::dim()).child("peak"))
}

/// A yellow warning on every page: this must not be forgotten when a call starts.
fn effects(app: &MicApp, cx: &mut Context<MicApp>) -> Option<Stateful<Div>> {
    let on: Vec<_> = Pedal::ALL.into_iter().filter(|p| p.is_on(&app.mixer.voice)).map(Pedal::label).collect();
    let name = match on.as_slice() {
        [] => return None,
        [one] => format!("{one} is on"),
        more => format!("{} effects are on", more.len()),
    };
    Some(
        button("effects-off", Some("x"), name, Look::Lit(theme::amber()), cx, |app, _, cx| {
            app.edit_voice(false, cx, |voice| {
                for pedal in Pedal::ALL {
                    pedal.set_on(voice, false);
                }
            })
        })
        .min_h(px(38.))
        .tooltip(tip(format!("Everyone hears you with: {}. Click to turn it off.", on.join(", ")))),
    )
}

/// The call going on, or the programs that listen.
fn who(app: &MicApp, small: bool, cx: &mut Context<MicApp>) -> Stateful<Div> {
    let mut names: Vec<&str> = app.state.listeners.iter().map(|l| l.name.as_str()).collect();
    names.sort_unstable();
    names.dedup();
    let call = app.call.as_ref();
    let (glyph, head, detail, colour) = match (call, names.as_slice()) {
        (Some(call), _) => {
            let who = match (call.you_talking, call.them_talking) {
                (true, true) => "Both talking",
                (true, false) => "You are talking",
                (false, true) => "They are talking",
                _ => "Nobody is talking",
            };
            ("phone", format!("{} call {}", call.app, duration(call.secs)), who, Some(theme::live()))
        }
        (None, []) => ("users", "No app listens".to_owned(), "It shows here when one does", None),
        (None, [one]) => ("users", (*one).to_owned(), "hears you now", Some(theme::text())),
        (None, more) => ("users", format!("{} apps", more.len()), "hear you now", Some(theme::text())),
    };
    let ink = colour.unwrap_or(theme::dim());
    let to = if call.is_some() { Page::Calls } else { Page::Mic };
    div()
        .id("who")
        .debug_selector(|| "who".into())
        .role(Role::Button)
        .aria_label(head.clone())
        .tab_index(0)
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .h(px(46.))
        .px_3()
        .rounded_md()
        .border_1()
        .border_color(if call.is_some() { theme::live() } else { theme::line() })
        .cursor_pointer()
        .hover(|s| s.bg(theme::raised()))
        .focus_visible(|s| s.border_2().border_color(theme::text()))
        .tooltip(tip(if call.is_some() { "Open the call" } else { "Who hears you, and what each app gets" }))
        .on_click(cx.listener(move |app, _, _, cx| {
            app.step = Step::Out;
            app.open_page(to, cx);
        }))
        .child(icon(glyph, 20., ink))
        .when(!small, |s| {
            s.child(
                div()
                    .child(title(head, 18.).text_color(ink))
                    .child(div().text_size(px(12.5)).line_height(px(15.)).text_color(theme::dim()).child(detail)),
            )
        })
}

/// The sound in use, to change from any page.
fn sound(app: &MicApp, small: bool, cx: &mut Context<MicApp>) -> Div {
    let (name, changed) = app.sound_name();
    let shown = if changed { format!("{name}, changed") } else { name };
    let names = app.sound_names();
    let now = app.base.clone();
    let items = names.iter().map(|n| (n.clone().into(), now.as_ref() == Some(n))).collect();
    div()
        .when(!small, |s| {
            s.child(div().text_size(px(12.5)).line_height(px(14.)).text_color(theme::dim()).child("Your sound"))
        })
        .child(menu(app, "sound-menu", shown, items, cx, move |app, i, cx| app.use_sound(&names[i], cx)))
}

fn record(app: &MicApp, cx: &mut Context<MicApp>) -> Stateful<Div> {
    let recorder = &app.state.recorder;
    if recorder.recording {
        let shown = format!("Stop {}", duration(recorder.elapsed_secs));
        button("record", Some("square"), shown, Look::Lit(theme::red()), cx, |app, _, _| app.send(Request::RecordStop))
            .tooltip(tip("Stops and saves the recording."))
    } else {
        button("record", Some("circle"), "Record", Look::Quiet, cx, |app, _, _| {
            app.send(Request::RecordStart { tracks: app.tracks, name: None })
        })
        .tooltip(tip("Records you, and anything else in the Recording mix. Find it in the Library."))
    }
    .min_h(px(46.))
    .px_4()
}

/// Anything that went wrong.
pub fn notices(app: &MicApp, cx: &mut Context<MicApp>) -> Vec<Div> {
    let bar = |text: String| {
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap_3()
            .px_4()
            .py_2()
            .rounded_md()
            .bg(theme::amber())
            .text_color(theme::ink())
            .child(icon("triangle-alert", 20., theme::ink()))
            .child(div().flex_1().min_w_0().child(text))
    };
    let mut shown: Vec<Div> = app.state.error.iter().map(|error| bar(error.clone())).collect();
    if let Some(problem) = &app.problem {
        shown.push(bar(problem.clone()).child(button("dismiss", Some("x"), "Dismiss", Look::Ink, cx, |app, _, cx| {
            app.problem = None;
            cx.notify();
        })));
    }
    shown
}
