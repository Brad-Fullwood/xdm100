//! The Mixer page: where the sound goes, how loud each part is there, and which program plays into
//! which channel.
use crate::{
    app::{Confirm, MicApp, SILENT},
    controls::{
        Control, Look, button, fader, fader_scale, format, icon, lamp, led_column, led_row, menu, note, on_rack, panel, tip,
        title, toggle,
    },
    header,
    history::HALVES,
    mic_view,
    page::{self, Width, filled},
    pads_view, theme,
};
use gpui::{
    AnyElement, Bounds, Canvas, ClickEvent, Context, Div, FontWeight, Hsla, MouseButton, Role, SharedString, Toggled, Window, canvas, div, fill, point,
    prelude::*, px, size,
};
use xdm100_core::{
    ipc::Request,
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
        Mix::Stream => "In OBS, choose \"Mixer: Stream microphone\". The other mixes follow these faders until you change them.",
        Mix::Chat => {
            "For music, pads or effects on a call, choose \"Mixer: Call microphone\" there. For a normal call choose the XDM-100 itself."
        }
        Mix::Recording => "The Record button saves this mix. Your mic goes in at full level.",
        Mix::Monitor => "What your speakers play. Your own mic is left out, so that it does not howl.",
        _ => "For your ears only: turn things up or leave them out without anyone else noticing.",
    }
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
        Source::Mic(_) => ("mic", "Another microphone"),
        Source::Pads => ("layout-grid", "Sounds from the Pads page"),
        Source::Virtual(v) => match v {
            Virtual::System => ("monitor", "Notifications and anything else"),
            Virtual::Game => ("gamepad-2", "Your game"),
            Virtual::Music => ("music", "Your music player"),
            Virtual::Browser => ("globe", "Your web browser"),
            Virtual::Chat => ("message-circle", "The people on your call"),
            _ => ("volume-2", "Use it for anything"),
        },
    }
}

fn shown_mixes(mixer: &Mixer) -> Vec<Mix> {
    Mix::ALL
        .into_iter()
        .filter(|mix| !EXTRA.contains(mix) || mixer.output(*mix).enabled)
        .collect()
}

/// What everything but the faders of the mixer needs of the window's height, with the programs under them and beside them.
const AROUND: f32 = 584.0;
const AROUND_ALONE: f32 = 474.0;
/// The line under a channel that says how it follows the Stream mix. That mix has no such line, so its faders are longer.
const LINK_LINE: f32 = 40.0;

/// The places on the left and the edges of the page.
const RAIL: f32 = 124.0;
/// A channel this wide has room for words on its keys.
const ROOMY: f32 = 138.0;

/// The width of the programs beside the faders.
fn side(window: &Window) -> f32 {
    if header::huge(window) { 460. } else { 330. }
}

/// How the console fits the window.
#[derive(Clone, Copy)]
struct Fit {
    fader: f32,
    /// No room for words on the keys, for a picture beside the names or for numbers beside the faders.
    tight: bool,
    /// The width of the mix's own fader and what is beside it.
    master: f32,
    /// Rows of four, with the mix's own fader under them.
    small: bool,
}

pub fn render(app: &MicApp, window: &Window, cx: &mut Context<MicApp>) -> Div {
    let on = app.mixer.enabled;
    if !on {
        return page::stack().gap(px(16.)).child(head(app, false, cx)).child(off(cx));
    }
    let view = window.viewport_size();
    let (wide, high) = (f32::from(view.width), f32::from(view.height));
    let width = Width::of(window);
    let small = width == Width::Small;
    // The pads belong to the same show, and a high window has the room for them.
    let with_pads = high > 1300. && !small;
    let master = if small { 0. } else if wide < 1450. { 220. } else { 280. };
    let beside = if width == Width::Large { 16. + side(window) } else { 0. };
    let each = (wide - RAIL - beside - master) / app.mixer.channels.len().max(1) as f32 - 8.;
    let fader = match (width, with_pads) {
        (Width::Small, _) => 150.,
        (Width::Large, false) => (high - AROUND_ALONE).clamp(150., 570.),
        (_, false) => (high - AROUND).clamp(150., 470.),
        (Width::Large, _) => ((high - AROUND) * 0.55).clamp(150., 600.),
        // Here the programs stand under the faders too.
        _ => ((high - AROUND) * 0.4).clamp(150., 600.),
    };
    let longer = if app.active_mix == Mix::Stream { LINK_LINE } else { 0. };
    let fit = Fit { fader: fader + longer, tight: small || each < ROOMY, master, small };
    let pads = with_pads.then(|| {
        let titles = if width == Width::Large { 0. } else { 22. };
        let each = ((high - AROUND - fader) / 2.0 - titles).clamp(110., 300.);
        panel().child(title("Pads", 22.)).child(pads_view::grid(app, each, false, cx))
    });
    let console = div().flex().flex_col().gap(px(10.)).child(destinations(app, cx)).child(console(app, fit, cx));
    let programs = programs(app, cx);
    match width {
        Width::Small => page::stack().child(head(app, true, cx)).child(console).child(programs),
        Width::Middle => div().flex().flex_col().gap(px(16.)).size_full().child(
            page::column("mixer-page", None)
                .flex_1()
                .min_h_0()
                .child(head(app, false, cx).flex_none())
                .child(console.flex_none())
                .child(match pads {
                    Some(pads) => {
                        let left = div().flex().flex_col().gap(px(16.)).child(programs.flex_none()).child(filled(last_minute(app)));
                        filled(div().flex().gap(px(16.)).child(left.flex_1().min_w_0()).child(pads.flex_1().min_w_0()))
                    }
                    None => filled(programs),
                }),
        ),
        Width::Large => div().flex().flex_col().gap(px(16.)).size_full().child(head(app, false, cx).flex_none()).child(
            page::columns()
                .size_auto()
                .flex_1()
                .child(page::column("mixer-page", None).child(console.flex_none()).children(pads.map(filled)))
                .child(page::column("mixer-programs", Some(side(window))).child(programs.flex_none()).child(filled(last_minute(app)))),
        ),
    }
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
        .child(note("A different blend of your mic, programs and pads for every place the sound goes.").max_w_full().flex_1().min_w(px(200.)))
        .when(on && !small, |s| s.children(add_channel(app, "Add a channel", cx)))
        .when(on, |s| s.child(options(app, cx)))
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
fn destinations(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    let next = EXTRA.into_iter().find(|m| !app.mixer.output(*m).enabled);
    let more = next.filter(|_| app.mixer.output(Mix::Headphones1).enabled).map(|next| {
        button("add-headphones", Some("plus"), "", Look::Quiet, cx, move |app, _, cx| {
            app.edit_mixer(cx, |m| m.outputs.entry(next).or_default().enabled = true);
            app.active_mix = next;
        })
        .h_auto()
        .tooltip(tip("Another pair of headphones on another device, such as a guest's, with a mix of its own."))
    });
    let mixes = shown_mixes(&app.mixer).into_iter().map(|mix| destination(app, mix, cx).into_any_element());
    div().flex().flex_wrap().gap_2().children(mixes.collect::<Vec<AnyElement>>()).children(more)
}

fn destination(app: &MicApp, mix: Mix, cx: &mut Context<MicApp>) -> impl IntoElement {
    let (glyph, colour, what) = mix_look(mix);
    let chosen = app.active_mix == mix;
    let output = app.mixer.output(mix);
    let live = output.enabled && !output.muted;
    let level = app.mix_meters.get(&mix).filter(|_| live).map_or([SILENT; 2], |p| {
        [p[0].level.max(p[1].level), p[0].held.max(p[1].held)]
    });
    let soft = if chosen { theme::ink() } else { theme::dim() };
    let id = format!("mix-{}", mix_name(mix).to_lowercase().replace(' ', "-"));
    div()
        .id(SharedString::from(id.clone()))
        .debug_selector(move || id)
        .role(Role::Tab)
        .aria_label(mix_name(mix))
        .aria_toggled(if chosen { Toggled::True } else { Toggled::False })
        .tab_index(0)
        .flex_1()
        .min_w(px(170.))
        .flex()
        .flex_col()
        .gap(px(6.))
        .px_3()
        .py(px(9.))
        .rounded_lg()
        .border_2()
        .border_color(gpui::transparent_black())
        .cursor_pointer()
        .bg(if chosen { colour } else { theme::panel() })
        .text_color(if chosen { theme::ink() } else { theme::text() })
        .when(!chosen, |s| s.hover(|s| s.bg(theme::raised())))
        .focus_visible(|s| s.border_color(theme::text()))
        .on_click(cx.listener(move |app, _, _, cx| {
            app.active_mix = mix;
            app.menu = None;
            cx.notify();
        }))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(icon(glyph, 20., if chosen { theme::ink() } else { colour }))
                .child(title(mix_name(mix), 21.).flex_1().min_w_0().truncate())
                .map(|s| match (output.enabled, output.muted) {
                    (false, _) => s.child(div().text_size(px(13.)).text_color(soft).child("Not in use")),
                    (true, true) => s.child(icon("volume-x", 18., if chosen { theme::ink() } else { theme::red() })),
                    (true, false) => s.child(lamp(true, theme::live(), 10.)),
                }),
        )
        .child(div().text_size(px(13.5)).line_height(px(16.)).text_color(soft).truncate().child(what))
        .child(led_row(level[0], level[1]))
}

/// The faders of the chosen mix, and at the end its own.
fn console(app: &MicApp, fit: Fit, cx: &mut Context<MicApp>) -> Div {
    let mut row = div().flex_1().min_w_0().gap_2().map(|s| if fit.small { s.grid().grid_cols(4) } else { s.flex().flex_wrap() });
    for index in 0..app.mixer.channels.len() {
        row = row.child(strip(app, index, fit, cx));
    }
    if fit.small {
        row = row.children(add_channel(app, "Add", cx).map(add_box));
    }
    div().flex().map(|s| if fit.small { s.flex_col() } else { s.items_stretch() }).gap_2().child(row).child(master(app, fit, cx))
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

fn faders(control: Control, value: Option<f64>, peaks: [[f32; 2]; 2], colour: Hsla, fit: Fit, cx: &mut Context<MicApp>) -> Div {
    div()
        .flex()
        .flex_none()
        .justify_center()
        .gap(px(6.))
        .when(!fit.tight, |s| s.child(fader_scale(fit.fader)))
        .child(fader(control, value, colour, fit.fader, cx))
        .child(led_column(peaks, fit.fader))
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

    let head = div()
        .flex()
        .items_center()
        .gap_2()
        .px_3()
        .py(px(7.))
        .rounded_t_lg()
        .bg(if included && !muted { colour } else { theme::faded(colour) })
        .text_color(theme::ink())
        .when(!fit.tight, |s| s.child(icon(glyph, 18., theme::ink())))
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

    let word = |word: &'static str| if fit.tight { "" } else { word };
    let keys = div()
        .flex()
        .gap_1()
        .child(
            button(
                format!("mute-{index}"),
                fit.tight.then_some("volume-x"),
                word(if muted { "Muted" } else { "Mute" }),
                if muted { Look::Lit(theme::red()) } else { Look::Quiet },
                cx,
                move |app, _, cx| {
                    app.edit_mixer(cx, |m| {
                        if let Some(c) = m.channels.get_mut(index) {
                            c.muted = !c.muted;
                        }
                    })
                },
            )
            .flex_1()
            .px(px(4.))
            .tooltip(tip("Mute this channel in every mix")),
        )
        .child(
            button(
                format!("listen-{index}"),
                fit.tight.then_some("headphones"),
                word("Listen"),
                if listen { Look::Lit(theme::amber()) } else { Look::Quiet },
                cx,
                move |app, _, cx| {
                    app.edit_mixer(cx, |m| {
                        if let Some(c) = m.channels.get_mut(index) {
                            c.listen = !c.listen;
                        }
                    })
                },
            )
            .flex_1()
            .px(px(4.))
            .tooltip(tip("Listen to only this channel in your own speakers and headphones")),
        );
    let linked = matches!(send, Send::Linked(_));
    let link = (mix != Mix::Stream && included).then(|| {
        button(
            format!("link-{index}"),
            Some(if linked { "link" } else { "unlink" }),
            if linked { "As Stream" } else { "Own level" },
            Look::Quiet,
            cx,
            move |app, _, cx| {
                let level = app.fader(index).unwrap_or(0.0);
                app.edit_mixer(cx, |m| {
                    if let Some(c) = m.channels.get_mut(index) {
                        let to = if linked { Send::Unlinked(level) } else { Send::Linked(0.0) };
                        c.sends.insert(mix, to);
                    }
                })
            },
        )
        .w_full()
        .px(px(4.))
        .tooltip(tip(if linked {
            "Moves together with the Stream fader. Click to give it its own level here."
        } else {
            "Has its own level here. Click to follow the Stream fader again."
        }))
    });

    let playing: Vec<_> = match &source {
        Source::Virtual(v) => app.state.apps.iter().filter(|a| a.to == Some(*v)).map(|a| a.name.clone()).collect(),
        _ => Vec::new(),
    };
    let caption = if playing.is_empty() { what.to_owned() } else { playing.join(", ") };
    let body = div()
        .flex()
        .flex_col()
        .items_center()
        .gap_2()
        .px(px(if fit.tight { 8. } else { 12. }))
        .py(px(10.))
        .child(
            div()
                .w_full()
                .h(px(34.))
                .text_size(px(13.))
                .line_height(px(17.))
                .overflow_hidden()
                .text_center()
                .text_color(if playing.is_empty() { theme::dim() } else { theme::text() })
                .child(caption),
        )
        .child(faders(Control::Fader(index), value, peaks, colour, fit, cx).when(!included, |s| s.opacity(0.45)))
        .child(value_under(Control::Fader(index), value, cx))
        .child(keys.w_full())
        .when(mix != Mix::Stream, |s| {
            s.child(div().w_full().h(px(LINK_LINE - 8.)).map(|s| match link {
                Some(link) => s.child(link),
                None => s.flex().items_center().justify_center().text_size(px(13.)).text_color(theme::dim()).child("Not in this mix"),
            }))
        })
        .child(goes_to(app, index, cx));
    div()
        .flex_1()
        .flex()
        .flex_col()
        // The last line of many channels does not stretch one over the whole width.
        .map(|s| if fit.small { s.min_w_0() } else { s.min_w(px(if fit.tight { 104. } else { ROOMY })).max_w(px(330.)) })
        .rounded_lg()
        .bg(theme::panel())
        .child(head)
        .child(body)
}

/// A light for every mix this channel is in. A click takes it out or puts it back.
fn goes_to(app: &MicApp, index: usize, cx: &mut Context<MicApp>) -> Div {
    let channel = &app.mixer.channels[index];
    let mut row = div().flex().flex_wrap().justify_center().gap(px(3.));
    for mix in shown_mixes(&app.mixer).into_iter().filter(|mix| app.mixer.output(*mix).enabled) {
        let (glyph, colour, _) = mix_look(mix);
        let on = channel.send(mix) != Send::Off;
        let id = format!("send-{index}-{}", mix_name(mix).to_lowercase().replace(' ', "-"));
        let what = if on { format!("In the {} mix. Click to leave it out.", mix_name(mix)) } else { format!("Not in the {} mix. Click to put it in.", mix_name(mix)) };
        row = row.child(
            div()
                .id(SharedString::from(id.clone()))
                .debug_selector(move || id)
                .role(Role::Switch)
                .aria_label(format!("In the {} mix", mix_name(mix)))
                .aria_toggled(if on { Toggled::True } else { Toggled::False })
                .tab_index(0)
                .size(px(24.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_sm()
                .cursor_pointer()
                .bg(if on { colour } else { theme::well() })
                .border_1()
                .border_color(if mix == app.active_mix { theme::text() } else { gpui::transparent_black() })
                .hover(|s| s.border_color(theme::dim()))
                .focus_visible(|s| s.border_color(theme::text()))
                .tooltip(tip(what))
                .on_click(cx.listener(move |app, _, _, cx| {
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
                .child(icon(glyph, 14., if on { theme::ink() } else { theme::dim() })),
        );
    }
    row
}

/// The chosen mix as a whole: how loud, where it plays, and silence.
fn master(app: &MicApp, fit: Fit, cx: &mut Context<MicApp>) -> Div {
    let mix = app.active_mix;
    let (glyph, colour, _) = mix_look(mix);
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
        .bg(if enabled && !muted { colour } else { theme::faded(colour) })
        .text_color(theme::ink())
        .child(icon(glyph, 18., theme::ink()))
        .child(title(format!("{} mix", mix_name(mix)), 20.).flex_1().min_w_0().truncate());
    let mut tools = div().flex().flex_col().flex_1().min_w_0().gap_3().child(toggle(
        "mix-enabled",
        if enabled { "In use" } else { "Not in use" },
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
            }
        },
    ));
    if enabled {
        tools = tools.child(
            button(
                "mix-mute",
                Some(if muted { "volume-x" } else { "volume-2" }),
                if muted { "Silenced" } else { "Silence" },
                if muted { Look::Lit(theme::red()) } else { Look::Quiet },
                cx,
                move |app, _, cx| {
                    app.edit_mixer(cx, |m| {
                        let output = m.outputs.entry(mix).or_default();
                        output.muted = !output.muted;
                    })
                },
            )
            .tooltip(tip("Stops all sound going to this mix.")),
        );
        if mix.is_output() {
            tools = tools.child(playback_device(app, mix, cx)).child(hears(app, mix, cx));
        }
        if mix == Mix::Recording {
            tools = tools.child(
                toggle("auto-level", "Even loudness", app.mixer.auto_level, on_rack(theme::live()), cx, |app, cx| {
                    app.edit_mixer(cx, |m| m.auto_level = !m.auto_level)
                })
                .tooltip(tip("Makes finished recordings a normal loudness.")),
            );
        }
    }
    let control = Control::MixLevel(mix);
    let level = enabled.then_some(output.level);
    div()
        .flex_none()
        .map(|s| if fit.small { s.w_full() } else { s.w(px(fit.master)) })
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
                        // In line with the faders beside it.
                        .when(!fit.small, |s| s.pt(px(40.)))
                        .child(faders(control, level, peaks, colour, fit, cx).when(!enabled, |s| s.opacity(0.45)))
                        .child(match level {
                            Some(_) => value_under(control, level, cx),
                            None => title("Off", 18.).text_color(theme::dim()).into_any_element(),
                        }),
                )
                .child(tools.child(note(mix_story(mix)).text_size(px(13.5)))),
        )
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

/// Every channel over the last minute, to see who was too loud and who could not be heard.
fn last_minute(app: &MicApp) -> Div {
    let lanes = app.lanes.borrow();
    let rows = app.mixer.channels.iter().enumerate().map(|(index, channel)| {
        let levels = lanes.get(&channel.source.key()).map(|m| m.levels()).unwrap_or_default();
        let colour = theme::paint(channel.colour).opacity(if channel.muted { 0.35 } else { 1.0 });
        let (glyph, _) = source_look(&channel.source);
        div()
            .debug_selector(move || format!("lane-{index}"))
            .relative()
            .flex_1()
            .min_h(px(30.))
            .rounded_md()
            .bg(theme::well())
            .overflow_hidden()
            .child(
                wave(levels, colour)
                .absolute()
                .size_full(),
            )
            .child(
                div()
                    .absolute()
                    .top(px(5.))
                    .left(px(6.))
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .px(px(5.))
                    .rounded_sm()
                    .bg(theme::well().opacity(0.8))
                    .text_size(px(13.))
                    .child(icon(glyph, 13., theme::paint(channel.colour)))
                    .child(channel_name(app, channel)),
            )
    });
    let words = |words: &'static str| div().text_size(px(13.)).text_color(theme::dim()).child(words);
    panel()
        .flex()
        .flex_col()
        .child(title("The last minute", 22.))
        .child(note("How loud every channel was, before its fader."))
        .child(div().flex().flex_col().flex_1().gap(px(6.)).children(rows))
        .child(div().flex().justify_between().child(words("A minute ago")).child(words("Now")))
}

/// The programs making sound now, each with the channel it plays into.
fn programs(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    let mut channels: Vec<(Option<Virtual>, SharedString)> = vec![(None, "Not in the mixer".into())];
    channels.extend(app.mixer.channels.iter().filter_map(|c| match c.source {
        Source::Virtual(v) => Some((Some(v), channel_name(app, c))),
        _ => None,
    }));
    let mut list = div().flex().flex_col();
    for stream in &app.state.apps {
        let id = stream.id;
        let quiet = stream.media.is_empty() || stream.media == stream.name;
        let to = channels.iter().find(|(v, _)| *v == stream.to);
        let shown = to.map_or("Not in the mixer".into(), |(_, name)| name.clone());
        let colour = app.mixer.channels.iter().find(|c| stream.to.is_some_and(|v| c.source == Source::Virtual(v))).map(|c| theme::paint(c.colour));
        let items = channels.iter().map(|(v, name)| (name.clone(), *v == stream.to)).collect();
        let places: Vec<Option<Virtual>> = channels.iter().map(|(v, _)| *v).collect();
        list = list.child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .py(px(9.))
                .border_b_1()
                .border_color(theme::line().opacity(0.5))
                .child(div().flex_none().w(px(5.)).h(px(32.)).rounded_full().bg(colour.unwrap_or(theme::line())))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(div().font_weight(FontWeight::SEMIBOLD).truncate().child(stream.name.clone()))
                        .when(!quiet, |s| {
                            s.child(div().text_size(px(13.)).text_color(theme::dim()).truncate().child(stream.media.clone()))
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
    panel()
        .child(title("Programs playing now", 22.))
        .child(if app.state.apps.is_empty() {
            div().child("Nothing is playing. Start some music or a video and it shows up here.")
        } else {
            list
        })
        .child(note(
            "Each goes to a channel, and has a fader there. \"Not in the mixer\" plays straight on your speakers: streams, calls and \
             recordings do not get it.",
        ))
        .when(!app.state.listeners.is_empty(), |s| {
            s.child(title("Programs that use your mic", 22.).mt_3())
                .child(mic_view::hearers(app, cx))
                .child(note("Each hears your sound alone, or one of the mixes with everything else in it."))
        })
}

fn options(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    let sure = app.confirm == Some(Confirm::ResetMixer);
    let mut row = div().flex().flex_wrap().items_center().gap_4().child(
        toggle(
            "low-latency",
            "Lowest delay",
            app.mixer.ultra_low_latency,
            on_rack(theme::live()),
            cx,
            |app, cx| app.edit_mixer(cx, |m| m.ultra_low_latency = !m.ultra_low_latency),
        )
        .tooltip(tip(
            "Makes the mixer react faster and use more processor. Turn it off if you hear crackling.",
        )),
    );
    row = if sure {
        row.child("Put every fader and channel back?")
            .child(button("reset-yes", None, "Yes, reset", Look::Lit(theme::red()), cx, |app, _, cx| {
                app.confirm = None;
                app.active_mix = Mix::Stream;
                app.sound_of = Source::Xdm100;
                app.edit_mixer(cx, |m| *m = Mixer::default());
            }))
            .child(button("reset-no", None, "Keep it", Look::Quiet, cx, |app, _, cx| {
                app.confirm = None;
                cx.notify();
            }))
    } else {
        row.child(button("reset-mixer", Some("refresh-cw"), "Reset", Look::Quiet, cx, |app, _, cx| {
            app.confirm = Some(Confirm::ResetMixer);
            cx.notify();
        })
        .tooltip(tip("Puts every fader and channel back as they came.")))
    };
    row
}
