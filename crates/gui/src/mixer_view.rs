//! The Mixer page: where the sound goes, how loud each part is there, and which program plays into
//! which channel.
use crate::{
    bar::Scrolls,
    app::{Confirm, MicApp, SILENT},
    controls::{
        Control, Look, button, fader, fader_scale, format, icon, lamp, led_column, led_row, menu, menu_and, note, on_rack, panel, tip,
        title, toggle,
    },
    header,
    history::HALVES,
    mic_view,
    page::{self, Width},
    pads_view, theme,
};
use gpui::{
    AnyElement, Bounds, Canvas, ClickEvent, Context, Div, FontWeight, Hsla, MouseButton, Role, SharedString, Toggled, Window, canvas, div, fill, point,
    prelude::*, px, size, Stateful,
};
use xdm100_core::{
    ipc::{Hears, Request},
    mixer::{Channel, FADER, MAX_MICS, Mix, Mixer, Send, Source, Virtual},
};

/// The outputs for extra headphones, which most people do not have.
const EXTRA: [Mix; 3] = [Mix::Headphones2, Mix::Headphones3, Mix::Headphones4];

pub fn mix_name(mix: Mix) -> &'static str {
    match mix {
        Mix::Stream => "Stream",
        Mix::Chat => "Call",
        Mix::Recording => "Recording",
        Mix::Monitor => "Speakers",
        Mix::Headphones1 => "Headphones",
        Mix::Headphones2 => "Headphones 2",
        Mix::Headphones3 => "Headphones 3",
        Mix::Headphones4 => "Headphones 4",
    }
}

pub(crate) fn mix_look(mix: Mix) -> (&'static str, Hsla, &'static str) {
    match mix {
        Mix::Stream => ("radio", theme::exciter(), "What your viewers hear"),
        Mix::Chat => ("phone", theme::gate(), "What people on a call hear"),
        Mix::Recording => ("circle", theme::compressor(), "What goes in the file"),
        Mix::Monitor => ("speaker", theme::big_bottom(), "What your speakers play"),
        _ => ("headphones", theme::phones(), "What you hear in headphones"),
    }
}

fn mix_story(mix: Mix) -> &'static str {
    match mix {
        Mix::Stream => "The other mixes follow these faders until you change them there.",
        Mix::Chat => "For music, pads or effects on a call. A normal call needs no mix: it uses the XDM-100 itself.",
        Mix::Recording => "The Record button saves this mix. Your mic goes in at full level.",
        Mix::Monitor => "What your speakers play. Your own mic is left out, so that it does not howl.",
        _ => "For your ears only: turn things up or leave them out without anyone else noticing.",
    }
}

/// The programs that hear the mic by itself while the mixer runs, so no music and no pads, with their streams.
fn alone(app: &MicApp) -> Vec<(String, Vec<u32>)> {
    let mut programs: Vec<(String, Vec<u32>)> = Vec::new();
    for l in app.state.listeners.iter().filter(|l| app.mixer.enabled && l.hears == Hears::Xdm100) {
        match programs.iter_mut().find(|(name, _)| *name == l.name) {
            Some((_, ids)) => ids.push(l.id),
            None => programs.push((l.name.clone(), vec![l.id])),
        }
    }
    programs
}

/// The programs that hear a mix, each once.
pub(crate) fn hear_it(app: &MicApp, mix: Mix) -> Vec<String> {
    let mut names: Vec<String> = app.state.listeners.iter().filter(|l| l.hears == Hears::Mix(mix)).map(|l| l.name.clone()).collect();
    names.sort_unstable();
    names.dedup();
    names
}

/// The mix that is most relevant when the Mixer page is first opened.
pub(crate) fn preferred_mix(app: &MicApp) -> Option<Mix> {
    if !app.mixer.enabled {
        return None;
    }
    if !hear_it(app, Mix::Stream).is_empty() {
        return Some(Mix::Stream);
    }
    if !hear_it(app, Mix::Chat).is_empty() || not_on_call_mix(app).is_some() || app.call.is_some() {
        return Some(Mix::Chat);
    }
    if app.state.recorder.recording {
        return Some(Mix::Recording);
    }
    None
}

/// The first program on a call that would hear the Call mix with one click.
pub(crate) fn not_on_call_mix(app: &MicApp) -> Option<String> {
    hear_it(app, Mix::Chat).is_empty().then(|| alone(app).into_iter().next().map(|(name, _)| name)).flatten()
}

/// Gives that program the Call mix, on each of its streams.
pub(crate) fn to_call_mix(app: &mut MicApp, cx: &mut Context<MicApp>) {
    let Some((_, ids)) = alone(app).into_iter().next() else { return };
    for id in ids {
        if let Some(l) = app.state.listeners.iter_mut().find(|l| l.id == id) {
            l.hears = Hears::Mix(Mix::Chat);
        }
        app.send(Request::RouteListener { id, to: Some(Mix::Chat) });
    }
    cx.notify();
}

/// The button for it. It names the mix where the mix does not stand beside it.
pub(crate) fn give_call_mix(app: &MicApp, id: &'static str, label: impl FnOnce(&str) -> String, cx: &mut Context<MicApp>) -> Option<Stateful<Div>> {
    let name = not_on_call_mix(app)?;
    let press = button(id, Some("phone"), label(&name), Look::Lit(theme::amber()), cx, |app, _, cx| to_call_mix(app, cx));
    Some(press.tooltip(tip("The call then hears your mic with the music and the pads, each as loud as on the Call mix.")))
}

/// A device's readable name.
fn device_name(app: &MicApp, node: &str) -> SharedString {
    app.state
        .devices
        .inputs
        .iter()
        .chain(&app.state.devices.outputs)
        .find(|d| d.name == node)
        .map_or_else(|| node.to_owned(), |d| d.description.clone())
        .into()
}

pub fn channel_name(app: &MicApp, channel: &Channel) -> SharedString {
    match (&channel.name, &channel.source) {
        (Some(name), _) => name.clone().into(),
        (None, Source::Mic(node)) => device_name(app, node),
        (None, Source::Xdm100) => "Your mic".into(),
        (None, Source::Virtual(v)) => virtual_name(*v).into(),
        (None, Source::Pads) => "Pads".into(),
    }
}

fn virtual_name(v: Virtual) -> &'static str {
    match v {
        Virtual::System => "System",
        Virtual::Game => "Game",
        Virtual::Music => "Music",
        Virtual::Browser => "Browser",
        Virtual::Chat => "Callers",
        Virtual::Virtual1 => "Spare 1",
        Virtual::Virtual2 => "Spare 2",
    }
}

fn source_look(source: &Source) -> (&'static str, &'static str) {
    match source {
        Source::Xdm100 => ("mic", "The XDM-100"),
        Source::Mic(_) => ("mic", "External mic"),
        Source::Pads => ("layout-grid", "Pad sounds"),
        Source::Virtual(v) => match v {
            Virtual::System => ("monitor", "System audio"),
            Virtual::Game => ("gamepad-2", "Your game"),
            Virtual::Music => ("music", "Music player"),
            Virtual::Browser => ("globe", "Web browser"),
            Virtual::Chat => ("message-circle", "Call audio"),
            _ => ("volume-2", "Any audio"),
        },
    }
}

fn shown_mixes(mixer: &Mixer) -> Vec<Mix> {
    Mix::ALL
        .into_iter()
        .filter(|mix| !EXTRA.contains(mix) || mixer.output(*mix).enabled)
        .collect()
}

/// What the last minute of a mix is kept under, beside those of the channels.
pub(crate) fn mix_lane(mix: Mix) -> String {
    format!("mix {mix:?}")
}

/// The least that everything but the faders of the mixer needs of the window's height, with the programs under them.
/// The faders give up what it needs more.
const AROUND: f32 = 550.0;
/// The line under a channel that says how it follows the Stream mix. Every mix has it, so nothing moves with the choice.
const LINK_LINE: f32 = 40.0;

/// What the programs take of that when they stand under the faders.
const UNDER: f32 = 145.0;
/// The widest a channel gets where something can stand beside them all.
const WIDEST: f32 = 236.0;

/// The places on the left and the edges of the page.
const RAIL: f32 = 124.0;
/// A channel this wide has room for the numbers beside its fader.
const SCALED: f32 = 112.0;
/// And this wide for an icon in its name, and the peak beside its level.
const ROOMY: f32 = 138.0;
/// Keep fader, routing buttons and history in the same order even on a wide desk.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Form {
    Tight,
    Roomy,
    Wide,
}

/// How the console fits the window.
#[derive(Clone, Copy)]
struct Fit {
    fader: f32,
    form: Form,
    /// The numbers stand beside the faders.
    scale: bool,
    /// The width of the mix's own fader and what is beside it.
    master: f32,
    /// The height of the picture of the last minute. 0 leaves it out.
    lane: f32,
    /// Rows of four, with the mix's own fader under them.
    small: bool,
    /// One line for what a channel is for, so that the programs fit under the faders.
    low: bool,
    /// Something stands on the right of the mix's own fader.
    beside: bool,
    /// Every channel keeps a line for how it follows the Stream mix.
    links: bool,
}

/// The pads belong to the same show, and a high window has the room for them. Their keys work here too then.
pub(crate) fn shows_pads(app: &MicApp, window: &Window) -> bool {
    app.mixer.enabled && page::tall(window) && Width::of(window) != Width::Small
}

pub fn render(app: &MicApp, window: &mut Window, cx: &mut Context<MicApp>) -> Div {
    if !app.mixer.enabled {
        return page::stack().gap(px(16.)).child(head(app, false, cx)).child(off(cx));
    }
    let view = window.viewport_size();
    let (wide, high) = (f32::from(view.width), f32::from(view.height));
    let width = Width::of(window);
    let small = width == Width::Small;
    let low = header::low(window) && !small;
    let tall = shows_pads(app, window);
    // The widest windows have the programs beside the faders, and the faders stay as narrow as a hand finds them.
    let beside = header::huge(window) && tall;
    let master = match wide {
        _ if low => 248.,
        w if w < 1450. => 210.,
        w if w < 2500. => 236.,
        _ => 256.,
    };
    let away = folds(app, wide, cx.has_active_drag()).len();
    let across = if small { 4 } else { (app.mixer.channels.len() - away).max(1) };
    let each = (wide - RAIL - if small { 0. } else { master } - away as f32 * (FOLDED + 8.)) / across as f32 - 8.;
    let each = if beside { each.min(WIDEST) } else { each };
    let form = match each {
        e if e >= 208. => Form::Wide,
        e if e >= ROOMY => Form::Roomy,
        _ => Form::Tight,
    };
    // Where the histories of the mixes stand under the faders, those of the channels would push the faders together.
    let histories = tall && !beside && width == Width::Large;
    let lane = if histories || beside { 0. } else if tall { 96. } else if high >= 1100. && !small { 52. } else { 0. };
    // All eight in a row where each is still as wide as it is high.
    let row = if wide >= 1800. { 8 } else { 4 };
    let pad = if beside { 170. } else { 120. };
    let around = AROUND - if beside { UNDER } else { 0. } + lane + if tall { 90.0 + pad * (8 / row) as f32 } else { 0.0 };
    let shown = (app.state.apps.len(), app.state.listeners.len(), (app.mixer.channels.len(), away), not_on_call_mix(app).is_some());
    let less = app.mixer_fit.less((app.active_mix, shown), window);
    let fader = if small { 120. } else { (high - around - less).clamp(if low { 92. } else { 148. }, if beside { 760. } else { 580. }) };
    // In the Stream mix the faders take that line, so that a channel is as high as in the other mixes.
    let links = !low && !small && (app.active_mix != Mix::Stream || app.mixer.channels.iter().any(|c| c.send(Mix::Stream) == Send::Off));
    let fader = if links || low || small { fader } else { fader + LINK_LINE };
    let fit = Fit { fader, form, scale: small || each >= SCALED, master, lane, small, low, beside, links };
    let programs = programs(app, small || beside || histories, cx);
    if beside {
        // The histories take the height that the programs leave beside the faders.
        let side = div().flex().flex_col().flex_1().min_w_0().gap(px(10.)).child(programs.flex_none()).child(every_mix(app, true).flex_none().flex_grow_1());
        return div().size_full().child(
            page::column("mixer-page", None)
                .size_full()
                .child(head(app, false, cx).flex_none())
                .child(destinations(app, low, small, cx).flex_none())
                .child(console_beside(app, fit, side, cx).flex_none())
                .child(pads(app, pad, row, cx))
                .scrolls_with("mixer-page", &app.mixer_fit.scroll),
        );
    }
    let console = div().flex().flex_col().gap(px(10.)).child(destinations(app, low, small, cx)).child(console(app, fit, cx));
    if small {
        // With the height for both, what plays where comes before how loud.
        let page = page::stack().child(head(app, true, cx));
        return if high >= 900. { page.child(programs).child(console) } else { page.child(console).child(programs) };
    }
    let programs = if histories { div().flex().gap(px(16.)).child(programs.flex_1().min_w_0()).child(every_mix(app, true).flex_1().min_w_0()) } else { programs };
    div().flex().flex_col().gap(px(16.)).size_full().child(
        page::column("mixer-page", None)
            .flex_1()
            .min_h_0()
            .when(low, |s| s.gap(px(10.)))
            .child(head(app, false, cx).flex_none())
            .child(console.flex_none())
            .child(programs.flex_none())
            .when(tall, |s| s.child(pads(app, pad, row, cx)))
            .scrolls_with("mixer-page", &app.mixer_fit.scroll),
    )
}

fn pads(app: &MicApp, high: f32, across: u8, cx: &mut Context<MicApp>) -> Div {
    let head = div().flex().items_center().gap_3().child(title("Pads", 22.)).child(note("Keys 1 to 8").max_w_full().flex_1()).child(pads_view::stop(app, false, cx));
    panel().flex_none().child(head).child(pads_view::grid(app, high, across, false, false, cx))
}

/// Between these widths eight channels are too narrow to read, so one that nothing plays into folds away. In any other
/// window it only fades and keeps its place.
const FOLDS: std::ops::Range<f32> = 1280.0..1518.0;
/// A channel folded away.
const FOLDED: f32 = 72.0;

/// The channels to fold. One that a program played into, or that was clicked, stays open until the page is left.
fn folds(app: &MicApp, wide: f32, held: bool) -> std::collections::BTreeSet<String> {
    if !FOLDS.contains(&wide) {
        app.folded.borrow_mut().clear();
        return Default::default();
    }
    // Nothing moves under a hand that holds a fader.
    if held {
        return app.folded.borrow().clone();
    }
    let mut opened = app.opened.borrow_mut();
    let mut folded = std::collections::BTreeSet::new();
    for channel in &app.mixer.channels {
        let Source::Virtual(v) = channel.source else { continue };
        let key = channel.source.key();
        if app.state.apps.iter().any(|a| a.to == Some(v)) {
            opened.insert(key.clone());
        }
        // In a call this one holds the button that brings the callers in.
        if !opened.contains(&key) && !(v == Virtual::Chat && app.call.is_some()) {
            folded.insert(key);
        }
    }
    app.folded.replace(folded.clone());
    folded
}

/// A channel that nothing plays into: its name, and a click opens it.
fn folded(app: &MicApp, index: usize, cx: &mut Context<MicApp>) -> AnyElement {
    let channel = &app.mixer.channels[index];
    let (key, name) = (channel.source.key(), channel_name(app, channel));
    let (glyph, _) = source_look(&channel.source);
    let colour = theme::faded(theme::paint(channel.colour));
    let level = app.channel_meters.get(&key).map_or([SILENT; 2], |p| [p[0].level.max(p[1].level), p[0].held.max(p[1].held)]);
    div()
        .id(SharedString::from(format!("open-{index}")))
        .debug_selector(move || format!("open-{index}"))
        .role(Role::Button)
        .aria_label(format!("Open {name}"))
        .tab_index(0)
        .flex_none()
        .w(px(FOLDED))
        .flex()
        .flex_col()
        .items_center()
        .gap_2()
        .pb_2()
        .rounded_lg()
        .overflow_hidden()
        .bg(theme::panel())
        .cursor_pointer()
        .hover(|s| s.bg(theme::raised()))
        .focus_visible(|s| s.bg(theme::raised()))
        .tooltip(tip(format!("{name}: no program plays into it. It opens when one does, or with a click.")))
        .on_click(cx.listener(move |app, _, _, cx| {
            app.opened.borrow_mut().insert(key.clone());
            cx.notify();
        }))
        .child(div().w_full().h(px(34.)).flex().items_center().justify_center().bg(colour).child(icon(glyph, 18., theme::ink())))
        .child(title(name, 16.).max_w_full().px(px(4.)).truncate())
        .child(div().text_size(px(12.5)).line_height(px(15.)).text_color(theme::dim()).child("Nothing"))
        .child(led_column([level; 1], 120., 7.))
        .child(div().flex_1())
        .child(icon("plus", 18., theme::dim()))
        .into_any_element()
}

/// The last minute of each place the sound goes, under each other: who got the music, and who did not.
/// `grows` has them share the height they are given.
fn every_mix(app: &MicApp, grows: bool) -> Div {
    let lanes = shown_mixes(&app.mixer).into_iter().filter(|mix| app.mixer.output(*mix).enabled).map(|mix| {
        let (glyph, colour, _) = mix_look(mix);
        let dim = if app.mixer.output(mix).muted { 0.35 } else { 1. };
        let name = div().flex().flex_none().w(px(130.)).items_center().gap_2().child(icon(glyph, 18., colour)).child(title(mix_name(mix), 18.));
        let levels = app.lanes.borrow().get(&mix_lane(mix)).map(|m| m.levels()).unwrap_or_default();
        let box_id = format!("every-{mix:?}");
        let strip = div()
            .id(SharedString::from(box_id.clone()))
            .debug_selector(move || box_id)
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .px(px(5.))
            .py(px(3.))
            .rounded_sm()
            .bg(theme::well())
            .overflow_hidden()
            .child(wave(levels, colour.opacity(dim)).absolute().inset(px(3.)));
        let row = div().flex().flex_none().items_center().gap_3().child(name).child(strip);
        if grows { row.min_h(px(34.)).max_h(px(150.)).flex_grow_1() } else { row.h(px(40.)) }
    });
    let head = div().flex().items_baseline().gap_3().child(title("What each place got", 22.)).child(note("Last minute"));
    panel().child(head).children(lanes)
}

fn head(app: &MicApp, small: bool, cx: &mut Context<MicApp>) -> Div {
    let on = app.mixer.enabled;
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x(px(20.))
        .gap_y(px(8.))
        .child(title("Mixer", 26.))
        .child(if small {
            div().flex_1()
        } else {
            note("A different blend of your mic, programs and pads for every place the sound goes.").max_w_full().flex_1().min_w(px(200.))
        })
        .when(on, |s| {
            s.when(!small, |s| s.children(add_channel(app, "Add a channel", cx)))
                .when(!small, |s| s.child(div().flex_none().w(px(1.)).h(px(24.)).bg(theme::line())))
                .child(low_latency(app, cx))
                .child(reset(app, cx))
        })
        .child(toggle("mixer-power", if on { "Mixer on" } else { "Mixer off" }, on, on_rack(theme::live()), cx, |app, cx| {
            app.edit_mixer(cx, |m| m.enabled = !m.enabled)
        }))
}

/// The page while the mixer is off: what it is for, and that nothing is missing without it.
fn off(cx: &mut Context<MicApp>) -> Div {
    let reason = |glyph: &'static str, colour: Hsla, name: &'static str, story: &'static str| {
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(220.))
            .gap_2()
            .p_4()
            .rounded_lg()
            .bg(theme::raised())
            .child(icon(glyph, 30., colour))
            .child(title(name, 22.))
            .child(note(story))
    };
    panel()
        .p_6()
        .gap_5()
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_5()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w(px(280.))
                        .gap_1()
                        .child(title("The mixer is off, and calls do not need it", 28.))
                        .child(note("The XDM-100 works as a normal microphone. Turned on, the mixer adds its own microphones and channels to your sound settings.")),
                )
                .child(button("mixer-on", Some("power"), "Turn on the mixer", Look::Lit(theme::live()), cx, |app, _, cx| {
                    app.edit_mixer(cx, |m| m.enabled = true)
                })),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap_4()
                .child(reason("radio", theme::exciter(), "Stream", "OBS gets your voice, your game and your music, each as loud as you set it."))
                .child(reason("phone", theme::gate(), "Play sounds into a call", "Callers hear your music or your pads, and never their own voices back."))
                .child(reason("circle", theme::compressor(), "Record everything", "Your voice and what the computer plays, in one file or a file for each."))
                .child(reason("headphones", theme::phones(), "Hear your own blend", "Turn the game down in your ears while your viewers still hear it.")),
        )
}

/// The mixes to choose from.
fn destinations(app: &MicApp, low: bool, small: bool, cx: &mut Context<MicApp>) -> Div {
    let next = EXTRA.into_iter().find(|m| !app.mixer.output(*m).enabled);
    let more = next.filter(|_| app.mixer.output(Mix::Headphones1).enabled).map(|next| {
        button("add-headphones", Some("plus"), "", Look::Quiet, cx, move |app, _, cx| {
            app.edit_mixer(cx, |m| m.outputs.entry(next).or_default().enabled = true);
            app.active_mix = next;
            app.mix_chosen = true;
        })
        .h_auto()
        .tooltip(tip("Another pair of headphones on another device, such as a guest's, with a mix of its own."))
    });
    let mixes = shown_mixes(&app.mixer).into_iter().map(|mix| destination(app, mix, low, small, cx).into_any_element());
    div().flex().flex_wrap().gap_2().children(mixes.collect::<Vec<AnyElement>>()).children(more)
}

fn destination(app: &MicApp, mix: Mix, low: bool, small: bool, cx: &mut Context<MicApp>) -> impl IntoElement {
    let (glyph, colour, what) = mix_look(mix);
    let chosen = app.active_mix == mix;
    let output = app.mixer.output(mix);
    let live = output.enabled && !output.muted;
    let level = app.mix_meters.get(&mix).filter(|_| live).map_or([SILENT; 2], |p| {
        [p[0].level.max(p[1].level), p[0].held.max(p[1].held)]
    });
    let soft = if chosen { theme::ink() } else { theme::dim() };
    let names = if output.enabled { hear_it(app, mix) } else { vec![] };
    let missed = (mix == Mix::Chat && output.enabled).then(|| not_on_call_mix(app)).flatten();

    let warn = if chosen { theme::mix(theme::amber(), theme::ink(), 0.65) } else { theme::amber() };
    let (what, told): (SharedString, Hsla) = match (&missed, names.as_slice()) {
        (Some(name), _) => (format!("{name} hears the mic alone").into(), warn),
        (None, [name]) => (format!("{name} hears it").into(), soft),
        (None, []) if !output.enabled => ("Off. Open it to turn it on".into(), soft),
        (None, []) if output.enabled && matches!(mix, Mix::Stream | Mix::Chat) => ("No program uses it".into(), soft),
        _ => (what.into(), soft),
    };
    let reading = match level[1] {
        db if db > -0.1 => "Clip".to_owned(),
        db if db <= -60. => "−∞ dB".to_owned(),
        db => format!("{db:.0} dB").replace('-', "−"),
    };
    let id = format!("mix-{}", mix_name(mix).to_lowercase().replace(' ', "-"));
    div()
        .id(SharedString::from(id.clone()))
        .debug_selector(move || id)
        .role(Role::Tab)
        .aria_label(mix_name(mix))
        .aria_toggled(if chosen { Toggled::True } else { Toggled::False })
        .tab_index(0)
        .flex_1()
        .min_w(px(if small { 120. } else { 170. }))
        .flex()
        .flex_col()
        .gap(px(6.))
        .px(px(if small { 7. } else { 12. }))
        .py(px(if low || small { 6. } else { 9. }))
        .rounded_lg()
        .border_2()
        .border_color(if chosen { colour } else { gpui::transparent_black() })
        .cursor_pointer()
        .bg(if chosen { theme::cream() } else { theme::panel() })
        .text_color(if chosen { theme::ink() } else { theme::text() })
        .when(!chosen, |s| s.hover(|s| s.bg(theme::raised())))
        .focus_visible(|s| s.border_color(theme::text()))
        .on_click(cx.listener(move |app, _, _, cx| {
            app.active_mix = mix;
            app.mix_chosen = true;
            app.menu = None;
            cx.notify();
        }))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .when(!small, |s| s.child(icon(glyph, 20., if chosen { theme::ink() } else { colour })))
                .child(title(mix_name(mix), if small { 17. } else { 21. }).flex_1().min_w_0().truncate())
                .map(|s| match (output.enabled, output.muted) {
                    // What puts it right stands at the mix itself, beside the faders.
                    (true, _) if missed.is_some() => s.child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(3.))
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(warn)
                            .child(icon("triangle-alert", 13., warn))
                            .child("Mic only"),
                    ),

                    (false, _) => s.child(div().text_size(px(13.)).text_color(soft).child("Off")),
                    (true, true) => s.child(icon("volume-x", 18., if chosen { theme::ink() } else { theme::red() })),
                    // Lit only where the sound arrives somewhere.
                    (true, false) => s.child(lamp(!names.is_empty() || !matches!(mix, Mix::Stream | Mix::Chat), theme::live(), 13.)),
                }),
        )
        .when(!small, |s| s.child(div().text_size(px(13.5)).line_height(px(16.)).text_color(told).truncate().child(what.clone())))
        .when(small, |s| s.tooltip(tip(what.to_string())))
        .child(
            div().flex().items_center().gap_1()
                .child(led_row(level[0], level[1]).flex_1().min_w_0())
                .when(live, |s| s.child(
                    title(reading, 14.)
                        .flex_none().w(px(45.)).text_right()
                        .text_color(if level[1] > -0.1 && !chosen { theme::red() } else if chosen { theme::ink() } else { theme::text() }),
                )),
        )
}

/// The faders of the chosen mix, and at the end its own.
fn console(app: &MicApp, fit: Fit, cx: &mut Context<MicApp>) -> Div {
    let mut row = div().flex_1().min_w_0().gap_2().map(|s| if fit.small { s.grid().grid_cols(4) } else { s.flex().flex_wrap() });
    for index in 0..app.mixer.channels.len() {
        let away = app.folded.borrow().contains(&app.mixer.channels[index].source.key());
        row = row.child(if away && !fit.small { folded(app, index, cx) } else { strip(app, index, fit, cx).into_any_element() });
    }
    if fit.small {
        row = row.children(add_channel(app, "Add", cx).map(add_box));
    }
    // Above the channels in a small window, and one compact row so they stay in sight.
    let master = master(app, if fit.small { Fit { fader: 104., ..fit } } else { fit }, cx);
    if fit.small {
        return div().flex().flex_col().gap_2().child(master).child(row);
    }
    div().flex().items_stretch().gap_2().child(row).child(master)
}

/// The same with `side` on the right of it.
fn console_beside(app: &MicApp, fit: Fit, side: Div, cx: &mut Context<MicApp>) -> Div {
    let strips = (0..app.mixer.channels.len()).map(|index| strip(app, index, fit, cx)).collect::<Vec<_>>();
    div().flex().items_stretch().gap_2().children(strips).child(master(app, fit, cx)).child(side)
}

/// The numbers under a fader: where it stands, and beside it the loudest moment of its meter.
fn numbers(control: Control, value: Option<f64>, peaks: [[f32; 2]; 2], cx: &mut Context<MicApp>) -> Div {
    let held = peaks[0][1].max(peaks[1][1]);
    let peak = match held {
        _ if value.is_none() || held <= -60.0 => String::new(),
        // Nothing is louder than 0 dB, so what comes this near was cut off.
        h if h > -0.1 => "clipped".into(),
        h => format!("peak {h:.0}").replace('-', "\u{2212}"),
    };
    let colour = match held {
        h if h > -3.0 => theme::red(),
        h if h > -6.0 => theme::amber(),
        _ => theme::dim(),
    };
    div().flex().flex_col().items_center().child(value_under(control, value, cx)).child(
        div()
            .id("peak")
            .h(px(16.))
            .text_size(px(13.))
            .line_height(px(16.))
            .text_color(colour)
            .child(peak)
            .tooltip(tip("The loudest moment just now, in dB, before the fader")),
    )
}

/// The number under a fader. A click lets you type it, as under a dial.
fn value_under(control: Control, value: Option<f64>, cx: &mut Context<MicApp>) -> AnyElement {
    let text = title(value.map_or("Left out".into(), |v| format(&FADER, v)), 18.);
    let Some(value) = value else { return text.text_color(theme::dim()).into_any_element() };
    text.id("value")
        .debug_selector(move || format!("{control:?}-value"))
        .px_1()
        .rounded_sm()
        .cursor_text()
        .hover(|s| s.bg(theme::raised()))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(cx.listener(move |app, event: &ClickEvent, window, cx| app.type_value(control, value, event.position(), window, cx)))
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn faders(control: Control, value: Option<f64>, peaks: [[f32; 2]; 2], colour: Hsla, numbers: bool, fit: Fit, cx: &mut Context<MicApp>) -> Div {
    div()
        .flex()
        .flex_none()
        .justify_center()
        .gap(px(6.))
        .when(numbers, |s| s.child(fader_scale(fit.fader)))
        .child(fader(control, value, colour, fit.fader, cx))
        .child(led_column(peaks, fit.fader, if matches!(control, Control::MixLevel(_)) && fit.master > 230. && !fit.low && !fit.small { 16. } else { 7. }))
}

fn strip(app: &MicApp, index: usize, fit: Fit, cx: &mut Context<MicApp>) -> Div {
    let channel = &app.mixer.channels[index];
    let mix = app.active_mix;
    let source = channel.source.clone();
    let name = channel_name(app, channel);
    let (glyph, what) = source_look(&source);
    let colour = theme::paint(channel.colour);
    let send = channel.send(mix);
    let included = send != Send::Off;
    let peaks = app
        .channel_meters
        .get(&source.key())
        .map_or([[SILENT; 2]; 2], |sides| sides.map(|p| [p.level, p.held]));
    let value = app.fader(index);
    let (muted, listen) = (channel.muted, channel.listen);
    let removable = source != Source::Xdm100;
    let playing: Vec<_> = match &source {
        Source::Virtual(v) => app.state.apps.iter().filter(|a| a.to == Some(*v)).map(|a| a.name.clone()).collect(),
        _ => Vec::new(),
    };
    // Nothing plays into it, so it does not look as if it did anything.
    let idle = matches!(source, Source::Virtual(_)) && playing.is_empty();

    let head = div()
        .flex()
        .items_center()
        .gap_2()
        .px_3()
        .py(px(7.))
        .rounded_t_lg()
        .bg(if included && !muted && !idle { colour } else { theme::faded(colour) })
        .text_color(theme::ink())
        .when(fit.form != Form::Tight, |s| s.child(icon(glyph, 18., theme::ink())))
        .child(title(name.clone(), 20.).flex_1().min_w_0().truncate())
        .when(removable, |s| {
            let source = source.clone();
            s.child(
                div()
                    .id(SharedString::from(format!("remove-{index}")))
                    .debug_selector(move || format!("remove-{index}"))
                    .role(Role::Button)
                    .aria_label(format!("Remove {name}"))
                    .tab_index(0)
                    .p(px(2.))
                    .rounded_sm()
                    .cursor_pointer()
                    .hover(|s| s.bg(theme::ink().opacity(0.18)))
                    .focus_visible(|s| s.bg(theme::ink().opacity(0.3)))
                    .tooltip(tip("Remove this channel. You can add it back."))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        let source = source.clone();
                        app.edit_mixer(cx, |m| m.channels.retain(|c| c.source != source))
                    }))
                    .child(icon("x", 14., theme::ink())),
            )
        });

    let tight = fit.form == Form::Tight;
    // Two words fit beside each other in the narrowest channel when they are a little smaller.
    let key = |key: Stateful<Div>| key.flex_1().min_w_0().px(px(2.)).when(tight, |s| s.text_size(px(12.5)));
    let keys = div()
        .flex()
        .gap_1()
        .when(!included && !muted && !listen, |s| s.opacity(0.45))
        .child(
            key(button(
                format!("mute-{index}"),
                None,
                if muted { "Muted" } else { "Mute" },
                if muted { Look::Lit(theme::red()) } else { Look::Quiet },
                cx,
                move |app, _, cx| {
                    app.edit_mixer(cx, |m| {
                        if let Some(c) = m.channels.get_mut(index) {
                            c.muted = !c.muted;
                        }
                    })
                },
            ))
            .tooltip(tip("Mute this channel in every mix")),
        )
        .child(
            key(button(
                format!("listen-{index}"),
                None,
                "Listen",
                if listen { Look::Lit(theme::amber()) } else { Look::Quiet },
                cx,
                move |app, _, cx| {
                    app.edit_mixer(cx, |m| {
                        if let Some(c) = m.channels.get_mut(index) {
                            c.listen = !c.listen;
                        }
                    })
                },
            ))
            .tooltip(tip("Listen to only this channel in your own speakers and headphones")),
        );
    let linked = matches!(send, Send::Linked(_));
    let link = if !included && echoes(&source, mix) {
        Some(
            div().id(format!("no-echo-{index}")).debug_selector(move || format!("no-echo-{index}")).w_full().h(px(LINK_LINE - 8.)).flex().items_center().justify_center()
                .text_size(px(12.5)).text_color(theme::dim()).whitespace_nowrap().child("Locked")
                .tooltip(tip("Callers would hear their own voices, so this channel stays out of what they get.")),
        )
    } else if !included {
        let label = if tight { "Put back".to_owned() } else { format!("Put back in {}", mix_name(mix)) };
        Some(
            button(format!("put-back-{index}"), Some("plus"), label, Look::Quiet, cx, move |app, _, cx| {
                app.edit_mixer(cx, |m| {
                    let Some(c) = m.channels.get_mut(index) else { return };
                    c.sends.remove(&mix);
                    if c.send(mix) == Send::Off {
                        c.sends.insert(mix, Send::Linked(0.0));
                    }
                })
            })
            .w_full()
            .h(px(LINK_LINE - 8.))
            .min_h(px(LINK_LINE - 8.))
            .py_0()
            .px_2()
            .text_size(px(12.5))
            .tooltip(tip(format!("Put this channel back in the {} mix.", mix_name(mix)))),
        )
    } else if mix != Mix::Stream {
        let id = format!("link-{index}");
        Some(
            div()
                .id(SharedString::from(id.clone()))
                .debug_selector(move || id)
                .role(Role::Button)
                .tab_index(0)
                .h(px(LINK_LINE - 8.))
                .flex()
                .items_center()
                .gap(px(5.))
                .rounded_sm()
                .cursor_pointer()
                .bg(theme::well())
                .text_size(px(13.))
                .text_color(theme::text())
                .hover(|s| s.bg(theme::raised()))
                .focus_visible(|s| s.bg(theme::raised()))
                .child(icon(if linked { "link" } else { "unlink" }, 14., mix_look(mix).1))
                .child(if linked { "As Stream" } else { "Own level" })
                .on_click(cx.listener(move |app, _, _, cx| {
                    let level = app.fader(index).unwrap_or(0.0);
                    app.edit_mixer(cx, |m| {
                        if let Some(c) = m.channels.get_mut(index) {
                            let to = if linked { Send::Unlinked(level) } else { Send::Linked(0.0) };
                            c.sends.insert(mix, to);
                        }
                    })
                }))
                .w_full()
                .justify_center()
                .tooltip(tip(if linked {
                    "Moves together with the Stream fader. Click to give it its own level here."
                } else {
                    "Has its own level here. Click to follow the Stream fader again."
                })),
        )
    } else {
        None
    };

    // An unrouted call program can be pulled straight into Callers.
    let unrouted_call = (source == Source::Virtual(Virtual::Chat) && playing.is_empty()).then(|| {
        let name = app.state.apps.iter().find_map(|a| {
            (a.to.is_none()
                && (app.state.listeners.iter().any(|l| l.name == a.name)
                    || app.call.as_ref().is_some_and(|c| c.app == a.name)))
                .then(|| a.name.clone())
        })?;
        let ids: Vec<u32> = app.state.apps.iter().filter(|a| a.to.is_none() && a.name == name).map(|a| a.id).collect();
        Some((name, ids))
    }).flatten();
    let cap_h = if fit.low || fit.small { 22. } else { 34. };
    let caption = if let Some((call_name, ids)) = unrouted_call {
        let label = format!("Put {call_name} here");
        // Nothing says which of its sounds is the call.
        let all = if ids.len() > 1 { format!(" It plays {} sounds now, and all of them move.", ids.len()) } else { String::new() };
        div()
            .w_full()
            .h(px(cap_h))
            .flex()
            .items_center()
            .justify_center()
            .child(
                button(format!("put-here-{index}"), None, label, Look::Quiet, cx, move |app, _, cx| {
                    for id in &ids {
                        if let Some(stream) = app.state.apps.iter_mut().find(|a| a.id == *id) {
                            stream.to = Some(Virtual::Chat);
                        }
                        app.send(Request::RouteApp { id: *id, to: Some(Virtual::Chat) });
                    }
                    cx.notify();
                })
                .h(px(if fit.low || fit.small { 22. } else { 26. }))
                .min_h(px(22.))
                .py_0()
                .px_2()
                .text_size(px(12.5))
                .tooltip(tip(format!("Send {call_name} into this channel so this fader controls how loud you hear it.{all}"))),
            )
    } else {
        let caption = if idle { "No program".to_owned() } else if playing.is_empty() { what.to_owned() } else { playing.join(", ") };
        div()
            .w_full()
            .h(px(cap_h))
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(13.))
            .line_height(px(17.))
            .overflow_hidden()
            .text_color(if playing.is_empty() { theme::dim() } else { theme::text() })
            .child(div().w_full().text_center().when(fit.low || fit.small, |s| s.truncate()).child(caption))
    };
    // Keep the source colour in the heading and mark a separate mix on its faders.
    let stripe = if mix == Mix::Stream { colour } else { mix_look(mix).1 };
    let faders = faders(Control::Fader(index), value, peaks, stripe, fit.scale, fit, cx).when(!included || idle, |s| s.opacity(0.45));
    let numbers = numbers(Control::Fader(index), value, peaks, cx).when(idle, |s| s.opacity(0.5));
    let keys = keys.when(idle && !muted && !listen, |s| s.opacity(0.5));
    // Its place stays in the Stream mix, so that the faders are as long in every mix.
    let link_row = (mix != Mix::Stream || !included || fit.links).then(|| div().w_full().h(px(LINK_LINE - 8.)).children(link));
    let body = div().flex().flex_col().gap_2().px(px(if tight { 8. } else { 12. })).py(px(10.));
    let body = body.items_center()
        .child(caption)
        .child(faders)
        .child(numbers)
        .child(keys.w_full())
        .children(link_row)
        .child(div().text_size(px(13.)).line_height(px(15.)).text_color(theme::dim())
            .when(echoes(&channel.source, Mix::Chat), |s| s.debug_selector(move || format!("echo-reason-{index}")))
            .child(if echoes(&channel.source, Mix::Chat) { "A call would echo" } else { "Goes to" }))
        .child(goes_to(app, index, fit, cx).when(idle, |s| s.opacity(0.6)))
        .when(fit.lane > 0., |s| s.child(lane(app, index, fit.lane)));
    div()
        .flex_1()
        .flex()
        .flex_col()
        // The last line of many channels does not stretch one over the whole width.
        .when(fit.beside, |s| s.flex_none().w(px(WIDEST)))
        .map(|s| if fit.small { s.min_w_0() } else { s.min_w(px(if tight { 104. } else { ROOMY })) })
        .rounded_lg()
        .bg(theme::panel())
        .child(head)
        .child(body)
}

/// What callers say must not go back to them: they would hear themselves a moment later. So this app does not offer it,
/// and only takes it out where an older setting has it.
fn echoes(source: &Source, mix: Mix) -> bool {
    *source == Source::Virtual(Virtual::Chat) && mix == Mix::Chat
}

/// A key with a name for every mix this channel can be in. A click takes it out or puts it back.
fn goes_to(app: &MicApp, index: usize, Fit { form, .. }: Fit, cx: &mut Context<MicApp>) -> Div {
    let channel = &app.mixer.channels[index];
    let wide = form == Form::Wide;
    let mixes: Vec<Mix> = shown_mixes(&app.mixer).into_iter().filter(|mix| app.mixer.output(*mix).enabled).collect();
    let high = 28.;
    let mut keys = div().w_full().gap(px(4.)).grid().grid_cols(2);
    for mix in mixes {
        let (glyph, colour, _) = mix_look(mix);
        let on = channel.send(mix) != Send::Off;
        let id = format!("send-{index}-{}", mix_name(mix).to_lowercase().replace(' ', "-"));
        let echo = !on && echoes(&channel.source, mix);
        let what = if on { format!("In the {} mix. Click to leave it out.", mix_name(mix)) } else if echo { "Callers would hear their own voices.".to_owned() } else { format!("Not in the {} mix. Click to put it in.", mix_name(mix)) };
        // The names in the narrowest channels, where the whole one does not fit.
        let name = match mix {
            Mix::Recording => "Record",
            Mix::Monitor => "Speakers",
            Mix::Headphones1 => "Phones",
            Mix::Headphones2 => "Phones 2",
            Mix::Headphones3 => "Phones 3",
            Mix::Headphones4 => "Phones 4",
            _ => mix_name(mix),
        };
        let text = if on { theme::text() } else { theme::dim().opacity(0.85) };
        keys = keys.child(
            div()
                .id(SharedString::from(id.clone()))
                .debug_selector(move || id)
                .role(Role::Switch)
                .aria_label(format!("In the {} mix", mix_name(mix)))
                .aria_toggled(if on { Toggled::True } else { Toggled::False })
                .tab_index(0)
                .relative()
                .min_w_0()
                .h(px(high))
                .flex()
                .items_center()
                .justify_center().gap(px(if wide { 4. } else { 3. }))
                .rounded_sm()
                .overflow_hidden()
                .cursor_pointer()
                // Three states that also differ without a colour: a tick, a dashed empty box, and a lock. Only the mix
                // that is being set is filled.
                .bg(match (on, mix == app.active_mix) {
                    (true, true) => theme::mix(theme::raised(), colour, 0.42),
                    _ if echo => theme::raised().opacity(0.5),
                    _ => gpui::transparent_black(),
                })
                .border_1()
                .when(!on && !echo, |s| s.border_dashed())
                .border_color(if on { colour.opacity(0.75) } else if echo { gpui::transparent_black() } else { theme::line() })
                .font_family(theme::LABEL)
                .font_weight(FontWeight::SEMIBOLD)
                .text_size(px(match form { Form::Tight => 12., Form::Roomy => 13., Form::Wide => 14. }))
                .text_color(text)
                .hover(|s| s.border_color(theme::dim()))
                .focus_visible(|s| s.border_color(theme::text()))
                .tooltip(tip(what))
                .on_click(cx.listener(move |app, _, _, cx| {
                    if echo {
                        return;
                    }
                    app.edit_mixer(cx, |m| {
                        let Some(c) = m.channels.get_mut(index) else { return };
                        if on {
                            c.sends.insert(mix, Send::Off);
                            return;
                        }
                        // Back to where it was made to be. Where that is outside, it follows the Stream fader.
                        c.sends.remove(&mix);
                        if c.send(mix) == Send::Off {
                            c.sends.insert(mix, Send::Linked(0.0));
                        }
                    })
                }))
                .map(|s| match (on, echo) {
                    (true, _) => s.child(icon("check", if wide { 14. } else { 11. }, colour).flex_none()),
                    (_, true) => s.child(icon("lock", if form == Form::Tight { 11. } else { 13. }, text).flex_none()),
                    _ if wide => s.child(icon(glyph, 14., text).flex_none()),
                    _ => s,
                })
                .child(div().min_w_0().truncate().child(name)),
        );
    }
    keys
}

/// The chosen mix as a whole: how loud, where it plays, and silence.
fn master(app: &MicApp, fit: Fit, cx: &mut Context<MicApp>) -> Div {
    let mix = app.active_mix;
    let (glyph, _, _) = mix_look(mix);
    let output = app.mixer.output(mix);
    let (enabled, muted) = (output.enabled, output.muted);
    let peaks = app
        .mix_meters
        .get(&mix)
        .filter(|_| enabled && !muted)
        .map_or([[SILENT; 2]; 2], |sides| sides.map(|p| [p.level, p.held]));
    let head = div()
        .flex()
        .items_center()
        .gap_2()
        .px_3()
        .py(px(7.))
        .rounded_t_lg()
        .bg(if enabled && !muted { theme::cream() } else { theme::faded(theme::cream()) })
        .text_color(theme::ink())
        .child(icon(glyph, 18., theme::ink()))
        .child(title(format!("{} mix", mix_name(mix)), 20.).flex_1().min_w_0().truncate())
        .child(div().id("mix-story").child(icon("info", 16., theme::ink())).tooltip(tip(mix_story(mix))));
    let power = toggle(
        "mix-enabled",
        if enabled { "Mix on" } else { "Mix off" },
        enabled,
        on_rack(theme::live()),
        cx,
        move |app, cx| {
            app.edit_mixer(cx, |m| {
                let output = m.outputs.entry(mix).or_default();
                output.enabled = !output.enabled;
            });
            if EXTRA.contains(&mix) {
                app.active_mix = Mix::Headphones1;
                app.mix_chosen = true;
            }
        },
    )
    .tooltip(tip("Off, this mix is not there at all: programs cannot choose it. To silence it for a moment, mute it."));
    let mute = enabled.then(|| {
        button(
            "mix-mute",
            Some("volume-x"),
            if muted { "Mix muted" } else { "Mute mix" },
            if muted { Look::Lit(theme::red()) } else { Look::Quiet },
            cx,
            move |app, _, cx| {
                app.edit_mixer(cx, |m| {
                    let output = m.outputs.entry(mix).or_default();
                    output.muted = !output.muted;
                })
            },
        )
        .tooltip(tip("The mix stays there, and whoever hears it hears silence until you press this again."))
    });
    let link_all = (enabled && mix != Mix::Stream && app.mixer.channels.iter().any(|c| own_level(c, mix))).then(|| {
        button("link-all", Some("link"), "All as Stream", Look::Quiet, cx, move |app, _, cx| {
            app.edit_mixer(cx, |m| {
                for c in m.channels.iter_mut().filter(|c| own_level(c, mix)) {
                    c.sends.insert(mix, Send::Linked(0.0));
                }
            })
        })
        .tooltip(tip("Every fader you set here follows the Stream mix again. What is left out stays out."))
    });
    let control = Control::MixLevel(mix);
    let level = enabled.then_some(output.level);
    let readout = match level {
        Some(_) => numbers(control, level, peaks, cx),
        None => div().flex().flex_col().items_center().child(title("Off", 18.).text_color(theme::dim())),
    };
    if fit.small {
        let mut details = div().flex().flex_wrap().items_center().gap_2().flex_1().min_w_0()
            .child(power)
            .children(mute);
        if enabled {
            if mix.is_output() {
                details = details.child(playback_device(app, mix, cx)).child(hears(app, mix, cx));
            }
            if matches!(mix, Mix::Chat | Mix::Stream) {
                details = details.child(heard_by(app, mix, fit.low, cx));
            }
            if mix == Mix::Recording {
                details = details.child(
                    toggle("auto-level", "Even loudness", app.mixer.auto_level, on_rack(theme::live()), cx, |app, cx| {
                        app.edit_mixer(cx, |m| m.auto_level = !m.auto_level)
                    })
                    .tooltip(tip("Makes finished recordings a normal loudness.")),
                );
            }
            details = details.children(link_all);
        }
        return div()
            .flex_none()
            .w_full()
            .flex()
            .flex_col()
            .rounded_lg()
            .bg(theme::raised())
            .child(head)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .px_3()
                    .py_2()
                    .child(faders(control, level, peaks, mix_look(mix).1, false, fit, cx).when(!enabled, |s| s.opacity(0.45)))
                    .child(readout.flex_none())
                    .child(details),
            );
    }
    if fit.low {
        let mut tools = div().flex().flex_col().flex_1().min_w_0().gap_2().child(power).children(mute);
        if enabled {
            if mix.is_output() {
                tools = tools.child(playback_device(app, mix, cx)).child(hears(app, mix, cx));
            }
            if matches!(mix, Mix::Chat | Mix::Stream) {
                tools = tools.child(heard_by(app, mix, fit.low, cx));
            }
            if mix == Mix::Recording {
                tools = tools.child(
                    toggle("auto-level", "Even loudness", app.mixer.auto_level, on_rack(theme::live()), cx, |app, cx| {
                        app.edit_mixer(cx, |m| m.auto_level = !m.auto_level)
                    })
                    .tooltip(tip("Makes finished recordings a normal loudness.")),
                );
            }
            tools = tools.children(link_all);
        }
        return div()
            .flex_none()
            .w(px(fit.master))
            .flex()
            .flex_col()
            .rounded_lg()
            .bg(theme::raised())
            .child(head)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .gap_3()
                    .p_3()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_none()
                            .items_center()
                            .gap_2()
                            .pt(px(28.))
                            .child(faders(control, level, peaks, mix_look(mix).1, true, fit, cx).when(!enabled, |s| s.opacity(0.45)))
                            .child(readout),
                    )
                    .child(tools),
            );
    }
    let mut extras = div().flex().flex_col().w_full().gap_2();
    if enabled {
        if mix.is_output() {
            extras = extras.child(playback_device(app, mix, cx)).child(hears(app, mix, cx));
        }
        if matches!(mix, Mix::Chat | Mix::Stream) {
            extras = extras.child(heard_by(app, mix, fit.low, cx));
        }
        if mix == Mix::Recording {
            extras = extras.child(
                toggle("auto-level", "Even loudness", app.mixer.auto_level, on_rack(theme::live()), cx, |app, cx| {
                    app.edit_mixer(cx, |m| m.auto_level = !m.auto_level)
                })
                .tooltip(tip("Makes finished recordings a normal loudness.")),
            );
        }
        extras = extras.children(link_all);
    }
    let colour = mix_look(mix).1.opacity(if enabled && !muted { 1.0 } else { 0.35 });
    // Beside it stand the histories of all the mixes, and one of them is this one.
    let lane = (fit.lane > 0. && !fit.beside).then(|| {
        last_minute(app, "lane-mix".into(), &mix_lane(mix), colour, fit.lane)
            .tooltip(tip("How loud this whole mix was over the last minute. Now is on the right."))
    });
    let cap_h = if fit.low { 22. } else { 34. };
    let cap_text = if mix == Mix::Stream { "Sets the other mixes" } else if mix == Mix::Chat && not_on_call_mix(app).is_some() { "What a call would hear" } else { mix_look(mix).2 };
    let caption = div()
        .w_full()
        .h(px(cap_h))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(13.))
        .line_height(px(17.))
        .text_color(theme::dim())
        .child(div().w_full().text_center().when(fit.low, |s| s.truncate()).child(cap_text));
    div()
        .flex_none()
        .w(px(fit.master))
        .flex()
        .flex_col()
        .rounded_lg()
        .bg(theme::raised())
        .child(head)
        .child(
            div()
                .flex()
                .flex_1()
                .flex_col()
                .items_center()
                .gap_2()
                .px_3()
                .py(px(10.))
                .child(caption)
                .child(faders(control, level, peaks, mix_look(mix).1, true, fit, cx).when(!enabled, |s| s.opacity(0.45)))
                .child(readout)
                .child(div().w_full().flex().flex_wrap().items_center().justify_between().gap_1().child(power).children(mute))
                .child(extras)
                .child(div().flex_1())
                .children(lane),
        )
}

/// Who gets a mix that programs pick as their microphone.
fn heard_by(app: &MicApp, mix: Mix, low: bool, cx: &mut Context<MicApp>) -> Div {
    let names = hear_it(app, mix);
    let small = |words: String| div().text_size(px(13.5)).line_height(px(18.)).text_color(theme::dim()).child(words);
    let block = div().flex().flex_col().items_start().gap_2().child(div().text_size(px(13.)).text_color(theme::dim()).child("Heard by"));
    if !names.is_empty() {
        return block.children(names.into_iter().map(|name| {
            div().flex().items_center().gap_2().child(lamp(true, theme::live(), 10.)).child(div().min_w_0().font_weight(FontWeight::SEMIBOLD).child(name))
        }));
    }
    let missed = not_on_call_mix(app);
    let nobody = || div().font_weight(FontWeight::SEMIBOLD).child("No app");
    match (mix, missed) {
        // Which program is there, what it really hears, and the button that changes it, in one place at every size.
        (Mix::Chat, Some(name)) => div().debug_selector(|| "call-unheard-mix".into()).flex().flex_col().items_start().gap(px(if low { 4. } else { 6. }))
            .child(div().flex().items_center().gap_2().child(lamp(true, theme::amber(), 10.)).child(div().min_w_0().font_weight(FontWeight::SEMIBOLD).child(name)))
            .child(small("Hears your mic alone, not this mix.".into()))
            .children(give_call_mix(app, "give-call-mix", |name| if low { "Use this mix".to_owned() } else { format!("Use this mix in {name}") }, cx).map(|s| s.px_2().text_size(px(13.)))),
        (Mix::Chat, None) => block.child(nobody()).child(small("In the call's settings, choose \"Mixer: Call microphone\".".into())),
        _ => block.child(nobody()).child(small("In OBS, choose \"Mixer: Stream microphone\".".into())),
    }
}

fn playback_device(app: &MicApp, mix: Mix, cx: &mut Context<MicApp>) -> Div {
    let chosen = app.mixer.output(mix).device;
    let usual = if mix == Mix::Headphones1 {
        "The socket on the XDM-100"
    } else {
        "Your default speakers"
    };
    let outputs = app.state.devices.outputs.clone();
    let mut items = vec![(SharedString::from(usual), chosen.is_none())];
    items.extend(
        outputs
            .iter()
            .map(|d| (d.description.clone().into(), chosen.as_ref() == Some(&d.name))),
    );
    let shown = chosen.as_ref().map_or(usual.into(), |node| device_name(app, node));
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(div().text_size(px(13.)).text_color(theme::dim()).child("Plays on"))
        .child(menu(app, "mix-device", shown, items, cx, move |app, i, cx| {
            let device = i.checked_sub(1).and_then(|i| outputs.get(i)).map(|d| d.name.clone());
            app.edit_mixer(cx, |m| m.outputs.entry(mix).or_default().device = device);
        }))
}

/// Which mix a person listening here hears.
fn hears(app: &MicApp, mix: Mix, cx: &mut Context<MicApp>) -> Div {
    let now = app.mixer.hears.get(&mix).copied().unwrap_or(mix);
    let others: Vec<Mix> = std::iter::once(mix)
        .chain([Mix::Stream, Mix::Chat, Mix::Recording].into_iter().filter(|m| *m != mix))
        .collect();
    let label = |other: Mix| -> SharedString {
        if other == mix {
            "Its own mix".into()
        } else {
            format!("The {} mix", mix_name(other)).into()
        }
    };
    let items = others.iter().map(|m| (label(*m), *m == now)).collect();
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(div().text_size(px(13.)).text_color(theme::dim()).child("You hear"))
        .child(menu(app, "mix-hears", label(now), items, cx, move |app, i, cx| {
            let to = others[i];
            app.edit_mixer(cx, |m| {
                if to == mix {
                    m.hears.remove(&mix);
                } else {
                    m.hears.insert(mix, to);
                }
            });
        }))
}

/// What can still have a fader: another mic, the pads, or a kind of program.
fn add_channel(app: &MicApp, label: &'static str, cx: &mut Context<MicApp>) -> Option<Div> {
    let mics = app.mixer.channels.iter().filter(|c| c.source.is_mic()).count();
    let mut found: Vec<(Source, SharedString)> = Virtual::ALL
        .into_iter()
        .map(|v| (Source::Virtual(v), virtual_name(v).into()))
        .collect();
    found.push((Source::Pads, "Pads".into()));
    if mics < MAX_MICS {
        found.extend(
            app.state
                .devices
                .inputs
                .iter()
                .map(|d| (Source::Mic(d.name.clone()), format!("Mic: {}", d.description).into())),
        );
    }
    found.retain(|(source, _)| app.mixer.channel(source).is_none());
    if found.is_empty() {
        return None;
    }
    let items = found.iter().map(|(_, label)| (label.clone(), false)).collect();
    let sources: Vec<Source> = found.into_iter().map(|(source, _)| source).collect();
    Some(menu(app, "add-channel", label, items, cx, move |app, i, cx| {
        let source = sources[i].clone();
        app.edit_mixer(cx, |m| m.channels.push(Channel::new(source)));
    }))
}

/// The free place at the end of the rows of a small window.
fn add_box(menu: Div) -> Div {
    div()
        .flex_none()
        .min_w_0()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap_3()
        .p_3()
        .rounded_lg()
        .border_1()
        .border_dashed()
        .border_color(theme::line())
        .child(icon("plus", 26., theme::dim()))
        .child(note("Another mic, or a fader for a kind of program.").text_center().text_size(px(13.)))
        .child(menu)
}

/// A minute of half seconds, the newest on the right.
pub(crate) fn wave(levels: Vec<f32>, colour: Hsla) -> Canvas<()> {
    canvas(|_, _, _| (), move |area, (), window, _| {
        let pitch = area.size.width / HALVES as f32;
        let wide = (pitch - px(if pitch > px(3.) { 1.5 } else { 0.6 })).max(px(1.));
        for i in 0..HALVES {
            let db = levels.iter().rev().nth(i).copied().unwrap_or(SILENT);
            let tall = (area.size.height * 0.92 * ((db + 60.0) / 60.0).clamp(0.0, 1.0)).max(px(1.));
            let from = point(area.right() - pitch * (i + 1) as f32, area.center().y - tall / 2.0);
            let old = 1.0 - 0.55 * i as f32 / HALVES as f32;
            window.paint_quad(fill(Bounds::new(from, size(wide, tall)), colour.opacity(colour.a * old)).corner_radii(px(1.)));
        }
    })
}

/// A channel over the last minute, to see who was too loud and who could not be heard.
fn lane(app: &MicApp, index: usize, high: f32) -> Stateful<Div> {
    let channel = &app.mixer.channels[index];
    let colour = theme::paint(channel.colour).opacity(if channel.muted { 0.35 } else { 1.0 });
    last_minute(app, format!("lane-{index}"), &channel.source.key(), colour, high)
        .tooltip(tip("How loud this channel was over the last minute, before its fader. Now is on the right."))
}

fn last_minute(app: &MicApp, id: String, key: &str, colour: Hsla, high: f32) -> Stateful<Div> {
    let levels = app.lanes.borrow().get(key).map(|m| m.levels()).unwrap_or_default();
    div()
        .id(SharedString::from(id.clone()))
        .debug_selector(move || id)
        .flex()
        .flex_col()
        .flex_none()
        .w_full()
        .h(px(high))
        .px(px(5.))
        .pb(px(3.))
        .rounded_sm()
        .bg(theme::well())
        .overflow_hidden()
        .child(div().flex_none().text_size(px(12.)).line_height(px(17.)).text_color(theme::dim()).child("Last minute"))
        .child(div().relative().flex_1().min_h_0().child(wave(levels, colour).absolute().size_full()))
}

/// Whether the user gave the channel its own level in a mix. A mic has one in a recording by itself.
fn own_level(channel: &Channel, mix: Mix) -> bool {
    matches!(channel.sends.get(&mix), Some(Send::Unlinked(_)))
}

/// The programs that use the mic, and those that play.
fn programs(app: &MicApp, small: bool, cx: &mut Context<MicApp>) -> Div {
    let half = |name: &'static str, tells: &'static str, list: Div| {
        let head = div().flex().flex_wrap().items_baseline().gap_x_3().child(title(name, 22.)).child(note(tells).flex_1().min_w(px(180.)));
        div().flex().flex_col().flex_1().min_w_0().gap_2().child(head).child(list)
    };
    panel()
        .when(!small, |s| s.flex_row())
        .gap(px(if small { 18. } else { 32. }))
        .child(half("Programs that use your mic", "Each hears your sound alone, or a whole mix.", mic_view::hearers(app, cx)))
        .child(half("Programs playing now", "Outside the mixer, they play on your speakers alone.", playing(app, cx)))
}

/// The programs making sound now, each with the channel it plays into.
fn playing(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    let mut channels: Vec<(Option<Virtual>, SharedString)> = vec![(None, "Not in the mixer".into())];
    channels.extend(app.mixer.channels.iter().filter_map(|c| match c.source {
        Source::Virtual(v) => Some((Some(v), channel_name(app, c))),
        _ => None,
    }));
    let mut list = div().flex().flex_wrap().gap_2();
    for stream in &app.state.apps {
        let id = stream.id;
        // Some programs give the whole path of the file they play.
        let media = if stream.media.starts_with('/') { stream.media.rsplit('/').next().unwrap_or_default() } else { &stream.media };
        let quiet = media.is_empty() || media == stream.name;
        let to = channels.iter().find(|(v, _)| *v == stream.to);
        let shown = to.map_or("Not in the mixer".into(), |(_, name)| name.clone());
        let colour = app.mixer.channels.iter().find(|c| stream.to.is_some_and(|v| c.source == Source::Virtual(v))).map(|c| theme::paint(c.colour));
        let items = channels.iter().map(|(v, name)| (name.clone(), *v == stream.to)).collect();
        let places: Vec<Option<Virtual>> = channels.iter().map(|(v, _)| *v).collect();
        list = list.child(
            div()
                .flex()
                .flex_1()
                .min_w(px(270.))
                .min_h(px(61.))
                .when(app.state.apps.len() > 1, |s| s.max_w(px(520.)))
                .items_center()
                .gap_3()
                .px_3()
                .py_2()
                .rounded_md()
                .bg(theme::raised().opacity(0.55))
                .child(div().flex_none().w(px(5.)).h(px(32.)).rounded_full().bg(colour.unwrap_or(theme::line())))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(div().font_weight(FontWeight::SEMIBOLD).truncate().child(stream.name.clone()))
                        .when(!quiet, |s| {
                            s.child(div().text_size(px(13.)).text_color(theme::dim()).truncate().child(media.to_owned()))
                        }),
                )
                .child(div().flex_none().child(menu(app, format!("program-{id}"), shown, items, cx, move |app, i, cx| {
                    let to = places[i];
                    if let Some(stream) = app.state.apps.iter_mut().find(|a| a.id == id) {
                        stream.to = to;
                    }
                    app.send(Request::RouteApp { id, to });
                    cx.notify();
                }))),
        );
    }
    if app.state.apps.is_empty() { div().py_2().child("Nothing is playing. Start some music or a video and it shows up here.") } else { list }
}

fn low_latency(app: &MicApp, cx: &mut Context<MicApp>) -> Stateful<Div> {
    toggle("low-latency", "Lowest delay", app.mixer.ultra_low_latency, on_rack(theme::live()), cx, |app, cx| {
        app.edit_mixer(cx, |m| m.ultra_low_latency = !m.ultra_low_latency)
    })
    .tooltip(tip("Makes the mixer react faster and use more processor. Turn it off if you hear crackling."))
}

fn reset(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    let row = div().flex().items_center().gap_3();
    if app.confirm != Some(Confirm::ResetMixer) {
        // It is not needed in a year, and beside switches that are, a wrong click finds it.
        return menu_and(app, "mixer-more", "More", vec![], vec![("undo-2", "Reset every fader and channel")], cx, |app, _, _, cx| {
            app.confirm = Some(Confirm::ResetMixer);
            cx.notify();
        });
    }
    row.child("Put every fader and channel back?")
        .child(button("reset-yes", None, "Yes, reset", Look::Lit(theme::red()), cx, |app, _, cx| {
            app.confirm = None;
            app.active_mix = Mix::Stream;
            app.mix_chosen = true;
            app.sound_of = Source::Xdm100;
            app.edit_mixer(cx, |m| *m = Mixer::default());
        }))
        .child(button("reset-no", None, "Keep it", Look::Quiet, cx, |app, _, cx| {
            app.confirm = None;
            cx.notify();
        }))
}
