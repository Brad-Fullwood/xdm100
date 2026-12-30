//! What every page has: the rail with the places, and the strip that says what others hear now.
use crate::{
    app::{InputField, MicApp, Page},
    controls::{Look, button, duration, icon, lamp, menu_and, tip, title},
    history,
    lab_view::{paint_text, text_width},
    sound_view::Step,
    theme,
    voice::Pedal,
};
use gpui::{
    App, Bounds, Context, Div, FontWeight, Hsla, Pixels, Role, SharedString, Stateful, Toggled, Window, canvas, div, fill, point,
    prelude::*, px, relative, size,
};
use xdm100_core::{ipc::Request, protocol::Firmware, words::Dictation};

/// Under this width the rail has no words and the strip leaves out what is only nice to have.
const NARROW: f32 = 1100.0;

/// A laptop screen, where every page is laid out lower.
pub fn low(window: &Window) -> bool {
    f32::from(window.viewport_size().height) < 920.0
}

/// A large monitor in full. Pictures and dials grow with it, and words do not.
pub fn huge(window: &Window) -> bool {
    f32::from(window.viewport_size().width) >= 2500.0 && !low(window)
}

/// Three columns still fit, but only with short words in them.
pub fn tight(window: &Window) -> bool {
    f32::from(window.viewport_size().width) < 1400.0
}

pub fn narrow(window: &Window) -> bool {
    f32::from(window.viewport_size().width) < NARROW
}

/// On a wide monitor the strip has room for more than the meter.
fn roomy(window: &Window) -> bool {
    f32::from(window.viewport_size().width) >= 1500.0
}

/// And for the last minute beside the level now.
fn minutes(window: &Window) -> bool {
    f32::from(window.viewport_size().width) >= 1800.0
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
        // The call does not use this mic, so its mute does not make you silent there.
        Some(mic) if mic.muted && app.call_elsewhere() => status(theme::red(), true, "Muted", "Not the mic of the call"),
        Some(mic) if mic.muted && app.other_mic_in_use() => status(theme::amber(), true, "Muted", "Other mic still live"),
        Some(mic) if mic.muted => status(theme::red(), true, "Muted", "Click to be heard"),
        Some(_) if app.private() && app.other_mic_in_use() => status(theme::amber(), true, "Private", "Other mic still live"),
        Some(_) if app.private() => status(theme::cream(), true, "Private", "Click to be heard"),
        Some(_) => status(theme::live(), true, "Live", "Click to mute"),
    }
}

/// Loud words belong between these, in dB: clear for everyone, with room for a laugh.
pub const GOOD: [f32; 2] = [-24.0, -6.0];
const LOWEST: f32 = -60.0;

fn along(db: f32) -> f32 {
    ((db - LOWEST) / -LOWEST).clamp(0.0, 1.0)
}

/// The level now as a bar of light, the loudest moment as a line, and the part where it should be. Without sound there
/// is nothing to aim for.
fn bar(app: &MicApp, live: bool, tall: f32) -> Div {
    let [level, held] = if live { [app.output.level, app.output.held] } else { [crate::app::SILENT; 2] };
    div().w_full().h(px(tall)).child(
        canvas(|_, _, _| (), move |area, (), window, _| {
            const PITCH: f32 = 4.0;
            let wide = f32::from(area.size.width);
            let part = |from: f32, to: f32| {
                Bounds::new(
                    point(area.left() + px(wide * from), area.top()),
                    size(px(wide * (to - from)), area.size.height),
                )
            };
            if live {
                window.paint_quad(fill(part(along(GOOD[0]), along(GOOD[1])), theme::live().opacity(0.13)).corner_radii(px(2.)));
            }
            let count = (wide / PITCH) as usize;
            for i in 0..count {
                let at = i as f32 / count as f32;
                let db = LOWEST * (1.0 - at);
                let colour = match db {
                    db if db > -3.0 => theme::red(),
                    db if db > GOOD[1] => theme::amber(),
                    db if db > GOOD[0] => theme::live(),
                    _ => theme::mix(theme::live(), theme::glow(), 0.55),
                };
                let lit = at < along(level);
                let stripe = Bounds::new(point(area.left() + px(i as f32 * PITCH), area.top()), size(px(PITCH - 1.5), area.size.height));
                window.paint_quad(fill(stripe, colour.opacity(if lit { 0.95 } else { 0.10 })).corner_radii(px(1.)));
            }
            if held > LOWEST {
                let at = along(held);
                let mut line = part(at, at);
                line.size.width = px(3.);
                window.paint_quad(fill(line, theme::text()).corner_radii(px(1.)));
            }
        })
        .size_full(),
    )
}

/// What is plugged in, without a tooltip to look for. A click opens the page about it.
fn device(app: &MicApp, cx: &mut Context<MicApp>) -> Stateful<Div> {
    let there = app.connected && app.state.mic.is_some();
    let old = app.firmware().is_some_and(|f| f < Firmware::CURRENT);
    let (lit, words) = match app.firmware() {
        _ if !there => (theme::amber(), "not found".to_owned()),
        Some(f) if old => (theme::amber(), format!("USB, update {f}")),
        _ => (theme::live(), "USB, 48 kHz".into()),
    };
    div()
        .id("device")
        .debug_selector(|| "device".into())
        .role(Role::Button)
        .aria_label("The mic that is plugged in")
        .tab_index(0)
        .flex_none()
        .w(px(104.))
        .cursor_pointer()
        .rounded_md()
        .focus_visible(|s| s.border_2().border_color(theme::text()))
        .tooltip(tip(app.firmware().map_or("Open Settings".into(), |f| format!("Firmware {f}. Open Settings"))))
        .on_click(cx.listener(|app, _, _, cx| app.open_page(Page::Firmware, cx)))
        .child(title("XDM-100", 18.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(5.))
                .text_size(px(12.5))
                .line_height(px(15.))
                .whitespace_nowrap()
                .text_color(if app.muted() { theme::text() } else { theme::dim() })
                .child(div().size(px(7.)).rounded_full().bg(lit))
                .child(words),
        )
}

/// The two ends of the green part, for a meter without room for more.
fn ends(area: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
    const POINTS: f32 = 10.5;
    for db in GOOD {
        let words = SharedString::from(format!("{db:.0}"));
        let long = text_width(&words, POINTS, window);
        let at = f32::from(area.left()) + f32::from(area.size.width) * along(db) - long / 2.0;
        paint_text(words, POINTS, theme::dim(), [at, f32::from(area.top()) - 2.0], window, cx);
    }
}

/// The meter with its scale.
fn meter(app: &MicApp, live: bool, silent: bool) -> Stateful<Div> {
    div()
        .id("scope")
        .debug_selector(|| "scope".into())
        .role(Role::Meter)
        .aria_label("Your level")
        .relative()
        .flex_1()
        .min_w(px(160.))
        .h(px(46.))
        .px(px(12.))
        .pt(px(8.))
        .rounded_md()
        .bg(theme::well())
        .tooltip(tip("How loud the mic hears you now, before the steps on this computer. The line is your loudest moment, and it belongs in the green part when you talk."))
        .child(bar(app, live, 15.))
        .child(
            div()
                .mt(px(3.))
                .h(px(14.))
                // Under the words that say nobody hears you, numbers would show through.
                .when(!silent, |s| s.child(canvas(|_, _, _| (), move |area, (), window, cx| scale(area, live, window, cx)).size_full())),
        )
        .when(silent, |s| {
            s.child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .px(px(12.))
                    .rounded_md()
                    .bg(theme::well().opacity(0.8))
                    .child(title(if app.call_elsewhere() { "The call hears another microphone" } else if app.state.mic.is_none() { "No sound from the XDM-100" } else { "The XDM-100 is muted" }, 22.).truncate()),
            )
        })
}

/// The numbers under the meter, the ones that matter most first. One that would touch another is left out.
fn scale(area: Bounds<Pixels>, live: bool, window: &mut Window, cx: &mut App) {
    const POINTS: f32 = 12.5;
    let (left, wide) = (f32::from(area.left()), f32::from(area.size.width));
    let mut taken: Vec<[f32; 2]> = Vec::new();
    let good = (-18.0, "good", theme::live());
    // In a short one the ends of the green part come first, and the word stands between them.
    let short = wide < 330.0;
    let marks = [(LOWEST, "-60"), (0.0, "0 dB"), (-36.0, "-36"), (-12.0, "-12"), (-24.0, "-24"), (-48.0, "-48"), (-6.0, "-6")];
    // Halfway between them, it touches neither.
    let good = if short { (-14.0, good.1, good.2) } else { good };
    let ends = GOOD.map(|db| (db, if db == GOOD[0] { "-24" } else { "-6" }, theme::live()));
    for (db, words, colour) in ends.into_iter().filter(|_| live && short).chain(live.then_some(good)).chain(marks.map(|(db, words)| (db, words, theme::dim()))) {
        let words = SharedString::from(words);
        let long = text_width(&words, POINTS, window);
        let from = (wide * along(db) - long / 2.0).clamp(0.0, (wide - long).max(0.0));
        if taken.iter().any(|[a, b]| from < b + 7.0 && from + long + 7.0 > *a) {
            continue;
        }
        taken.push([from, from + long]);
        paint_text(words, POINTS, colour, [left + from, f32::from(area.top()) - 1.0], window, cx);
    }
}

/// How loud the last minute was, for a glance at whether you are too quiet or too loud in this call.
fn minute(app: &MicApp, there: bool, wide: f32) -> Stateful<Div> {
    let levels = app.history.borrow().minute();
    // In a narrow one the state of the talking stands in place of what the colours mean.
    let talked: Vec<f32> = levels.iter().copied().filter(|db| *db > GOOD[0]).collect();
    let part = |over: f32| talked.iter().filter(|db| **db > over).count() as f32 / talked.len().max(1) as f32;
    let state = match () {
        _ if there && app.muted() => Some((theme::dim(), "before mute")),
        _ if !there || talked.len() < 4 => None,
        _ if part(-1.0) > 0.05 => Some((theme::red(), "too loud")),
        _ if part(GOOD[1]) > 0.3 => Some((theme::amber(), "loud")),
        _ => Some((theme::live(), "good")),
    };
    let muted = app.muted();
    let words = |text: &str| div().text_size(px(11.5)).line_height(px(14.)).whitespace_nowrap().text_color(theme::dim()).child(text.to_owned());
    // An empty half looks like silence, so it says how much there is yet.
    let half_minute = there && levels.len() >= history::HALVES / 2;
    let filling = (there && levels.len() < history::HALVES).then(|| format!("Last {} s", levels.len() / 2));
    div()
        .id("minute")
        .debug_selector(|| "minute".into())
        .role(Role::Image)
        .aria_label("Your level over the last minute")
        .w_full()
        .h(px(46.))
        .px(px(12.))
        .pt(px(5.))
        .rounded_md()
        .bg(theme::well())
        .tooltip(tip("Your level over the last minute. Green is good, amber is close to too loud, red distorts."))
        .child(
            div().h(px(20.)).when(there, |s| {
                s.child(
                    canvas(|_, _, _| (), move |area, (), window, _| {
                        let pitch = area.size.width / history::HALVES as f32;
                        let wide = (pitch - px(if pitch > px(4.) { 2. } else { 0.8 })).max(px(1.));
                        for (i, db) in levels.iter().rev().enumerate() {
                            let colour = match *db {
                                _ if muted => theme::text().opacity(0.28),
                                db if db > -1.0 => theme::red(),
                                db if db > GOOD[1] => theme::amber(),
                                db if db > GOOD[0] => theme::live(),
                                _ => theme::text().opacity(0.28),
                            };
                            let tall = (area.size.height * along(*db)).max(px(1.));
                            let left = area.right() - pitch * (i + 1) as f32;
                            let stripe = Bounds::new(point(left, area.bottom() - tall), size(wide, tall));
                            window.paint_quad(fill(stripe, colour).corner_radii(px(1.)));
                        }
                    })
                    .size_full(),
                )
            }),
        )
        .child(div().flex().justify_between().mt(px(3.)).child(
            div().flex().items_center().gap_3().child(words(filling.as_deref().unwrap_or("Last minute"))).when(wide > 400.0, |s| {
                s.children([(theme::live(), "good"), (theme::amber(), "close to too loud"), (theme::red(), "distorts")].map(|(colour, name)| {
                    div().flex().items_center().gap_1().child(div().size(px(7.)).rounded_sm().bg(colour)).child(words(name))
                }))
            })
            .when_some(state.filter(|_| wide <= 400.0), |s, (colour, name)| s.child(words(name).text_color(colour))),
        ).when(wide > 400.0, |s| s.child(words("30 seconds ago").when(!half_minute, |s| s.invisible()))).child(words("Now")))
}

/// Its page, picture and name, and whether it is open. What goes on there now stands in the strip.
type Place = (Page, &'static str, &'static str, bool);

/// Places, not pages: Recordings and Voice are both looked at in the Library.
fn places(app: &MicApp) -> [Place; 7] {
    let on = |pages: &[Page]| pages.contains(&app.page);
    [
        (Page::Mic, "mic", "Sound", on(&[Page::Mic])),
        (Page::Calls, "phone", "Calls", on(&[Page::Calls])),
        (Page::Recordings, "audio-lines", "Library", on(&[Page::Recordings, Page::Voice])),
        (Page::Dictation, "keyboard", "Dictate", on(&[Page::Dictation])),
        (Page::Mixer, "sliders-vertical", "Mixer", on(&[Page::Mixer])),
        (Page::Pads, "layout-grid", "Pads", on(&[Page::Pads])),
        (Page::Firmware, "settings", "Settings", on(&[Page::Firmware])),
    ]
}

/// What goes on in a page while another is open.
fn goes_on(app: &MicApp, page: Page) -> Option<(Hsla, &'static str)> {
    use xdm100_core::words::Dictation;
    match page {
        // The colour of the call in the strip.
        Page::Calls if app.call_elsewhere() => Some((theme::amber(), "you are in a call on another microphone")),
        Page::Calls if app.call.is_some() && app.state.mic.is_none() => Some((theme::amber(), "you are in a call without a mic")),
        Page::Calls if app.call.is_some() && app.muted() => Some((theme::text(), "you are muted in a call")),
        Page::Calls if app.call.is_some() => Some((theme::live(), "you are in a call")),
        Page::Recordings if app.state.recorder.recording => Some((theme::red(), "it records")),
        Page::Dictation if matches!(app.state.words.dictation, Dictation::Listening) => Some((theme::red(), "it types what you say")),
        _ => None,
    }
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
    for (i, of) in places(app).into_iter().enumerate() {
        let (page, _, _, on) = of;
        if page == Page::Firmware {
            rail = rail.child(div().flex_1());
        }
        rail = rail.child(place(app, i, of, small, cx).children(goes_on(app, page).map(|(colour, _)| {
            // On the paper of the open page the green needs an edge.
            div().absolute().top(px(6.)).right(px(if small { 8. } else { 18. })).size(px(9.)).rounded_full().bg(colour).when(on, |s| s.border_1().border_color(theme::ink()))
        })));
    }
    rail
}

/// `i` is its place in `places`.
fn place(
    app: &MicApp,
    i: usize,
    (page, glyph, name, on): Place,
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
        .gap(px(if small { 1. } else { 4. }))
        .h(px(if small { 54. } else { 68. }))
        .rounded_md()
        .cursor_pointer()
        .text_color(ink)
        .bg(if on { theme::cream() } else { gpui::transparent_black() })
        .when(!on, |s| s.hover(|s| s.bg(theme::raised())))
        .focus_visible(|s| s.border_2().border_color(theme::amber()))
        .tooltip(tip(match goes_on(app, page) {
            Some((_, now)) => format!("{name}: {now}. Ctrl+{}", i + 1),
            None => format!("{name}, Ctrl+{}", i + 1),
        }))
        .on_click(cx.listener(move |app, _, _, cx| app.open_page(page, cx)))
        .child(icon(glyph, if small { 22. } else { 25. }, ink))
        .child(
            div()
                .font_family(theme::LABEL)
                .font_weight(FontWeight::SEMIBOLD)
                .text_size(px(if small { 13.5 } else { 16. }))
                .line_height(px(if small { 15. } else { 18. }))
                .child(name),
        )
}

/// What others hear, the same on every page. The whole strip turns red while you are muted.
pub fn strip(app: &MicApp, window: &Window, cx: &mut Context<MicApp>) -> Div {
    let small = narrow(window);
    let muted = app.muted();
    let there = app.connected && app.state.mic.is_some();
    // Someone in a call hears nothing, and that must be seen from any page.
    let lost = app.connected && !there && !app.hearing().is_empty();
    // A call on another microphone still hears you, so the strip must not say in red that nobody does.
    let elsewhere = app.other_mic_in_use();
    let private = there && !muted && app.private();
    let alarm = match () {
        () if muted && !elsewhere => Some(theme::red()),
        () if lost || elsewhere => Some(theme::amber()),
        () => private.then(theme::cream),
    };
    let ground = alarm.map_or(theme::rail(), |colour| theme::mix(theme::rail(), colour, 0.34));
    let live = there && !muted;
    let effects = effects(app, small, cx);
    let running = running(app, tight(window), cx);
    // Use the meter inside Mute when extra stop buttons need the space.
    let inline_meter = small || (tight(window) && (effects.is_some() || !running.is_empty()));
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(if small { 8. } else { 12. }))
        .h(px(62.))
        .px(px(if small { 10. } else { 16. }))
        .bg(ground)
        .border_b_2()
        .border_color(alarm.unwrap_or(theme::well()))
        .child(state(app, there, inline_meter, cx).when(inline_meter && !small, |s| s.min_w(px(300.))))
        .when(minutes(window), |s| {
            // The last minute takes the space left before the sound menu.
            let (long, card) = if huge(window) { (560., 640.) } else if f32::from(window.viewport_size().width) > 2100.0 { (440., 440.) } else { (360., 380.) };
            s.child(device(app, cx))
                .child(meter(app, live, muted || lost).flex_initial().w(px(long)))
                .child(level(app, live))
                .child(who(app, false, 1.0, cx).w(px(card)))
                .child(div().flex_1().min_w(px(150.)).child(minute(app, there, if huge(window) { 620. } else { 262. })))
        })
        .when(!inline_meter && !minutes(window), |s| {
            // At the first full-width layout the device name would crowd out who hears the mic.
            s.when(window.viewport_size().width >= px(1200.), |s| s.child(device(app, cx)))
                .child(meter(app, live, muted || lost))
                .child(level(app, live))
        })
        .children(effects)
        .children(running)
        .when(!minutes(window), |s| s.child(who(app, small, if roomy(window) { 150. } else { 0. }, cx)))
        .child(sound(app, small, cx))
        // The Library has a large one of its own (at small widths, only on Recordings).
        .when(if small { app.page != Page::Recordings } else { !matches!(app.page, Page::Recordings | Page::Voice) }, |s| s.child(record(app, small, cx)))
}

fn state(app: &MicApp, there: bool, small: bool, cx: &mut Context<MicApp>) -> Stateful<Div> {
    let (status, muted) = (status(app), app.muted());
    // Whoever forgets that they are private talks to a call that hears nothing, so it fills the button like the mute.
    let private = there && !muted && app.private();
    let filled = if muted { Some(theme::red()) } else { private.then(theme::cream) };
    let ink = if filled.is_some() { theme::ink() } else { theme::text() };
    div()
        .id("mute")
        .debug_selector(|| "mute".into())
        .role(Role::Switch)
        .aria_label(if muted { "Unmute" } else if private { "Let apps hear you again" } else { "Mute" })
        .aria_toggled(if muted { Toggled::True } else { Toggled::False })
        .flex()
        .items_center()
        .gap_3()
        .map(|s| if small { s.flex_1().min_w(px(150.)) } else { s.flex_none().w(px(176.)) })
        .h(px(46.))
        .px_3()
        .rounded_md()
        .border_1()
        .border_color(filled.unwrap_or(theme::line()))
        .bg(filled.unwrap_or(theme::raised()))
        .text_color(ink)
        .when(there, |s| {
            s.tab_index(0)
                .cursor_pointer()
                .hover(|s| s.border_color(theme::text()))
                .focus_visible(|s| s.border_2().border_color(theme::text()))
                // Right after a click it would lie over the way back, which the words on the button say already.
                .when(private, |s| {
                    s.tooltip(tip("The XDM-100 is private. Other microphones are unaffected. Click to resume. Ctrl+M mutes."))
                })
                .when(!muted && !private, |s| s.tooltip(tip("Mutes the mic for every app. Ctrl+M")))
                .on_click(cx.listener(move |app, _, _, _| app.send(if private { Request::Aside(false) } else { Request::Mute(!muted) })))
        })
        .child(if muted {
            icon("mic-off", 24., ink).into_any_element()
        } else if private {
            div().flex_none().debug_selector(|| "private".into()).child(icon("unlink", 24., ink)).into_any_element()
        } else {
            lamp(status.lit, status.lamp, 20.).into_any_element()
        })
        .child(
            div()
                .min_w_0()
                .flex_none()
                .child(title(status.title, 23.))
                .child(
                    div()
                        .text_size(px(12.5))
                        .line_height(px(15.))
                        .when(filled.is_some(), |s| s.font_weight(FontWeight::SEMIBOLD))
                        .child(status.detail),
                ),
        )
        // No room for the meter beside it, so it goes in here.
        .when(small && there && !muted, |s| {
            s.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .p(px(3.))
                    .rounded_sm()
                    .bg(theme::well())
                    .child(bar(app, true, 12.))
                    .child(div().h(px(11.)).child(canvas(|_, _, _| (), |area, (), window, cx| ends(area, window, cx)).size_full())),
            )
            .child(div().flex_none().w(px(40.)).text_size(px(13.5)).child(peak(app).0))
        })
}

/// The loudest moment just now, in words and with its colour.
fn peak(app: &MicApp) -> (String, Hsla) {
    match app.output.held {
        db if db <= history::FLOOR => ("silent".to_owned(), theme::dim()),
        db if db > -1.0 => ("Clips".to_owned(), theme::red()),
        db if db > -3.0 => (format!("{db:.0} dB"), theme::red()),
        db => (format!("{db:.0} dB"), theme::text()),
    }
}

fn level(app: &MicApp, live: bool) -> Div {
    let (words, colour) = if live { peak(app) } else { ("silent".to_owned(), theme::dim()) };
    div()
        .flex_none()
        .w(px(66.))
        .child(title(words, 21.).text_color(colour))
        .child(div().text_size(px(12.5)).line_height(px(15.)).text_color(theme::dim()).child("mic peak"))
}

/// A yellow warning on every page: this must not be forgotten when a call starts.
fn effects(app: &MicApp, small: bool, cx: &mut Context<MicApp>) -> Option<Stateful<Div>> {
    let on: Vec<_> = Pedal::ALL.into_iter().filter(|p| p.is_on(&app.mixer.voice)).map(Pedal::label).collect();
    let name = match on.as_slice() {
        [] => return None,
        _ if small => "Effects".to_owned(),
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

/// What goes on from another page and would be forgotten there: dictation and pads that play. A click stops it.
fn running(app: &MicApp, short: bool, cx: &mut Context<MicApp>) -> Vec<Stateful<Div>> {
    let pill = |id: &'static str, glyph: &'static str, words: String, hint: &'static str, stop: Request, cx: &mut Context<MicApp>| {
        button(id, Some(glyph), if short { String::new() } else { words.clone() }, Look::Lit(theme::live()), cx, move |app, _, _| app.send(stop.clone()))
            .aria_label(words)
            .min_h(px(38.))
            .tooltip(tip(hint))
    };
    let dictates = app.page != Page::Dictation && matches!(app.state.words.dictation, Dictation::Starting | Dictation::Listening);
    let notes = app.page != Page::Calls && app.call.as_ref().is_some_and(|c| c.notes);
    let pads = app.state.pad_status.values().filter(|s| s.active || s.preview).count();
    let pads = if matches!(app.page, Page::Pads | Page::Mixer) { 0 } else { pads };
    let mut all = vec![];
    if notes {
        all.push(
            button("open-notes", Some("file-text"), if short { String::new() } else { "Taking notes".into() }, Look::Lit(theme::red()), cx, |app, _, cx| {
                app.choose_call(None, cx);
                app.open_page(Page::Calls, cx);
            })
            .aria_label("Taking notes")
            .min_h(px(38.))
            .tooltip(tip("Recording both sides of the call for notes. Click to open the call.")),
        );
    }
    if dictates {
        all.push(pill("stop-dictating", "keyboard", "Dictating".into(), "It writes down what you say. Click to stop.", Request::Dictate(false), cx));
    }
    if pads > 0 {
        let words = if pads == 1 { "A pad is on".to_owned() } else { format!("{pads} pads are on") };
        all.push(pill("stop-playing", "square", words, "Pads are on. Click to stop them all.", Request::PadStopAll, cx));
    }
    all
}

/// The call going on, or the programs that listen.
/// `share` is how wide the talking of each side is drawn, 0 without the room for it.
fn who(app: &MicApp, small: bool, share: f32, cx: &mut Context<MicApp>) -> Stateful<Div> {
    let names = app.hearing();
    let call = app.call.as_ref();
    let (muted, there) = (app.muted(), app.state.mic.is_some());
    let elsewhere = app.call_elsewhere();
    let private = app.private() && there && !muted;
    let (glyph, head, detail, colour) = match (call, names.as_slice()) {
        (Some(call), _) if elsewhere => {
            let time = duration(call.secs);
            let (head, detail) = if small { (time, "Other mic".to_owned()) } else { (format!("{} call", call.app), format!("{time}, on another microphone")) };
            ("phone", head, detail, Some(theme::amber()))
        }
        (Some(call), _) => {
            let (long, short) = match crate::calls_view::speaking(call, muted || app.private(), there) {
                (long, "Muted") if private => (long, "Private"),
                words => words,
            };
            let time = duration(call.secs);
            let (head, detail) =
                if small { (time, short.to_owned()) } else { (format!("{} call", call.app), format!("{time}, {long}")) };
            (if muted { "mic-off" } else { "phone" }, head, detail, Some(if !there { theme::amber() } else if muted { theme::text() } else if private { theme::cream() } else { theme::live() }))
        }
        (None, []) if app.other_mic_in_use() => ("mic", "Other mic in use".to_owned(), "Apps can still hear it".to_owned(), Some(theme::amber())),
        (None, []) if app.private() => ("unlink", "Private".to_owned(), "Apps hear no XDM-100 audio".to_owned(), Some(theme::cream())),
        (None, []) if app.listener_warning().is_some() => {
            let head = if small { "Checking apps" } else { app.listener_warning().unwrap_or_default() };
            ("users", head.to_owned(), "Apps may hear you".to_owned(), Some(theme::amber()))
        }
        (None, []) => ("users", "No app listens".to_owned(), "It shows here when one does".to_owned(), None),
        (None, more) => {
            let head = if let [one] = more { (*one).to_owned() } else { format!("{} apps", more.len()) };
            let hear = if more.len() == 1 { "hears" } else { "hear" };
            let detail = match () {
                () if !there => format!("{hear} nothing without a mic"),
                () if muted => format!("{hear} nothing, you are muted"),
                () => format!("{hear} you now"),
            };
            ("users", head, detail, Some(theme::text()))
        }
    };
    let ink = colour.unwrap_or(theme::dim());
    let notes = call.is_some_and(|c| c.notes);
    let to = if call.is_some() { Page::Calls } else { Page::Mic };
    div()
        .id("who")
        .debug_selector(|| "who".into())
        .role(Role::Button)
        .aria_label(head.clone())
        .tab_index(0)
        .flex()
        // A long app name must give way to the buttons for recording and stopping.
        .flex_initial()
        .min_w(px(46.))
        .overflow_hidden()
        .items_center()
        .gap_2()
        .h(px(46.))
        .px_3()
        .rounded_md()
        .border_1()
        .border_color(match call {
            Some(_) if elsewhere => theme::amber(),
            Some(_) if muted => theme::text().opacity(0.6),
            Some(_) if !there => theme::amber(),
            Some(_) if private => theme::cream(),
            Some(_) => theme::live(),
            None => theme::line(),
        })
        .cursor_pointer()
        .hover(|s| s.bg(theme::raised()))
        .focus_visible(|s| s.border_2().border_color(theme::text()))
        .tooltip(tip(if notes { "Taking notes. Open the call" } else if call.is_some() { "Open the call" } else { "Who hears you, and what each app gets" }))
        .on_click(cx.listener(move |app, _, _, cx| {
            app.step = Step::Out;
            if to == Page::Calls {
                app.choose_call(None, cx);
            }
            app.open_page(to, cx);
        }))
        .child(div().flex_none().when(elsewhere, |s| s.debug_selector(|| "who-elsewhere".into())).child(icon(glyph, 20., ink)))
        .when(!small || call.is_some(), |s| {
            s.child(
                div()
                    .min_w_0()
                    .when((1.0..2.0).contains(&share), |s| s.flex_none())
                    // The words change while people talk, and the strip must not move with them.
                    .when(!small && call.is_some(), |s| s.min_w(px(158.)))
                    .when(small, |s| s.min_w(px(64.)))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(title(head, 18.).truncate().text_color(ink).when(!small && share <= 0.0, |s| s.line_height(px(19.))))
                            .when(notes, |s| s.child(lamp(true, theme::red(), 9.))),
                    )
                    .child(
                        div()
                            .text_size(px(12.5))
                            .line_height(px(15.))
                            .text_color(if muted { theme::text() } else { theme::dim() })
                            .truncate()
                            .child(detail),
                    )
                    .children(call.filter(|_| !small && share <= 0.0).and_then(|c| c.talk.your_share()).map(|yours| {
                        div()
                            .flex()
                            .gap(px(2.))
                            .mt(px(3.))
                            .h(px(3.))
                            .child(div().h_full().w(relative(yours as f32)).bg(crate::calls_view::you()))
                            .child(div().h_full().flex_1().bg(crate::calls_view::them()))
                    })),
            )
        })
        // How the talking is divided so far, where there is room for it.
        .children(call.filter(|_| share > 0.0).and_then(|c| c.talk.your_share()).map(|yours| {
            let part = |width: f64, colour: Hsla| div().h_full().w(relative(width as f32)).bg(colour);
            div()
                // Up to 1 it takes what the card leaves.
                .map(|s| if share > 1.0 { s.w(px(share)) } else { s.flex_1().min_w_0() })
                .ml_2()
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .text_size(px(12.5))
                        .line_height(px(16.))
                        .text_color(theme::text())
                        .child(format!("You {:.0}%", yours * 100.0))
                        .child(format!("Them {:.0}%", 100.0 - (yours * 100.0).round())),
                )
                .child(
                    div()
                        .flex()
                        .gap(px(2.))
                        .mt(px(4.))
                        .h(px(8.))
                        .rounded_sm()
                        .overflow_hidden()
                        .child(part(yours, crate::calls_view::you()))
                        .child(part(1.0 - yours, crate::calls_view::them())),
                )
        }))
}

/// The sound in use, to change or to save from any page.
fn sound(app: &MicApp, small: bool, cx: &mut Context<MicApp>) -> Div {
    let (name, changed) = app.sound_name();
    // A take is made with the steps off, and they come back by themselves.
    let changed = changed && app.state.compare.recording.is_none();
    let names = app.sound_names();
    let now = app.base.clone();
    let items: Vec<_> = names
        .iter()
        .map(|n| (format!("{n}\n{}", crate::sound_view::purpose(app, n)).into(), now.as_ref() == Some(n)))
        .collect();
    let own = app.presets.contains_key(&name);
    let mut more = vec![];
    if changed && own {
        more.push(("check", "Save the changes"));
    }
    if changed {
        more.push(("undo-2", "Drop the changes"));
    }
    // The page of the sounds has a button of its own for it.
    if small || app.page != Page::Mic {
        more.push(("plus", "Save as a new sound"));
    }
    // The list of sounds is far down in a narrow window, and its button with it.
    if small && app.page == Page::Mic && ((!app.muted() && app.state.mic.is_some()) || app.state.compare.take.is_some()) {
        more.push(("headphones", "Compare sounds"));
    }
    let done = more.clone();
    div()
        // One width for every name, so that nothing beside it moves.
        .flex_none()
        .max_w(px(150.))
        .when(!small, |s| s.w(px(150.)))
        .when(!small, |s| {
            s.child(
                div()
                    .text_size(px(12.5))
                    .line_height(px(14.))
                    .text_color(if app.muted() { theme::text() } else { theme::dim() })
                    .when(changed, |s| s.text_color(theme::amber()))
                    .child(match changed {
                        // The set-up made it, and asks on its own page what is to become of it.
                        true if app.before_tune.is_some() => "New sound ready",
                        true => "Not saved yet",
                        false => "Sound in use",
                    }),
            )
        })
        .child(menu_and(app, "sound-menu", if changed { format!("{name} *") } else { name.clone() }, items, more, cx, move |app, i, window, cx| {
            if let Some(picked) = names.get(i) {
                return app.use_sound(picked, cx);
            }
            match done.get(i - names.len()).map(|(glyph, _)| *glyph) {
                Some("check") => app.save_sound(name.clone(), cx),
                Some("undo-2") => app.use_sound(&name, cx),
                Some("headphones") => {
                    window.focus(&app.ground, cx);
                    app.open_compare(cx)
                }
                _ => {
                    app.open_page(Page::Mic, cx);
                    app.naming = Some(String::new());
                    app.type_into(InputField::PresetName, window, cx);
                }
            }
        }))
}

fn record(app: &MicApp, small: bool, cx: &mut Context<MicApp>) -> Stateful<Div> {
    let recorder = &app.state.recorder;
    // Without the mixer's other channels there is only the mic to record.
    let there = app.state.mic.is_some() && (!app.muted() || app.mixer.enabled);
    // As wide while it records, so that nothing beside it moves.
    let wide = if small { 74. } else { 126. };
    if recorder.recording {
        let time = duration(recorder.elapsed_secs);
        let shown = if small { time } else { format!("Stop {time}") };
        button("record", Some("square"), shown, Look::Lit(theme::red()), cx, |app, _, _| _ = app.stop_recording())
            .tooltip(tip("Stops and saves the recording."))
    } else {
        button("record", None, "", Look::Quiet, cx, |app, _, _| {
            app.start_recording(app.tracks, None)
        })
        .aria_label("Record")
        .gap_2()
        .child(div().size(px(13.)).rounded_full().bg(if there { theme::red() } else { theme::dim().opacity(0.5) }))
        .when(!there, |s| s.text_color(theme::dim()))
        .child(if small { "Rec" } else if app.mixer.enabled { "Record mix" } else { "Record mic" })
        .tooltip(tip(if there {
            "Records you, and anything else in the Recording mix. Find it in the Library."
        } else if app.muted() {
            "You are muted, so this records silence until you unmute."
        } else {
            "The mic is not plugged in, so this records only what else is in the Recording mix."
        }))
    }
    .min_h(px(46.))
    .min_w(px(wide))
    .justify_center()
    .px(px(if small { 9. } else { 12. }))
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
