//! The Pads page: a bank of eight rubber pads, and what the chosen one does.
use crate::{
    bar::Scrolls,
    app::{Confirm, InputField, MicApp, Page},
    controls::{
        Control, Look, blocked, button, choices, dial, duration, icon, lamp, menu, note, on_rack, panel, tip, title, toggle,
    },
    mic_view::pedal_row,
    header,
    mixer_view::{self, channel_name},
    page::{self, Width},
    recordings_view::waveform,
    theme,
    voice::Pedal,
};
use gpui::{
    BoxShadow, Context, CursorStyle, Div, DragMoveEvent, Empty, ExternalPaths, Hsla, KeyDownEvent, KeyUpEvent,
    MouseButton, PathBuilder, Role, SharedString, Stateful, Window, canvas, div, linear_color_stop, linear_gradient, point,
    prelude::*, px,
};
use std::collections::BTreeSet;
use xdm100_core::{
    ipc::Request,
    mixer::{
        BANKS, Channel, Megaphone, Midi, Mix, MixerAction, PADS_PER_BANK, Pad, PadAction, PadSound, Play, Reverb, Robot, Room,
        Sample, Send, Source, Voice,
    },
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Sound,
    Voice,
    Mixer,
    Midi,
}

impl Kind {
    const ALL: [Self; 4] = [Self::Sound, Self::Voice, Self::Mixer, Self::Midi];

    fn of(action: &PadAction) -> Self {
        match action {
            PadAction::Sound(_) => Self::Sound,
            PadAction::Voice { .. } => Self::Voice,
            PadAction::Mixer { .. } => Self::Mixer,
            PadAction::Midi(_) => Self::Midi,
        }
    }

    fn glyph(self) -> &'static str {
        match self {
            Self::Sound => "music",
            Self::Voice => "wand",
            Self::Mixer => "sliders-vertical",
            Self::Midi => "keyboard-music",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Sound => "Play a sound",
            Self::Voice => "Change my voice",
            Self::Mixer => "Control the mix",
            Self::Midi => "Send MIDI",
        }
    }

    /// The name of a new pad.
    fn short(self) -> &'static str {
        match self {
            Self::Sound => "Sound",
            Self::Voice => "Voice",
            Self::Mixer => "Bleep",
            Self::Midi => "MIDI",
        }
    }

    /// What a pad is, in a word.
    fn about(self) -> &'static str {
        match self {
            Self::Sound => "Plays a sound file: a jingle, applause, background music.",
            Self::Voice => "Puts voice effects on your mic while the pad is on.",
            Self::Mixer => "Bleeps you out, fades everything, or talks privately.",
            Self::Midi => "Sends a note to music software, or a command to OBS and lights.",
        }
    }

    fn new_action(self) -> PadAction {
        match self {
            Self::Sound => PadAction::Sound(Sample::default()),
            Self::Voice => PadAction::Voice {
                voice: Voice {
                    robot: Some(Default::default()),
                    ..Voice::default()
                },
                latch: true,
            },
            Self::Mixer => PadAction::Mixer {
                action: MixerAction::Censor { file: None },
                latch: false,
            },
            Self::Midi => PadAction::Midi(Midi::default()),
        }
    }
}

/// The icon for a specific pad action, matching Ready to use and the pads themselves.
fn action_glyph(action: &PadAction) -> &'static str {
    match action {
        PadAction::Sound(_) => "music",
        PadAction::Voice { voice, .. } if voice.megaphone.is_some() && voice.robot.is_none() => "phone",
        PadAction::Voice { .. } => "wand",
        PadAction::Mixer { action: MixerAction::Censor { .. }, .. } => "volume-x",
        PadAction::Mixer { .. } => "sliders-vertical",
        PadAction::Midi(_) => "keyboard-music",
    }
}

/// Pads to use as they are. Each is made on an empty pad with one click.
fn ready() -> Vec<(&'static str, u8, Pad)> {
    let voice = |name: &str, colour, voice| {
        let pad = Pad { name: name.into(), colour, action: PadAction::Voice { voice, latch: true } };
        (action_glyph(&pad.action), colour, pad)
    };
    let mix = |name: &str, colour, latch, action| {
        let pad = Pad { name: name.into(), colour, action: PadAction::Mixer { action, latch } };
        (action_glyph(&pad.action), colour, pad)
    };
    vec![
        voice("Robot", 8, Voice { robot: Some(Robot::default()), ..Voice::default() }),
        voice("Bad phone line", 7, Voice { megaphone: Some(Megaphone::default()), ..Voice::default() }),
        voice("Deep voice", 1, Voice { pitch: Some(-5.0), ..Voice::default() }),
        voice("Cartoon voice", 5, Voice { pitch: Some(7.0), ..Voice::default() }),
        voice(
            "Great hall",
            4,
            Voice { reverb: Some(Reverb { room: Room::LargeHall, mix: 0.5, ..Reverb::default() }), ..Voice::default() },
        ),
        mix("Bleep", 2, false, MixerAction::Censor { file: None }),
        mix("Fade to silence", 3, true, MixerAction::Fade { in_seconds: 1.0, out_seconds: 2.0, exclude_host: false }),
        mix("Quiet music while I talk", 6, true, MixerAction::Ducking { depth: -18.0 }),
    ]
}

/// The least that the page needs of the window's height besides the pads and the picture of a sound. They give up what
/// it needs more.
const AROUND: f32 = 420.0;
/// The same on a tall window, whose editor is a little higher. A few pixels short, as the page then gives up the rest.
const AROUND_TALL: f32 = 484.0;
/// Pads higher than this only hold more of nothing.
const HIGHEST: f32 = 190.0;
/// A pad of a bank that is not open.
const SMALL_PAD: f32 = 66.0;

pub fn render(app: &MicApp, window: &mut Window, cx: &mut Context<MicApp>) -> Div {
    let width = Width::of(window);
    let small = width == Width::Small;
    // A low window has the banks beside the title, in place of the words there, and everything a little closer.
    let low = width == Width::Middle && header::low(window);
    // Every kind of pad has its own settings under the pads.
    let shown = app.pads.get(&app.selected_pad).map(|p| Kind::of(&p.action) as u8);
    let tall = page::tall(window);
    let big = page::grand(window);
    // The other banks stand under the settings where there is height for them.
    let more = if tall && !small { (0..BANKS).filter(|&bank| bank != app.bank && used(app, bank)).count() } else { 0 };
    let less = app.pads_fit.less((shown, app.confirm.is_some(), more), window);
    let height = f32::from(window.viewport_size().height) - less;
    let (picture, high) = match (small, tall) {
        (true, true) => (140., 140.),
        (true, false) => (110., 96.),
        // With one bank alone the pads and the picture take the height that the others would.
        (false, true) => {
            let beneath = if more > 0 && !big { 34. + more as f32 * (SMALL_PAD + 56.) } else { 0. };
            let room = height - AROUND_TALL - beneath - if big { 0. } else { 360. };
            let high = (room * 0.3).clamp(120., 350.);
            ((room - 2. * high).clamp(100., 560.), high)
        }
        // A sound is easy to cut in a picture of this height, matching the controls beside it. The pads get the rest, in two rows.
        (false, false) => {
            let room = height - AROUND;
            let picture = (room * 0.3).clamp(if low { 70. } else { 84. }, 200.);
            (picture, ((room - picture) / 2.0).clamp(if low { 72. } else { 76. }, HIGHEST))
        }
    };
    let mut beneath = if more > 0 { Some(others(app, if big { 4 } else { 8 }, cx).flex_none()) } else { None };
    // A large window has them beside the pads, which then get the height.
    let aside = if big { beneath.take() } else { None };
    // There is room for the ready pads on the page. A lower window has them in a menu.
    let cards = width == Width::Large || tall;
    let mut top = vec![head(app, width, low.then(|| banks(app, false, true, cx)), cards, cx)];
    if !low {
        top.push(banks(app, small, false, cx));
    }
    let pads = grid(app, high, PADS_PER_BANK / 2, true, small, cx);
    let edit = editor(app, picture, width, cards, window, cx);
    let page = || page::column("pads-page", None).when(low, |s| s.gap(px(10.)));
    match width {
        Width::Small => {
            // Whether the call hears them stands before the pads, close to the button that stops them.
            let page = page::stack().children(top).child(heard(app, true, cx)).child(pads).child(edit);
            page.when(cards, |s| s.child(ready_cards(app, Cards::Columns, cx)))
        }
        Width::Middle => {
            let page = page().children(top.into_iter().map(|part| part.flex_none()))
                .child(heard(app, true, cx).flex_none()).child(pads.flex_none()).child(edit.flex_none()).children(beneath);
            page::columns().child(page.when(cards, |s| s.child(ready_cards(app, Cards::Columns, cx).flex_none())).scrolls_with("pads-page", &app.pads_fit.scroll))
        }
        Width::Large => page::columns()
            .child(
                page()
                    .children(top.into_iter().map(|part| part.flex_none()))
                    .child(pads.flex_none())
                    .child(edit.flex_none())
                    .children(beneath)
                    .scrolls_with("pads-page", &app.pads_fit.scroll),
            )
            .child(
                page::column("pads-side", Some(if header::huge(window) { 620. } else if big { 580. } else { 380. }))
                    .child(heard(app, false, cx).flex_none())
                    .child(ready_cards(app, if big { Cards::High } else { Cards::Rows }, cx).flex_none())
                    .children(aside)
                    .scrolls("pads-side"),
            ),
    }
}

fn used(app: &MicApp, bank: u8) -> bool {
    app.pads.keys().any(|id| id / PADS_PER_BANK == bank)
}

/// The other banks in use, each in a row of small pads that play with a click. The number keys stay with the open bank.
/// `across` stand beside each other.
fn others(app: &MicApp, across: u16, cx: &mut Context<MicApp>) -> Div {
    panel().gap_4().children((0..BANKS).filter(|&bank| bank != app.bank && used(app, bank)).map(|bank| {
        let all = bank * PADS_PER_BANK..(bank + 1) * PADS_PER_BANK;
        let count = all.clone().filter(|id| app.pads.contains_key(id)).count();
        let open = button(format!("open-bank-{bank}"), None, format!("Open bank {}", letter(bank)), Look::Quiet, cx, move |app, _, cx| {
            open_bank(app, bank, cx)
        });
        let head = div().flex().items_center().gap_3()
            .child(title(format!("Bank {}", letter(bank)), 20.))
            .child(note(if count == 1 { "1 pad".to_owned() } else { format!("{count} pads") }))
            .when(lost(app, bank), |s| s.child(icon("triangle-alert", 16., theme::amber()).flex_none()).child(note("A file is missing").text_color(theme::amber())))
            .child(div().flex_1())
            .child(open);
        div().flex().flex_col().gap(px(10.)).child(head)
            .child(div().grid().grid_cols(across).gap(px(8.)).children(all.map(|id| div().flex().min_w_0().child(pad(app, id, SMALL_PAD, None, false, true, cx)))))
    }))
}

/// How the ready pads stand in their card.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Cards {
    Rows,
    /// Rows, two beside each other.
    Columns,
    /// Rows of two lines, for a tall window.
    High,
}

/// Where a ready pad goes: on the chosen pad while that is free, or else on the first free one of the open bank.
fn spare(app: &MicApp) -> Option<u8> {
    std::iter::once(app.selected_pad).chain((0..PADS_PER_BANK).map(|i| app.bank * PADS_PER_BANK + i)).find(|id| !app.pads.contains_key(id))
}

/// The pads that are ready to use, each put on pad `id` with a click.
fn ready_pads(id: u8, cx: &mut Context<MicApp>) -> Div {
    div().flex().flex_wrap().gap_2().children(ready().into_iter().enumerate().map(|(i, one)| ready_pad(id, i, one, None, cx)))
}

/// The same on the side of a large window, with what each does.
fn ready_cards(app: &MicApp, shape: Cards, cx: &mut Context<MicApp>) -> Div {
    let all = panel().child(title("Ready to use", 20.));
    let Some(id) = spare(app) else {
        return all.child(note("Every pad of this bank is taken. Open another bank, or clear a pad, to add one of these."));
    };
    // One that is on a pad already says on which.
    let told = |i: usize, new: &Pad| {
        let there = app.pads.iter().find(|(_, p)| p.action == new.action);
        there.map_or(READY[i].to_owned(), |(id, _)| format!("On pad {}{}", letter(id / PADS_PER_BANK), id % PADS_PER_BANK + 1))
    };
    let all_ready = ready().into_iter().enumerate().map(|(i, one)| (i, told(i, &one.2), one));
    let rows = match shape {
        Cards::Rows => div().flex().flex_col().gap(px(6.)).children(all_ready.map(|(i, told, one)| ready_pad(id, i, one, Some(told), cx))),
        Cards::Columns => div().grid().grid_cols(2).gap(px(8.)).children(all_ready.map(|(i, told, one)| ready_pad(id, i, one, Some(told), cx))),
        Cards::High => div().flex().flex_col().gap(px(6.)).children(all_ready.map(|(i, told, one)| ready_high(id, i, one, told, cx))),
    };
    all.child(note(format!("One click puts it on pad {}{}.", letter(id / PADS_PER_BANK), id % PADS_PER_BANK + 1))).child(rows)
}

fn ready_pad(id: u8, i: usize, one: (&'static str, u8, Pad), told: Option<String>, cx: &mut Context<MicApp>) -> Stateful<Div> {
    let (glyph, colour, name) = (one.0, theme::paint(one.1), one.2.name.clone());
    ready_key(id, i, one, cx)
        .items_center()
        .gap_2()
        .px(px(12.))
        .min_h(px(36.))
        .child(icon(glyph, 17., colour))
        .when(told.is_none(), |s| s.child(name.clone()))
        .when_some(told, |s, told| {
            let there = told.starts_with("On pad");
            s.w_full()
                .when(there, |s| s.opacity(0.65))
                .h(px(42.))
                .child(div().flex_none().font_weight(gpui::FontWeight::SEMIBOLD).child(name))
                .child(div().flex_1().min_w_0().truncate().text_right().text_size(px(13.5)).text_color(theme::dim()).child(told))
                .when(there, |s| s.child(icon("check", 14., theme::live()).flex_none()))
        })
}

/// The same with what it does under its name.
fn ready_high(id: u8, i: usize, one: (&'static str, u8, Pad), told: String, cx: &mut Context<MicApp>) -> Stateful<Div> {
    let (glyph, colour, name) = (one.0, theme::paint(one.1), one.2.name.clone());
    let there = told.starts_with("On pad");
    ready_key(id, i, one, cx)
        .items_center()
        .gap_4()
        .px(px(16.))
        .flex_none()
        .h(px(56.))
        .when(there, |s| s.opacity(0.65))
        .child(icon(glyph, 24., colour).flex_none())
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(title(name, 18.).truncate())
                .child(div().truncate().text_size(px(13.5)).text_color(theme::dim()).child(told)),
        )
        .when(there, |s| s.child(icon("check", 16., theme::live()).flex_none()))
}

/// The key that puts a ready pad on pad `id`, without what stands on it.
fn ready_key(id: u8, i: usize, (_, colour, pad): (&'static str, u8, Pad), cx: &mut Context<MicApp>) -> Stateful<Div> {
    let selector = format!("ready-{i}");
    div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector)
        .role(Role::Button)
        .aria_label(pad.name.clone())
        .tab_index(0)
        .flex()
        .rounded_md()
        .cursor_pointer()
        .bg(theme::raised())
        .hover(move |s| s.bg(theme::mix(theme::raised(), theme::paint(colour), 0.3)))
        .focus_visible(|s| s.border_2().border_color(theme::text()))
        .on_click(cx.listener(move |app, _, _, cx| {
            let pad = pad.clone();
            app.selected_pad = id;
            app.edit_pads(cx, |pads| drop(pads.insert(id, pad)))
        }))
}

/// What each pad of `ready` does, in a few words.
const READY: [&str; 8] = [
    "You as a machine",
    "Thin and crackling",
    "Five notes down",
    "Seven notes up",
    "Far away in a hall",
    "Covers a word",
    "Everything fades",
    "It comes back after",
];

/// The same as a menu, where there is no room for them.
fn ready_menu(app: &MicApp, cx: &mut Context<MicApp>) -> Option<Div> {
    let id = spare(app)?;
    let items = ready().into_iter().zip(READY).map(|((_, _, pad), does)| (format!("{}\n{does}", pad.name).into(), false)).collect();
    Some(menu(app, "ready-pads", "Ready to use", items, cx, move |app, i, cx| {
        let Some((_, _, pad)) = ready().into_iter().nth(i) else { return };
        app.selected_pad = id;
        app.edit_pads(cx, |pads| drop(pads.insert(id, pad)));
    }))
}

fn open_bank(app: &mut MicApp, bank: u8, cx: &mut Context<MicApp>) {
    app.bank = bank;
    app.selected_pad = bank * PADS_PER_BANK;
    app.confirm = None;
    cx.notify();
}

fn letter(bank: u8) -> char {
    (b'A' + bank) as char
}

/// `banks` takes the place of the words, and with `cards` the ready pads are on the page itself.
fn head(app: &MicApp, width: Width, banks: Option<Div>, cards: bool, cx: &mut Context<MicApp>) -> Div {
    let story = match width {
        _ if banks.is_some() => div().flex().items_center().children(banks.map(|line| line.flex_1().min_w_0())),
        Width::Large => note("Press them here or with the keys 1 to 8. Drop a sound file on a pad to put it there. The pencil changes a pad without pressing it.").max_w_full(),
        Width::Middle => note("Press them here or with the keys 1 to 8. Drop a sound file on a pad to put it there.").max_w_full(),
        Width::Small => div(),
    };
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x(px(20.))
        .gap_y(px(8.))
        .child(title("Pads", 26.))
        .child(story.flex_1().min_w(px(if width == Width::Small { 20. } else { 240. })))
        .when(!cards, |s| s.children(ready_menu(app, cx)))
        .child(audience(app))
        .child(stop(app, width == Width::Small, cx))
}

/// Who hears a pad that is pressed now, in a few words beside the button that stops them.
pub(crate) fn who_hears(app: &MicApp) -> (String, gpui::Hsla) {
    let channel = app.mixer.enabled && app.mixer.channels.iter().any(|c| c.source == Source::Pads);
    if app.listener_warning().is_some() || (app.call.is_some() && app.state.listeners.is_empty()) {
        ("Checking who hears them".into(), theme::dim())
    } else if let Some(name) = mixer_view::not_on_call_mix(app) {
        (format!("Not heard in {name}"), theme::amber())
    } else if let Some(name) = mixer_view::hear_it(app, Mix::Chat).into_iter().next().filter(|_| channel) {
        if plays_in(app, Mix::Chat) { (format!("Heard in {name}"), theme::live()) } else { (format!("Not heard in {name}"), theme::amber()) }
    } else if let Some(name) = mixer_view::hear_it(app, Mix::Stream).into_iter().next().filter(|_| channel && plays_in(app, Mix::Stream)) {
        (format!("Heard in {name}"), theme::live())
    } else if !channel || plays_in(app, Mix::Monitor) {
        ("Only you hear them now".into(), theme::dim())
    } else {
        ("Nobody hears them now".into(), theme::amber())
    }
}

fn audience(app: &MicApp) -> Div {
    let (words, colour) = who_hears(app);
    div().debug_selector(|| "pads-audience".into()).flex().flex_none().items_center().gap_2()
        .child(lamp(colour != theme::dim(), colour, 10.))
        .child(div().font_weight(gpui::FontWeight::SEMIBOLD).text_color(colour).child(words))
}

/// The button that ends all of it.
pub(crate) fn stop(app: &MicApp, short: bool, cx: &mut Context<MicApp>) -> Stateful<Div> {
    let going = app.state.pad_status.values().filter(|s| s.active || s.preview).count();
    let look = if going > 0 { Look::Lit(theme::red()) } else { Look::Quiet };
    let label = match going {
        0 if short => "Stop all".to_owned(),
        0 => "Stop everything".to_owned(),
        n => format!("Stop all ({n} on)"),
    };
    button("stop-pads", Some("square"), label, look, cx, |app, _, _| app.send(Request::PadStopAll))
        .tooltip(tip("Stops every sound and switches every pad off."))
}

/// The channel of the pads in a mix, when they are heard there.
fn plays_in(app: &MicApp, mix: Mix) -> bool {
    let channel = app.mixer.channels.iter().find(|c| c.source == Source::Pads);
    channel.is_some_and(|c| !c.muted && c.level_in(mix).is_some()) && !app.mixer.output(mix).muted
}


/// Who hears a pad, place by place, with a switch for each.
fn heard(app: &MicApp, across: bool, cx: &mut Context<MicApp>) -> Div {
    let card = panel().child(title("Who hears the sounds", 20.)).when(across, |s| s.flex_row().flex_wrap().items_center().gap_x(px(22.)).gap_y(px(8.)).py_3());
    let Some(index) = app.mixer.channels.iter().position(|c| c.source == Source::Pads).filter(|_| app.mixer.enabled) else {
        let on = app.mixer.enabled;
        return card
            .child(note(if on {
                "The mixer has no channel for the pads, so nobody hears them."
            } else {
                "Only you: sounds reach a call through the mixer, and it is off. Voice pads work without it. They change your \
                 voice in every program that uses this mic."
            }))
            .child(div().flex().child(button(
                "pads-mixer-on",
                Some("power"),
                if on { "Add the channel" } else { "Turn on the mixer" },
                Look::Quiet,
                cx,
                move |app, _, cx| {
                    app.edit_mixer(cx, |m| if on { m.channels.push(Channel::new(Source::Pads)) } else { m.enabled = true })
                },
            )));
    };
    let missed = mixer_view::not_on_call_mix(app);
    let called = missed.is_some();
    let included = mixer_view::hear_it(app, Mix::Chat).into_iter().next();
    let rows = div().flex().map(|s| if across { s.flex_wrap().flex_1().min_w(px(300.)).items_center().gap_x(px(22.)).gap_y(px(6.)) } else { s.flex_col().gap(px(4.)) });
    // They go to a line of their own together before they break into two.
    let mut switches = div().flex().map(|s| if across { s.flex_initial().min_w_0().flex_wrap().gap_x(px(20.)).gap_y(px(6.)) } else { s.flex_col().gap(px(4.)) });
    for mix in [Mix::Chat, Mix::Stream, Mix::Recording, Mix::Monitor] {
        let (id, name) = match mix {
            Mix::Chat => ("pads-in-call", "Call"),
            Mix::Stream => ("pads-in-stream", "Stream"),
            Mix::Recording => ("pads-in-recording", "Recordings"),
            _ => ("pads-in-speakers", "Speakers"),
        };
        // A program on a call that gets the mic alone hears none of it, whatever the mix holds.
        let alone = mix == Mix::Chat && called;
        let on = plays_in(app, mix) && !alone;
        let switch = toggle(id, name, on, on_rack(theme::live()), cx, move |app, cx| {
            if alone {
                mixer_view::to_call_mix(app, cx);
                return;
            }
            app.edit_mixer(cx, |m| {
                m.outputs.entry(mix).or_default().muted &= on;
                let Some(c) = m.channels.get_mut(index) else { return };
                if on {
                    c.sends.insert(mix, Send::Off);
                    return;
                }
                c.muted = false;
                c.sends.remove(&mix);
                if c.send(mix) == Send::Off {
                    c.sends.insert(mix, Send::Linked(0.0));
                }
            })
        });
        let switch = div().debug_selector(move || format!("{id}-switch")).child(switch);
        switches = switches.child(match (mix, across) {
            (Mix::Chat, true) => div().flex().items_center().gap_2().child(switch).children(mixer_view::give_call_mix(app, "pads-to-call", |_| "Use Call mix".into(), cx)),
            (Mix::Chat, false) if called => div().flex().flex_col().items_start().gap_2().p_3().mb_1().rounded_md().bg(theme::well())
                .child(switch)
                .children(missed.iter().map(|name| div().text_size(px(13.5)).child(format!("{name} hears your mic alone, without the pads."))))
                .children(mixer_view::give_call_mix(app, "pads-to-call", |name| format!("Switch {name} to the Call mix"), cx)),
            (Mix::Chat, false) => div().flex().items_center().justify_between().child(switch).children(included.iter().filter(|_| on).map(|name| {
                div().flex().items_center().gap_1().text_size(px(13.5)).text_color(theme::live()).child(icon("check", 14., theme::live())).child(format!("{name} hears them"))
            })),
            _ => div().child(switch),
        });
    }
    card.child(rows.child(switches)).child(div().flex().child(button("pads-to-mixer", Some("sliders-vertical"), if across { "How loud" } else { "How loud: open the mixer" }, Look::Quiet, cx, |app, _, cx| {
        app.open_page(Page::Mixer, cx)
    })))
}

/// Whether a pad of this bank misses its file.
fn lost(app: &MicApp, bank: u8) -> bool {
    let start = bank * PADS_PER_BANK;
    (start..start + PADS_PER_BANK).any(|id| {
        matches!(app.pads.get(&id).map(|p| &p.action), Some(PadAction::Sound(sample)) if sound_of(app, sample).is_some_and(|s| s.failed.is_some()))
    })
}

/// The banks as they look from far away, in one line: those in use, and the next one.
fn banks(app: &MicApp, small: bool, brief: bool, cx: &mut Context<MicApp>) -> Div {
    let mut line = div().flex().gap(px(if small { 5. } else { 8. }));
    let last = (0..BANKS).rev().find(|bank| used(app, *bank)).map_or(0, |bank| bank + 1);
    for bank in 0..=last.max(app.bank).min(BANKS - 1) {
        let chosen = app.bank == bank;
        let mut dots = div().flex().flex_col().flex_1().max_w(px(120.)).gap(px(3.));
        for row in 0..2 {
            let mut cells = div().flex().gap(px(3.));
            for column in 0..PADS_PER_BANK / 2 {
                let id = bank * PADS_PER_BANK + row * PADS_PER_BANK / 2 + column;
                let lit = app.state.pad_status.get(&id).is_some_and(|s| s.active);
                let paint = app.pads.get(&id).map(|p| theme::paint(p.colour));
                cells = cells.child(div().flex_1().h(px(9.)).rounded(px(2.)).bg(match paint {
                    Some(colour) if lit => theme::mix(colour, gpui::white(), 0.45),
                    Some(colour) => colour.opacity(0.8),
                    None if chosen => theme::mix(theme::cream(), theme::ink(), 0.25),
                    None => theme::well(),
                }));
            }
            dots = dots.child(cells);
        }
        let missing = lost(app, bank);
        let selector = format!("bank-{bank}");
        line = line.child(
            div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector)
                .role(Role::RadioButton)
                .aria_label(format!("Bank {}", letter(bank)))
                .tab_index(0)
                .flex_1()
                .min_w_0()
                .max_w(px(if missing { 250. } else { 210. }))
                .flex()
                .items_center()
                .justify_center()
                .gap(px(if small { 5. } else { 8. }))
                .px(px(if small { 6. } else { 10. }))
                .h(px(40.))
                .rounded_md()
                .cursor_pointer()
                .bg(if chosen { theme::cream() } else { theme::panel() })
                .border_2()
                .border_color(gpui::transparent_black())
                .when(!chosen, |s| s.hover(|s| s.bg(theme::raised())))
                .focus_visible(|s| s.border_color(theme::amber()))
                .tooltip(tip({
                    let start = bank * PADS_PER_BANK;
                    let names = (start..start + PADS_PER_BANK).filter_map(|id| app.pads.get(&id).map(|p| p.name.as_str())).collect::<Vec<_>>();
                    let mut text = if names.is_empty() { format!("Bank {} is empty", letter(bank)) } else { format!("Bank {}: {}", letter(bank), names.join(", ")) };
                    if missing {
                        text.push_str(". A sound file is missing or cannot be read.");
                    }
                    text
                }))
                .on_click(cx.listener(move |app, _, _, cx| open_bank(app, bank, cx)))
                .child(title(letter(bank).to_string(), 20.).text_color(if chosen { theme::ink() } else { theme::dim() }))
                .when(missing, |s| {
                    let warn = if chosen { theme::mix(theme::amber(), theme::ink(), 0.65) } else { theme::amber() };
                    s.child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(4.))
                            .text_size(px(12.5))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(warn)
                            .child(icon("triangle-alert", 14., warn))
                            .when(!brief, |s| s.child(if small { "Missing" } else { "Missing file" })),
                    )
                })
                .child(dots),
        );
    }
    line
}

/// Each pad has the number of its key. With `edits` it can be chosen and changed too.
pub fn grid(app: &MicApp, high: f32, across: u8, edits: bool, narrow: bool, cx: &mut Context<MicApp>) -> Div {
    let mut rows = div().flex().flex_col().gap(px(10.)).p(px(12.)).rounded_xl().bg(theme::well());
    for row in 0..PADS_PER_BANK / across {
        let mut line = div().flex().gap(px(10.));
        for column in 0..across {
            let place = row * across + column;
            line = line.child(pad(app, app.bank * PADS_PER_BANK + place, high, Some(place + 1), edits, narrow, cx));
        }
        rows = rows.child(line);
    }
    rows
}

fn sound_of<'a>(app: &'a MicApp, sample: &Sample) -> Option<&'a PadSound> {
    app.pad_sounds.get(&sample.file)
}

/// Where a sound starts and stops, in seconds. `None` when it holds nothing to play.
fn ends(sample: &Sample, sound: &PadSound) -> Option<(f64, f64)> {
    let stop = sample.stop.unwrap_or(sound.secs).min(sound.secs);
    (sound.secs > 0.0).then(|| (sample.start.clamp(0.0, stop), stop))
}

fn clock(secs: f64) -> String {
    if secs < 60.0 { format!("{secs:.1} s") } else { duration(secs) }
}

fn part_of(sound: &PadSound, from: f64, to: f64) -> Vec<f32> {
    let count = sound.peaks.len();
    let place = |secs: f64| ((secs / sound.secs * count as f64) as usize).min(count);
    let first = place(from);
    sound.peaks[first..place(to).max(first + 1).min(count)].to_vec()
}

/// A rubber pad. It fills with its own colour while its sound plays, and glows while an effect is on. Without a `key`
/// it is of a bank that is not open, and pressing it leaves the open one where it is.
fn pad(app: &MicApp, id: u8, high: f32, key: Option<u8>, edits: bool, narrow: bool, cx: &mut Context<MicApp>) -> impl IntoElement + use<> {
    let slot = app.pads.get(&id);
    let status = app.state.pad_status.get(&id).copied().unwrap_or_default();
    let selected = edits && app.selected_pad == id;
    // The place that a ready pad would take.
    let next = edits && spare(app) == Some(id);
    let colour = slot.map_or(theme::line(), |p| theme::paint(p.colour));
    let on = status.active || status.preview;
    let playing = on && matches!(slot, Some(Pad { action: PadAction::Sound(_), .. }));
    let (top, bottom, text) = match slot {
        None => (theme::panel(), theme::rail(), theme::dim()),
        Some(_) if playing => (theme::mix(colour, gpui::white(), 0.3), colour, theme::ink()),
        Some(_) if on => (theme::mix(theme::raised(), colour, 0.5), theme::mix(theme::rail(), colour, 0.3), theme::text()),
        Some(_) => (
            theme::mix(theme::raised(), colour, 0.30),
            theme::mix(theme::rail(), colour, 0.14),
            theme::text(),
        ),
    };
    let accent = if playing { theme::ink() } else if on { theme::mix(colour, gpui::white(), 0.4) } else { colour };
    let sample = match slot {
        Some(Pad { action: PadAction::Sound(sample), .. }) => Some(sample),
        _ => None,
    };
    let sound = sample.and_then(|s| sound_of(app, s));
    let span = sample.zip(sound).and_then(|(sample, sound)| ends(sample, sound));
    let broken = sound.is_some_and(|s| s.failed.is_some());
    let story = match slot {
        None if next => "Next ready goes here".to_owned(),
        None if !edits => String::new(),
        None => "Drop a file or click".to_owned(),
        Some(_) if sample.is_some_and(|s| s.file.as_os_str().is_empty()) => "No file chosen yet".into(),
        Some(_) if broken => "Find the file".into(),
        Some(_) if status.preview => "Only you hear it".into(),
        // A lower pad has no room for the word beside the pencil, and what it does stands in the editor.
        Some(_) if edits && app.selected_pad == id && high < 150. && !on => "Editing below".into(),
        // The pads on the Mixer page are narrow, and there only the length matters.
        Some(p) if !edits => match span {
            Some((from, to)) if on => format!("{} left", clock((to - from) * f64::from(1.0 - status.progress).max(0.0))),
            Some((from, to)) => clock(to - from),
            None if on => "On".into(),
            None => describe(&p.action),
        },
        Some(p) => match span {
            Some((from, to)) if on => format!("{} left", clock((to - from) * f64::from(1.0 - status.progress).max(0.0))),
            Some((from, to)) => format!("{}, {}", clock(to - from), describe(&p.action).to_lowercase()),
            None if on => match &p.action {
                PadAction::Voice { latch: true, .. } | PadAction::Mixer { latch: true, .. } => "On, press again to stop".into(),
                _ => "On".into(),
            },
            None => describe(&p.action),
        },
    };
    // Keep the waveform or effect emblem even at laptop height by moving the name up beside the key.
    let low = high < 128.0;
    let compact = low && narrow;
    let picture = (!compact && (high >= 128. || (high >= 84. && (span.is_some() || (slot.is_some() && sample.is_none()))))).then(|| {
        let area = div().flex_1().min_h_0().w_full().flex().items_center();
        match (slot, sound.zip(span)) {
            (_, Some((sound, (from, to)))) => {
                area.child(waveform(part_of(sound, from, to), on.then_some(status.progress), accent, vec![], vec![]))
            }
            (Some(p), None) if sample.is_none() => {
                let icon_size = if low { (high * 0.30).clamp(24., 36.) } else { (high * 0.32).min(84.) };
                area.justify_center().child(icon(action_glyph(&p.action), icon_size, accent.opacity(if on { 1.0 } else { 0.8 })))
            }
            _ => area,
        }
    });
    let name = |size: f32| title(slot.map_or("Free".to_owned(), |p| p.name.clone()), size)
        .debug_selector(move || format!("pad-name-{id}"))
        .map(|s| if compact { s.line_clamp(2) } else { s.truncate() });
    let selector = format!("pad-{id}");
    let corner = key.map(|key| {
        div()
            .flex_none()
            .size(px(24.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(5.))
            .border_1()
            .border_color(text.opacity(0.35))
            .text_size(px(13.5))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .child(key.to_string())
    });
    div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector)
        .role(Role::Button)
        .aria_label(slot.map_or("Free pad".to_owned(), |p| p.name.clone()))
        .tab_index(0)
        .relative()
        .flex_1()
        .min_w_0()
        .h(px(high))
        .flex()
        .flex_col()
        .justify_between()
        .gap(px(if low { 3. } else { 6. }))
        .p(px(if low { 7. } else { 13. }))
        .overflow_hidden()
        .rounded_lg()
        .border_2()
        .border_color(if broken { theme::amber() } else if selected { theme::text() } else if on { theme::mix(colour, gpui::white(), 0.45) } else if next { theme::dim() } else { colour.opacity(0.55) })
        .when(next, |s| s.border_dashed())
        .bg(linear_gradient(180., linear_color_stop(top, 0.), linear_color_stop(bottom, 1.)))
        .text_color(text)
        .cursor_pointer()
        .when(on, |s| {
            s.shadow(vec![
                BoxShadow::new(px(0.), px(0.), colour.opacity(0.6)).blur_radius(px(22.)),
            ])
        })
        .focus_visible(|s| s.border_color(theme::amber()))
        .drag_over::<ExternalPaths>(|s, _, _, _| s.border_color(theme::amber()).bg(theme::raised()))
        .on_drop(cx.listener(move |app, files: &ExternalPaths, _, cx| {
            if let Some(file) = files.paths().first() {
                app.bank = id / PADS_PER_BANK;
                app.load_pad(id, file.clone(), cx);
            }
        }))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |app, _, _, cx| {
                // The pads would change places under the pointer.
                if key.is_some() || !app.pads.contains_key(&id) {
                    app.bank = id / PADS_PER_BANK;
                    app.selected_pad = id;
                    app.confirm = None;
                }
                if broken {
                    app.choose_file(cx, move |app, file, cx| app.load_pad(id, file, cx));
                } else if app.pads.contains_key(&id) {
                    app.held_pad = Some(id);
                    app.send(Request::PadPress(id));
                }
                cx.notify();
            }),
        )
        .on_mouse_up(MouseButton::Left, cx.listener(move |app, _, _, _| release(app, id)))
        .on_mouse_up_out(MouseButton::Left, cx.listener(move |app, _, _, _| release(app, id)))
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap_2()
                .children(corner)
                // An effect has its picture large in the middle, and once is enough. On a low pad the name needs the
                // room, and its wave shows that it is a sound.
                .when(!compact && (broken || slot.is_none() || (sample.is_some() && !low) || picture.is_none()), |s| s.child(icon(
                    if broken { "triangle-alert" } else { slot.map_or("plus", |p| action_glyph(&p.action)) },
                    20.,
                    if broken { theme::amber() } else if slot.is_none() { text } else { accent },
                )))
                // A low pad has its name on the first line.
                .child(div().flex_1().min_w_0().when(low && !compact, |s| s.child(name(if key.is_some() && edits { 17. } else { 19. }))))
                .when(on && !low, |s| {
                    s.child(title(if status.preview { "Preview" } else if playing { "Playing" } else { "On" }, 17.).min_w_0().truncate())
                })
                // A voice or mixer pad stays on until the next press, so its light is there while it is off too.
                .when(key.is_some() && slot.is_some() && sample.is_none(), |s| s.child(lamp(on, accent, 11.)))
                .when(on && !status.preview && sample.is_some(), |s| {
                    s.child(
                        div()
                            .id("stop")
                            .debug_selector(move || format!("pad-stop-{id}"))
                            .role(Role::Button)
                            .aria_label("Stop this pad")
                            .flex_none()
                            .p_1()
                            .rounded_sm()
                            .hover(|s| s.bg(theme::ink().opacity(0.2)))
                            .tooltip(tip("Stop this pad"))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |app, _, _, cx| {
                                    app.send(Request::PadStop(id));
                                    cx.stop_propagation();
                                }),
                            )
                            .child(icon("square", 16., theme::ink())),
                    )
                })
                .when(slot.is_some() && edits, |s| {
                    s.child(
                        div()
                            .id("edit")
                            .debug_selector(move || format!("pad-edit-{id}"))
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap_1()
                            .p_1()
                            .rounded_sm()
                            // Which pad the settings are of.
                            .map(|s| if selected { s.bg(theme::cream()) } else { s.hover(|s| s.bg(theme::text().opacity(0.2))) })
                            .tooltip(tip(if selected { "The settings of this pad are shown" } else { "Change this pad without pressing it" }))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |app, _, _, cx| {
                                    app.selected_pad = id;
                                    app.confirm = None;
                                    cx.stop_propagation();
                                    cx.notify();
                                }),
                            )
                            .child(icon("pencil", 16., if selected { theme::ink() } else { text }))
                            // A lower pad has no room for the word.
                            .when(selected && high >= 150., |s| {
                                s.pr(px(8.)).child(div().text_size(px(13.5)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme::ink()).child("Editing"))
                            }),
                    )
                }),
        )
        .when(compact, |s| s.child(name(16.).flex_none()))
        .children(picture)
        .child(
            div()
                .flex_none()
                .when(!low, |s| s.child(name(if high < 180.0 { 19. } else { 23. })))
                .child(div().flex().items_center().gap_1()
                    .when(key.is_none() && slot.is_some() && sample.is_none(), |s| s.child(lamp(on, accent, 9.)))
                    .child(if playing && !low {
                    title(story, 22.).truncate()
                } else {
                    div().text_size(px(13.5)).map(|s| if edits || compact { s.truncate() } else { s.line_clamp(2) }).when(broken, |s| s.text_color(theme::amber())).child(story)
                })),
        )
        .when(on && sample.is_some(), |s| {
            s.child(
                div()
                    .id("progress")
                    .debug_selector(move || format!("pad-progress-{id}"))
                    .absolute()
                    .left_0()
                    .bottom_0()
                    .h(px(5.))
                    .w(gpui::relative(status.progress.clamp(0.0, 1.0)))
                    .bg(theme::ink()),
            )
        })
}

fn release(app: &mut MicApp, id: u8) {
    if app.held_pad == Some(id) {
        app.held_pad = None;
        app.send(Request::PadRelease(id));
    }
}

impl MicApp {
    /// The keys 1 to 8 are the pads of the open bank, on the Pads page and outside its text fields.
    pub(crate) fn pad_key(&mut self, event: &KeyDownEvent, window: &Window, cx: &mut Context<Self>) -> bool {
        let keys = &event.keystroke;
        let place = keys.key.parse::<u8>().ok().filter(|n| (1..=PADS_PER_BANK).contains(n));
        let Some(place) = place.filter(|_| {
            (self.page == Page::Pads || self.page == Page::Mixer && mixer_view::shows_pads(self, window))
                && !keys.modifiers.modified()
                && self.comparing.is_none()
                && !self.input_focus.is_focused(window)
        }) else {
            return false;
        };
        let id = self.bank * PADS_PER_BANK + place - 1;
        if !event.is_held {
            self.selected_pad = id;
            self.confirm = None;
            if self.pads.contains_key(&id) {
                self.key_pads.insert(id);
                self.send(Request::PadPress(id));
            }
            cx.notify();
        }
        true
    }

    /// Lets go of a pad that a key pressed, whatever is open by then.
    pub(crate) fn pad_key_up(&mut self, event: &KeyUpEvent) {
        let Ok(place) = event.keystroke.key.parse::<u8>() else { return };
        let let_go: Vec<u8> = self.key_pads.iter().copied().filter(|id| id % PADS_PER_BANK + 1 == place).collect();
        for id in let_go {
            self.key_pads.remove(&id);
            self.send(Request::PadRelease(id));
        }
    }

    /// A typed time obeys the same limits as the handles on the waveform.
    pub(crate) fn trim_pad(&mut self, id: u8, end: bool, at: f64, cx: &mut Context<Self>) {
        if self.selected_pad == id {
            self.move_edge(if end { Edge::Stop } else { Edge::Start }, at, cx);
        }
    }

    /// Put a handle of the chosen pad's sound at a time in its file.
    fn move_edge(&mut self, edge: Edge, at: f64, cx: &mut Context<Self>) {
        let Some(Pad { action: PadAction::Sound(sample), .. }) = self.pads.get(&self.selected_pad) else { return };
        let Some(sound) = sound_of(self, sample) else { return };
        let (Some((start, stop)), secs) = (ends(sample, sound), sound.secs) else { return };
        let at = (at.clamp(0.0, secs) * 100.0).round() / 100.0;
        self.edit_sample(cx, |s| {
            match edge {
                Edge::Start => s.start = at.min(stop - SHORTEST).max(0.0),
                Edge::Stop => s.stop = Some(at.max(start + SHORTEST)).filter(|stop| *stop < secs - 0.005),
                Edge::FadeIn => s.fade_in = at - start,
                Edge::FadeOut => s.fade_out = stop - at,
            }
            let longest = (s.stop.unwrap_or(secs) - s.start).clamp(0.0, 10.0);
            s.fade_in = s.fade_in.clamp(0.0, longest);
            s.fade_out = s.fade_out.clamp(0.0, longest);
        });
    }
}

/// The least of a sound that a pad plays, in seconds.
const SHORTEST: f64 = 0.05;

/// The handles on the picture of a sound.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Edge {
    Start,
    Stop,
    FadeIn,
    FadeOut,
}

fn describe(action: &PadAction) -> String {
    match action {
        PadAction::Sound(sample) => match sample.play {
            _ if sample.repeat && sample.play != Play::Hold => "On a loop",
            Play::OneShot => "Plays to the end",
            Play::Toggle => "Again to stop",
            Play::Hold => "Only while held",
        }
        .into(),
        PadAction::Voice { voice, .. } if !Pedal::ALL.into_iter().any(|p| p.is_on(voice)) => "No effect chosen yet".into(),
        PadAction::Voice { latch: true, .. } => "Voice on/off".into(),
        PadAction::Voice { .. } => "Voice while held".into(),
        PadAction::Mixer { action: MixerAction::Censor { .. }, .. } => "Covers a word".into(),
        PadAction::Mixer { action: MixerAction::Ducking { .. }, .. } => "Lowers the music".into(),
        PadAction::Mixer { action, .. } => mixer_story(action).0.into(),
        PadAction::Midi(midi) => {
            format!("{} {}, ch {}", if midi.note { "Note" } else { "CC" }, midi.number, midi.channel)
        }
    }
}

fn mixer_story(action: &MixerAction) -> (&'static str, &'static str) {
    match action {
        MixerAction::Censor { .. } => ("Bleep", "Covers everything with a bleep while the pad is on."),
        MixerAction::TrashTalk => (
            "Trash talk",
            "Callers stop hearing you and your sounds, while your stream still does.",
        ),
        MixerAction::Fade { .. } => ("Fade out", "Fades the whole mix away, then back in on the next press."),
        MixerAction::BackChannel { .. } => (
            "Talk in private",
            "You and the chosen channels hear each other. The stream and recording do not.",
        ),
        MixerAction::Ducking { .. } => (
            "Lower music when I talk",
            "Music and games drop while you speak, then come back.",
        ),
    }
}

fn section(label: &'static str, content: impl IntoElement) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(div().text_color(theme::dim()).child(label))
        .child(content)
}

/// With `cards` the ready pads are beside it or under it, and once is enough.
fn editor(app: &MicApp, picture: f32, width: Width, cards: bool, window: &Window, cx: &mut Context<MicApp>) -> Div {
    let id = app.selected_pad;
    let small = width == Width::Small;
    let place = format!("Pad {}{}", letter(id / PADS_PER_BANK), id % PADS_PER_BANK + 1);
    let Some(pad) = app.pads.get(&id) else {
        let mut kinds = div().flex().flex_wrap().gap_3();
        for kind in Kind::ALL {
            kinds = kinds.child(kind_card(id, kind, small, cx));
        }
        return panel()
            .gap_4()
            .child(title(format!("{place} is free. What should it do?"), 22.))
            .child(kinds)
            .when(!cards, |s| s.child(div().text_color(theme::dim()).child("Or take one that is ready to use")).child(ready_pads(id, cx)));
    };
    let close = f32::from(window.viewport_size().width) < 1400.;
    let kind = Kind::of(&pad.action);
    let sure = app.confirm == Some(Confirm::ClearPad(id));
    let mut paints = div().flex().gap(px(6.));
    for c in 0..theme::PAINT.len() as u8 {
        paints = paints.child(
            div()
                .id(("paint", c as usize))
                .role(Role::RadioButton)
                .tab_index(0)
                .size(px(24.))
                .rounded_full()
                .cursor_pointer()
                .border_3()
                .border_color(if pad.colour == c { theme::text() } else { theme::panel() })
                .focus_visible(|s| s.border_color(theme::amber()))
                .bg(theme::paint(c))
                .on_click(cx.listener(move |app, _, _, cx| app.edit_pad(cx, |p| p.colour = c))),
        );
    }
    let colour = theme::paint(pad.colour);
    let kinds = Kind::ALL.map(|k| (k, SharedString::from(k.label())));
    let head = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x(px(16.))
        .gap_y(px(8.))
        .child(title(format!("Editing {}", &place[4..]), 22.))
        .child(app.text_field("pad-name", InputField::PadName, "Pad name", px(if close { 150. } else { 210. }), window, cx))
        .child(paints)
        .child(choices("pad-kind", kinds, &kind, colour, cx, |app, to, cx| {
            app.edit_pad(cx, |p| {
                if Kind::of(&p.action) != to {
                    p.action = to.new_action();
                }
            })
        }))
        .child(div().flex_1())
        .child(if sure {
            div()
                .flex()
                .items_center()
                .gap_2()
                .child("Clear this pad?")
                .child(button("clear-yes", None, "Yes, clear it", Look::Lit(theme::red()), cx, move |app, _, cx| {
                    app.confirm = None;
                    app.edit_pads(cx, |pads| {
                        pads.remove(&id);
                    });
                }))
                .child(button("clear-no", None, "Keep it", Look::Quiet, cx, |app, _, cx| {
                    app.confirm = None;
                    cx.notify();
                }))
        } else {
            div().child(button("clear-pad", Some("trash-2"), "Clear", Look::Quiet, cx, move |app, _, cx| {
                app.confirm = Some(Confirm::ClearPad(id));
                cx.notify();
            }))
        });
    panel().gap_4().child(head).child(match &pad.action {
        // Beside the picture they would leave most of a high column empty.
        PadAction::Sound(sample) => {
            let tall = page::tall(window);
            sound(app, sample, colour, (picture, if tall { 84. } else { 60. }), if tall && !small { Width::Middle } else { width }, cx)
        }
        PadAction::Voice { voice, latch } => voice_pad(voice, *latch, colour, cx),
        PadAction::Mixer { action, latch } => mixer_pad(app, action, *latch, colour, cx),
        PadAction::Midi(midi) => midi_pad(midi, colour, cx),
    })
}

fn kind_card(id: u8, kind: Kind, small: bool, cx: &mut Context<MicApp>) -> impl IntoElement {
    let colour = match kind {
        Kind::Sound => theme::exciter(),
        Kind::Voice => theme::phones(),
        Kind::Mixer => theme::big_bottom(),
        Kind::Midi => theme::compressor(),
    };
    let selector = format!("make-{}", kind.glyph());
    div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector)
        .role(Role::Button)
        .aria_label(kind.label())
        .tab_index(0)
        .flex_1()
        .min_w(px(if small { 210. } else { 180. }))
        .flex()
        .items_start()
        .gap_3()
        .p_3()
        .rounded_lg()
        .cursor_pointer()
        .bg(theme::raised())
        .hover(|s| s.bg(theme::line()))
        .focus_visible(|s| s.border_2().border_color(theme::text()))
        .on_click(cx.listener(move |app, _, _, cx| {
            if kind == Kind::Sound {
                app.choose_file(cx, move |app, file, cx| app.load_pad(id, file, cx));
                return;
            }
            app.edit_pads(cx, |pads| {
                pads.insert(
                    id,
                    Pad {
                        name: kind.short().into(),
                        colour: id % 8 + 1,
                        action: kind.new_action(),
                    },
                );
            });
        }))
        .child(icon(kind.glyph(), 26., colour))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(title(kind.label(), 19.))
                .child(div().text_size(px(13.5)).line_height(px(18.)).text_color(theme::dim()).child(kind.about())),
        )
}

/// The picture of a pad's sound with handles on its ends and fades, and the times under it.
/// `foot` adds a line under it that says how much is played.
fn wave(app: &MicApp, sample: &Sample, colour: Hsla, high: f32, foot: bool, cx: &mut Context<MicApp>) -> Div {
    let well = div().w_full().h(px(high)).px(px(12.)).rounded_md().bg(theme::well());
    let words = |glyph: &'static str, colour: Hsla, text: String| {
        div().size_full().flex().items_center().justify_center().gap_2().child(icon(glyph, 20., colour)).child(text)
    };
    let sound = match sound_of(app, sample) {
        _ if sample.file.as_os_str().is_empty() => {
            return well.child(words("music", theme::dim(), "Choose a file, or drop one on the pad.".into()));
        }
        None => return well.child(words("clock", theme::dim(), "Reading the file".into())),
        Some(PadSound { failed: Some(why), .. }) => return well.child(words("triangle-alert", theme::red(), why.clone())),
        Some(sound) => sound,
    };
    let Some((start, stop)) = ends(sample, sound) else {
        return well.child(words("triangle-alert", theme::red(), "This file is empty.".into()));
    };
    let secs = sound.secs;
    let place = move |at: f64| (at / secs) as f32;
    let (from, to) = (place(start), place(stop));
    let (rise, fall) = (place(start + sample.fade_in).min(to), place(stop - sample.fade_out).max(from));
    let status = app.state.pad_status.get(&app.selected_pad).copied().unwrap_or_default();
    let played = (status.active || status.preview).then_some(from + (to - from) * status.progress);
    let ink = theme::well();
    let fades = canvas(|_, _, _| (), move |area, (), window, _| {
        let at = |x: f32, y: f32| point(area.left() + area.size.width * x, area.top() + area.size.height * y);
        // What a fade takes away is shaded, above and under the sound alike.
        for (still, full) in [(from, rise), (to, fall)] {
            for edge in [0.0, 1.0] {
                let mut shade = PathBuilder::fill();
                shade.move_to(at(still, 0.5));
                shade.line_to(at(full, edge));
                shade.line_to(at(still, edge));
                shade.close();
                if let Ok(shade) = shade.build() {
                    window.paint_path(shade, ink.opacity(0.72));
                }
                let mut line = PathBuilder::stroke(px(2.));
                line.move_to(at(still, 0.5));
                line.line_to(at(full, edge));
                if let Ok(line) = line.build() {
                    window.paint_path(line, theme::text().opacity(if still == full { 0.0 } else { 0.6 }));
                }
            }
        }
    })
    .absolute()
    .inset_0();
    // Five to ten marks, whatever the length.
    let step = [0.1, 0.2, 0.5, 1.0, 2.0, 5.0, 10.0, 30.0, 60.0, 300.0].into_iter().find(|step| secs / step <= 10.0).unwrap_or(600.0);
    // The times of the ends stand under them, so the marks close by make room.
    let near = |t: f64| [start, stop].into_iter().any(|end| ((t - end) / secs).abs() < 0.06);
    let ends_at = [(start, from, false), (stop, to, true)].map(|(at, x, last)| {
        // Under its line, on the side of the part that plays.
        div()
            .absolute()
            .left(gpui::relative(x))
            .when(last, |s| s.ml(px(-54.)).w(px(54.)).pr_1().text_right())
            .when(!last, |s| s.pl_1())
            .text_size(px(13.))
            .line_height(px(16.))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .child(clock(at))
    });
    let ruler = div().relative().flex_none().h(px(16.)).children((0..=(secs / step) as usize).map(|i| i as f64 * step).filter(|t| t / secs < 0.96 && !near(*t)).map(|t| {
        div()
            .absolute()
            .left(gpui::relative(place(t)))
            .pl_1()
            .border_l_1()
            .border_color(theme::line())
            .text_size(px(12.))
            .line_height(px(16.))
            .text_color(theme::dim())
            .child(if step < 1.0 { format!("{t:.1}") } else if secs < 60.0 { format!("{t:.0} s") } else { duration(t) })
    })).children(ends_at);
    let handle = |edge: Edge, now: f64, cx: &mut Context<MicApp>| {
        let (x, side, about) = match edge {
            Edge::Start => (from, false, "Where the sound starts. Drag it, or use the left and right keys."),
            Edge::Stop => (to, false, "Where the sound stops. Drag it, or use the left and right keys."),
            Edge::FadeIn => (rise, true, "Drag to the right to bring the sound in gradually."),
            Edge::FadeOut => (fall, true, "Drag to the left to let the sound fade away."),
        };
        let selector = format!("edge-{edge:?}").to_lowercase();
        let grip = if side {
            div().size(px(14.)).rounded_full().border_2().border_color(theme::ink()).bg(theme::text())
        } else {
            div().w(px(4.)).h_full().rounded_sm().bg(theme::text())
        };
        div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector)
            .role(Role::Slider)
            .aria_label(about)
            .aria_value(clock(now))
            .tab_index(0)
            .absolute()
            .left(gpui::relative(x))
            // The fade grip is centred on the tip. The trim line starts below it.
            .ml(px(-9.))
            .w(px(18.))
            .flex()
            .justify_center()
            .map(|s| if side { s.top(px(-8.)).h(px(16.)).items_center() } else { s.top(px(9.)).bottom_0() })
            .rounded_sm()
            .cursor(CursorStyle::ResizeLeftRight)
            .hover(|s| s.bg(theme::text().opacity(0.14)))
            .focus_visible(|s| s.bg(theme::amber().opacity(0.4)))
            .tooltip(tip(about))
            .on_drag(edge, |_, _, _, cx| cx.new(|_| Empty))
            .on_key_down(cx.listener(move |app, event: &KeyDownEvent, _, cx| {
                let step = if event.keystroke.modifiers.shift { 1.0 } else { 0.05 };
                let by = match event.keystroke.key.as_str() {
                    "left" => -step,
                    "right" => step,
                    _ => return,
                };
                cx.stop_propagation();
                app.move_edge(edge, now + by, cx);
            }))
            .child(grip)
    };
    let cuts = vec![[0.0, from], [to, 1.01]];
    let picture = div()
        .id("pad-wave")
        .debug_selector(|| "pad-wave".into())
        .relative()
        .size_full()
        .on_drag_move(cx.listener(move |app, event: &DragMoveEvent<Edge>, _, cx| {
            let edge = *event.drag(cx);
            let (at, area) = (event.event.position, event.bounds);
            app.move_edge(edge, f64::from((at.x - area.left()) / area.size.width) * secs, cx);
        }))
        .child(waveform(sound.peaks.clone(), played, colour, vec![], cuts))
        .child(fades)
        .child(handle(Edge::Start, start, cx))
        .child(handle(Edge::Stop, stop, cx))
        .child(handle(Edge::FadeIn, start + sample.fade_in, cx))
        .child(handle(Edge::FadeOut, stop - sample.fade_out, cx));
    div().flex().flex_col().gap_2().child(well.py(px(8.)).child(picture)).child(ruler.mx(px(12.))).when(foot, |s| {
        s.children(length(app, sample, cx).map(|length| {
            length.flex_wrap().child(div().flex_1()).child(note("Drag the ends to cut it, and the round handles to fade it."))
        }))
    })
}

/// How much of the sound is played, and the way back to all of it.
fn length(app: &MicApp, sample: &Sample, cx: &mut Context<MicApp>) -> Option<Div> {
    let sound = sound_of(app, sample).filter(|s| s.failed.is_none())?;
    let (start, stop) = ends(sample, sound)?;
    let trimmed = start > 0.0 || sample.stop.is_some();
    let id = app.selected_pad;
    let field = |selector: &'static str, control: Control, value: f64, cx: &mut Context<MicApp>| {
        let spec = control.spec();
        div().id(selector).debug_selector(move || selector.to_owned())
            .role(Role::Button).aria_label(control.about()).tab_index(0)
            .flex().items_center().gap_2().px_2().h(px(28.)).rounded_md().bg(theme::well())
            .cursor_text().hover(|s| s.bg(theme::raised())).focus_visible(|s| s.bg(theme::raised()))
            .child(div().text_color(theme::dim()).child(spec.label))
            .child(crate::controls::format(&spec, value))
            .tooltip(tip(control.about()))
            .on_click(cx.listener(move |app, event: &gpui::ClickEvent, window, cx| {
                app.type_value(control, value, event.position(), window, cx);
            }))
    };
    Some(div().flex().items_center().gap_x_3().gap_y_1().min_h(px(30.))
        .child(field("pad-start", Control::PadStart(id), start, cx))
        .child(field("pad-end", Control::PadStop(id), stop, cx))
        .child(format!("Plays {}", clock(stop - start)))
        .when(trimmed, |s| {
        s.child(button("pad-whole", Some("undo-2"), "Reset trim", Look::Quiet, cx, |app, _, cx| {
            app.edit_sample(cx, |s| (s.start, s.stop) = (0.0, None))
        }))
    }))
}

/// `high` is the height of the picture and `size` that of a dial.
fn sound(app: &MicApp, sample: &Sample, colour: Hsla, (high, size): (f32, f32), width: Width, cx: &mut Context<MicApp>) -> Div {
    let small = width == Width::Small;
    let status = app.state.pad_status.get(&app.selected_pad).copied().unwrap_or_default();
    let previewing = status.preview;
    let failed = sound_of(app, sample).is_some_and(|s| s.failed.is_some());
    let id = app.selected_pad;
    let file = sample
        .file
        .file_name()
        .map_or("No file chosen yet".to_owned(), |f| f.to_string_lossy().into_owned());
    let plays = [
        (Play::OneShot, "Plays to the end".into()),
        (Play::Toggle, "Again to stop".into()),
        (Play::Hold, "Only while held".into()),
    ];
    let skin = on_rack(colour);
    let picture = div()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(icon("audio-lines", 20., colour))
                .child(div().min_w_0().truncate().child(file))
                .child(button("pad-file", Some("folder-open"), if failed { "Find the file" } else { "Choose a file" },
                    if failed { Look::Lit(theme::amber()) } else { Look::Quiet }, cx, move |app, _, cx| {
                    app.choose_file(cx, move |app, file, cx| app.load_pad(id, file, cx))
                }))
                .when(sound_of(app, sample).is_some_and(|s| s.failed.is_none()), |s| {
                    if status.active && !previewing {
                        s.child(blocked("pad-preview", "Play for me", "Already playing live. Stop it first to preview alone."))
                    } else {
                        let (glyph, label) = if previewing { ("square", "Stop preview") } else { ("play", "Play for me") };
                        s.child(
                            button("pad-preview", Some(glyph), label, if previewing { Look::Lit(colour) } else { Look::Quiet }, cx, move |app, _, _| {
                                app.send(Request::PadPreview(id))
                            })
                            .tooltip(tip("Plays it once on your speakers. Nobody else hears it, not on a call and not in a recording.")),
                        )
                    }
                })
                .when(status.active || previewing, |s| {
                    let label = if previewing { "Only you hear it" } else { "Playing live" };
                    let dot = if previewing { colour } else { theme::live() };
                    s.child(
                        div()
                            .id("pad-playing")
                            .debug_selector(|| "pad-playing".into())
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap_2()
                            .px(px(10.))
                            .h(px(30.))
                            .rounded_md()
                            .bg(theme::well())
                            .border_1()
                            .border_color(dot.opacity(0.6))
                            .child(lamp(true, dot, 9.))
                            .child(div().text_size(px(13.5)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme::text()).child(label)),
                    )
                })
                // One line less, for a window with the settings under the picture.
                .when(width == Width::Middle, |s| s.child(div().flex_1()).children(length(app, sample, cx))),
        )
        .child(wave(app, sample, colour, high, width != Width::Middle, cx));
    let press = section(
        "When I press it",
        choices("pad-play", plays, &sample.play, colour, cx, |app, to, cx| {
            app.edit_sample(cx, |s| s.play = to)
        }),
    );
    let switches = div()
        .flex()
        .flex_col()
        .items_start()
        .gap(px(8.))
        .child(toggle("pad-repeat", "Play on a loop", sample.repeat, skin, cx, |app, cx| {
            app.edit_sample(cx, |s| s.repeat = !s.repeat)
        }))
        // A press never stops a sound that plays to the end, so there is no place to carry on from.
        .when(sample.play != Play::OneShot, |s| {
            s.child(toggle("pad-resume", "Carry on where it stopped", sample.resume, skin, cx, |app, cx| {
                app.edit_sample(cx, |s| s.resume = !s.resume)
            }))
        });
    let dials = div()
        .flex()
        .gap_3()
        .child(dial(Control::PadGain, Some(sample.gain), size, skin, cx))
        .child(dial(Control::PadFadeIn, Some(sample.fade_in), size, skin, cx))
        .child(dial(Control::PadFadeOut, Some(sample.fade_out), size, skin, cx));
    // A large window has the width for them beside the picture.
    if width == Width::Large {
        let beside = div().flex().flex_col().flex_none().w(px(340.)).gap(px(22.)).child(press).child(dials).child(switches);
        return div().flex().gap(px(28.)).child(picture.flex_1().min_w_0()).child(beside);
    }
    let below = div().flex().flex_wrap().items_center().gap_x(px(48.)).gap_y(px(12.));
    div().flex().flex_col().gap(px(if small { 16. } else { 12. })).child(picture).child(below.child(press).child(dials).child(switches))
}

fn latch_choice(latch: bool, colour: Hsla, cx: &mut Context<MicApp>) -> Div {
    let options = [
        (true, "Press for on, press for off".into()),
        (false, "Only while held".into()),
    ];
    section(
        "When I press it",
        choices("pad-latch", options, &latch, colour, cx, |app, to, cx| {
            app.edit_pad(cx, |p| {
                if let PadAction::Voice { latch, .. } | PadAction::Mixer { latch, .. } = &mut p.action {
                    *latch = to;
                }
            })
        }),
    )
}

fn voice_pad(voice: &Voice, latch: bool, colour: Hsla, cx: &mut Context<MicApp>) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_4()
        .child(latch_choice(latch, colour, cx))
        .child(pedal_row(voice, cx))
}

fn mixer_pad(
    app: &MicApp,
    action: &MixerAction,
    latch: bool,
    colour: Hsla,
    cx: &mut Context<MicApp>,
) -> Div {
    let options = [
        MixerAction::Censor { file: None },
        MixerAction::TrashTalk,
        MixerAction::Fade {
            in_seconds: 1.0,
            out_seconds: 2.0,
            exclude_host: false,
        },
        MixerAction::BackChannel {
            sources: BTreeSet::new(),
        },
        MixerAction::Ducking { depth: -18.0 },
    ];
    let same = |a: &MixerAction| std::mem::discriminant(a) == std::mem::discriminant(action);
    let chosen = options.iter().position(same).unwrap_or(0);
    let labels = options
        .iter()
        .enumerate()
        .map(|(i, a)| (i, SharedString::from(mixer_story(a).0)))
        .collect::<Vec<_>>();
    let mut body = div()
        .flex()
        .flex_col()
        .gap_4()
        .child(choices("pad-action", labels, &chosen, colour, cx, move |app, i, cx| {
            let to = options[i].clone();
            app.edit_pad(cx, |p| {
                if let PadAction::Mixer { action, .. } = &mut p.action
                    && std::mem::discriminant(action) != std::mem::discriminant(&to)
                {
                    *action = to;
                }
            })
        }))
        .child(note(mixer_story(action).1).text_color(theme::text()))
        .child(latch_choice(latch, colour, cx));
    let skin = on_rack(colour);
    if !app.mixer.enabled {
        body = body.child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(icon("triangle-alert", 18., theme::amber()))
                .child("The mixer is off, so this pad has nothing to work on yet.")
                .child(button("pad-mixer-on", None, "Turn on the mixer", Look::Quiet, cx, |app, _, cx| {
                    app.edit_mixer(cx, |m| m.enabled = true)
                })),
        );
    }
    match action {
        MixerAction::Censor { file } => {
            let name = file
                .as_ref()
                .and_then(|f| f.file_name())
                .map_or("A 1 kHz bleep".to_owned(), |f| f.to_string_lossy().into_owned());
            let set = |app: &mut MicApp, to, cx: &mut Context<MicApp>| {
                app.edit_pad(cx, |p| {
                    if let PadAction::Mixer {
                        action: MixerAction::Censor { file },
                        ..
                    } = &mut p.action
                    {
                        *file = to;
                    }
                })
            };
            body = body.child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(icon("audio-lines", 20., colour))
                    .child(name)
                    .child(button("censor-file", Some("folder-open"), "Use my own sound", Look::Quiet, cx, move |app, _, cx| {
                        app.choose_file(cx, move |app, path, cx| set(app, Some(path), cx))
                    }))
                    .when(file.is_some(), |s| {
                        s.child(button("censor-bleep", None, "Use the bleep", Look::Quiet, cx, move |app, _, cx| {
                            set(app, None, cx)
                        }))
                    }),
            );
        }
        MixerAction::Fade {
            in_seconds,
            out_seconds,
            exclude_host,
        } => {
            body = body.child(
                div()
                    .flex()
                    .items_center()
                    .gap_4()
                    .child(dial(Control::PadMixFadeOut, Some(*out_seconds), 64., skin, cx))
                    .child(dial(Control::PadMixFadeIn, Some(*in_seconds), 64., skin, cx))
                    .child(toggle("fade-host", "Keep my mic up", *exclude_host, skin, cx, |app, cx| {
                        app.edit_pad(cx, |p| {
                            if let PadAction::Mixer {
                                action: MixerAction::Fade { exclude_host, .. },
                                ..
                            } = &mut p.action
                            {
                                *exclude_host = !*exclude_host;
                            }
                        })
                    })),
            );
        }
        MixerAction::Ducking { depth } => {
            body = body.child(dial(Control::PadDuckDepth, Some(*depth), 64., skin, cx));
        }
        MixerAction::BackChannel { sources } => {
            let mut row = div().flex().flex_wrap().gap_2();
            for (i, channel) in app.mixer.channels.iter().enumerate() {
                let source = channel.source.clone();
                let on = sources.contains(&source);
                let look = if on { Look::Lit(colour) } else { Look::Quiet };
                let label = channel_name(app, channel);
                row = row.child(button(
                    format!("private-{i}"),
                    on.then_some("check"),
                    label,
                    look,
                    cx,
                    move |app, _, cx| {
                        let source = source.clone();
                        app.edit_pad(cx, |p| {
                            if let PadAction::Mixer {
                                action: MixerAction::BackChannel { sources },
                                ..
                            } = &mut p.action
                                && !sources.remove(&source)
                            {
                                sources.insert(source);
                            }
                        })
                    },
                ));
            }
            body = body.child(section("Who is in the private talk", row));
        }
        MixerAction::TrashTalk => {}
    }
    body
}

fn edit_midi(app: &mut MicApp, cx: &mut Context<MicApp>, change: impl FnOnce(&mut Midi)) {
    app.edit_pad(cx, |p| {
        if let PadAction::Midi(midi) = &mut p.action {
            change(midi);
        }
    });
}

fn midi_pad(midi: &Midi, colour: Hsla, cx: &mut Context<MicApp>) -> Div {
    let kinds = [(true, "Note".into()), (false, "Control change".into())];
    let skin = on_rack(colour);
    div()
        .flex()
        .flex_wrap()
        .items_end()
        .gap_5()
        .child(section(
            "Message",
            choices("midi-kind", kinds, &midi.note, colour, cx, |app, to, cx| {
                edit_midi(app, cx, |m| m.note = to)
            }),
        ))
        .child(stepper("Channel", "midi-channel", midi.channel, 1, 16, cx, |m, v| m.channel = v))
        .child(stepper("Number", "midi-number", midi.number, 0, 127, cx, |m, v| m.number = v))
        .child(stepper("Value", "midi-value", midi.value, 0, 127, cx, |m, v| m.value = v))
        .child(toggle("midi-press", "Send when pressed", midi.on_press, skin, cx, |app, cx| {
            edit_midi(app, cx, |m| m.on_press = !m.on_press)
        }))
        .child(toggle("midi-release", "Send when let go", midi.on_release, skin, cx, |app, cx| {
            edit_midi(app, cx, |m| m.on_release = !m.on_release)
        }))
}

fn stepper(
    label: &'static str,
    id: &'static str,
    value: u8,
    min: u8,
    max: u8,
    cx: &mut Context<MicApp>,
    set: impl Fn(&mut Midi, u8) + Copy + 'static,
) -> Div {
    section(
        label,
        div()
            .flex()
            .items_center()
            .gap_1()
            .child(button(format!("{id}-less"), None, "−", Look::Quiet, cx, move |app, _, cx| {
                edit_midi(app, cx, |m| set(m, value.saturating_sub(1).max(min)))
            }))
            .child(div().w(px(38.)).text_center().child(value.to_string()))
            .child(button(format!("{id}-more"), None, "+", Look::Quiet, cx, move |app, _, cx| {
                edit_midi(app, cx, |m| set(m, value.saturating_add(1).min(max)))
            })),
    )
}
