//! Around the steps of the Sound page: the mic's own controls, the pedals, and the programs that hear
//! the result.
use crate::{
    app::{Assist, MicApp},
    controls::{
        Control, Look, about, blocked, button, choices, DIAL_WIDTH, dial, dial_beside, dial_in, lamp, menu, note, on_plate,
        panel, plate, tip, title, toggle,
    },
    editors::{Choice, Starts},
    history, theme,
    voice::{Pedal, ROOMS},
    workers::{GainRequest, LISTEN},
};
use gpui::{Context, Div, FontWeight, Hsla, div, prelude::*, px, relative};
use xdm100_core::{
    ipc::{Hears, Listener, Request},
    mixer::{Echo, Megaphone, Mix, Reverb, Robot, Room, Voice},
    protocol::Firmware,
    settings::{ButtonMode, HighPass},
};

/// Shown when the mixer has more microphones than the XDM-100.
pub fn which_mic(app: &MicApp, cx: &mut Context<MicApp>) -> Option<Div> {
    let mics: Vec<_> = app
        .mixer
        .channels
        .iter()
        .filter(|c| c.source.is_mic())
        .map(|c| (c.source.clone(), crate::mixer_view::channel_name(app, c)))
        .collect();
    (mics.len() > 1).then(|| {
        choices("which-mic", mics, &app.sound_of, theme::cream(), cx, |app, source, cx| {
            app.sound_of = source;
            cx.notify();
        })
    })
}

pub fn input(app: &MicApp, xdm: bool, small: bool, low: bool, tall: bool, cx: &mut Context<MicApp>) -> Div {
    let trim = app
        .mixer
        .channels
        .iter()
        .position(|c| c.source == app.sound_of);
    let gain = match trim {
        _ if xdm => (Control::Gain, app.gain.map(f64::from)),
        Some(i) => (Control::Trim(i), Some(app.mixer.channels[i].gain)),
        None => (Control::Gain, None),
    };
    let setting_up = crate::sound_view::setting_up(app);
    let (words, advice, colour) = match &app.assist {
        _ if setting_up => ("The set-up is listening".to_owned(), "", theme::live()),
        Assist::Listening => ("Talk now, as you do on calls".to_owned(), "", theme::live()),
        Assist::Done(result) if !xdm || app.output.held < crate::history::FLOOR => (result.clone(), "", theme::live()),
        _ if !xdm => ("How loud this mic is in the mixer".to_owned(), "", theme::ink()),
        _ => verdict(app),
    };
    let able = match (&app.assist, app.gain) {
        _ if app.state.mic.is_none() => on_paint(blocked("assist", "Set gain", "Connect the mic first")),
        (_, None) => on_paint(blocked("assist", "Set gain", "Waiting for PipeWire to report the mic gain")),
        _ if app.muted() => on_paint(blocked("assist", "Set gain", "Unmute the mic first")),
        (Assist::Listening, _) => on_paint(blocked("assist", "Listening", "Keep talking")),
        _ => button("assist", Some("wand"), "Set gain", Look::InkChosen, cx, |app, _, cx| {
            app.assist = Assist::Listening;
            let _ = app.workers.gain.send(GainRequest::Assist);
            cx.notify();
        })
        .tooltip(tip(format!(
            "Press, then talk normally for {} seconds. It finds the right gain for your voice.",
            LISTEN.as_secs()
        ))),
    };
    let judged = div()
        .flex()
        .items_center()
        .gap_2()
        .flex_1()
        .min_w_0()
        .child(lamp(true, colour, 13.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(about(words).font_weight(FontWeight::SEMIBOLD))
                .when(!advice.is_empty(), |s| s.child(about(advice).text_size(px(13.)).line_height(px(16.)))),
        );
    let rumble = div()
        .debug_selector(|| "rumble-row".into())
        .flex()
        .flex_none()
        .items_center()
        .justify_between()
        .gap_2()
        .child(
            div()
                .id("rumble")
                .whitespace_nowrap()
                .tooltip(tip("Removes the low rumble of desks, fans and traffic below this pitch. Voices start above it."))
                .child("Cut rumble"),
        )
        // The set-up turns it off to hear the plain mic, and it comes back by itself.
        .child(if setting_up && app.before_tune.is_some() { div().child(on_paint(blocked("rumble-later", "Paused", "The set-up listens to the plain mic. Your choice comes back by itself"))) } else { rumble_choice(app, cx) });
    if small {
        // One low row, so that the open step follows at once. The rumble has a card of its own.
        let row = div().debug_selector(|| "gain-strip".into()).flex().items_center().gap_4().child(dial_beside(gain.0, gain.1, 40., on_plate(), cx)).child(judged);
        return plate(theme::cream()).px(px(14.)).py(px(4.)).child(if xdm { row.child(able) } else { row.child(rumble) });
    }
    let plate = plate(theme::cream()).px(px(18.)).py(px(14.)).gap(px(10.));
    let head = div()
        .flex()
        .flex_none()
        .items_center()
        .justify_between()
        .gap_2()
        .child(title("The mic", 23.))
        .when(xdm, |s| s.child(able));
    // Higher than this a voice looks like spikes, and its numbers take the rest.
    let heard = div().relative().flex_1().min_h(px(0.)).when(tall, |s| s.flex_basis(px(560.)).max_h(px(560.))).rounded_sm().overflow_hidden().bg(theme::well()).child(level_story(app));
    plate
        .child(head)
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap_3()
                .child(dial(gain.0, gain.1, if low { 84. } else { 104. }, on_plate(), cx))
                .child(judged),
        )
        .child(heard)
        .when(tall, |s| s.child(levels(app)))
        .child(rumble)
}

/// The last seconds in numbers, where the picture leaves room for them.
fn levels(app: &MicApp) -> Div {
    let past = app.history.borrow();
    let heard = app.state.mic.is_some() && !app.muted();
    let rows = [
        ("Your loudest word", past.loudness(history::SPAN).map(|[loudest, _]| loudest)),
        ("Most of your words", past.words(|r| r.input)),
        ("The room between them", past.under(0.1, |r| r.input)),
    ];
    div().flex().flex_col().flex_grow_1().flex_shrink_0().children(rows.map(|(name, db)| {
        let db = db.filter(|db| heard && *db > -90.0).map_or("...".to_owned(), |db| format!("{db:.0} dB"));
        div().flex().flex_1().max_h(px(76.)).items_center().justify_between().gap_2().border_t_1().border_color(theme::ink().opacity(0.18)).child(about(name).text_size(px(15.))).child(title(db, 26.))
    }))
}

fn rumble_choice(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    let high_pass = [
        (HighPass::Off, "Off".into()),
        (HighPass::Low, "75 Hz".into()),
        (HighPass::High, "150 Hz".into()),
    ];
    choices("high-pass", high_pass, &app.sound().high_pass, theme::cream(), cx, |app, to, cx| {
        app.edit_sound(cx, |s| s.high_pass = to)
    })
}

/// The same with a name of its own, for a small window.
pub fn rumble_card(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    plate(theme::cream())
        .px(px(18.))
        .py(px(8.))
        .gap(px(6.))
        .child(div().child(title("Cut rumble", 21.)).child(about("Desks, fans and traffic, under your voice.")))
        .child(rumble_choice(app, cx))
}

/// The last seconds of the mic, with the part where loud words belong. It shows what a turn of the gain did.
fn level_story(app: &MicApp) -> Div {
    let past = app.history.clone();
    let there = app.state.mic.is_some();
    let [low_db, high_db] = crate::header::GOOD;
    let zones = [
        ([history::FLOOR, low_db], theme::text().opacity(0.62)),
        ([low_db, high_db], theme::live()),
        ([high_db, 0.0], theme::red()),
    ];
    let words = |text: String| div().absolute().text_size(px(12.)).line_height(px(14.)).child(text);
    let [low, high] = crate::header::GOOD.map(history::level_height);
    div()
        .absolute()
        .inset_0()
        .child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .top(relative(1.0 - high))
                .h(relative(high - low))
                .bg(theme::live().opacity(0.14)),
        )
        .when(there, |s| {
            s.child(
                gpui::canvas(|_, _, _| (), move |area, (), window, _| history::paint_zones(area, &past.borrow(), zones, window))
                    .absolute()
                    .inset_0(),
            )
        })
        .child(words("Loud words belong in the green".into()).text_color(theme::text()).left(px(58.)).top(px(3.)))
        .children(crate::header::GOOD.map(|db| {
            // Inside the green at its two ends, over the oldest voice and not the newest.
            let at = words(format!("{db:.0} dB")).text_color(theme::text()).px(px(4.)).rounded_sm().bg(theme::well().opacity(0.8)).left(px(6.)).top(relative(1.0 - history::level_height(db)));
            if db == crate::header::GOOD[0] { at.mt(px(-15.)) } else { at.mt(px(2.)) }
        }))
}

/// A blocked button on a painted plate, where grey words are hard to read.
fn on_paint(button: gpui::Stateful<Div>) -> gpui::Stateful<Div> {
    button.bg(theme::ink()).text_color(theme::cream()).border_color(theme::ink())
}

/// What the level of the last words in a mic check was like, and what to do about it.
pub fn checked(app: &MicApp) -> Option<(&'static str, &'static str, Hsla)> {
    let level = app.state.check.as_ref()?.level_db?;
    let full = app.gain.is_some_and(|db| db > xdm100_core::gain::MAX_DB - 0.5);
    Some(match level {
        l if l < -45 => ("Very quiet", if full { "Come closer to the mic." } else { "Turn the gain up, or come closer." }, theme::red()),
        l if l < -32 => ("A little quiet", if full { "Come a little closer." } else { "A little more gain helps." }, theme::amber()),
        l if l < -14 && full => ("Loud enough", "No gain is left, so stay this close.", theme::live()),
        l if l < -14 => ("Loud enough", "", theme::live()),
        _ => ("Loud", "Turn the gain down.", theme::amber()),
    })
}

/// Whether the level is right, in words, from what was said in the last seconds.
pub fn verdict(app: &MicApp) -> (String, &'static str, Hsla) {
    if app.state.mic.is_none() {
        return ("No level".into(), "", theme::amber());
    }
    if app.muted() {
        return ("Muted".into(), "", theme::red());
    }
    // During a check its last words count, and both places say the same.
    if let Some((words, advice, colour)) = checked(app) {
        return (words.into(), advice, colour);
    }
    let (words, advice, colour) = match app.history.borrow().loudness(6.0) {
        None => ("Say something", "to check your level.", theme::amber()),
        Some([loudest, _]) if loudest > -1.0 => ("Too loud", "It distorts. Turn the gain down.", theme::red()),
        Some([loudest, _]) if loudest > -4.0 => ("Nearly too loud", "A little less gain is safer.", theme::amber()),
        Some([_, most]) if most < -36.0 => ("Very quiet", "Come closer, or turn the gain up.", theme::red()),
        Some([_, most]) if most < -28.0 => ("A little quiet", "A hand's width from the mic is best.", theme::amber()),
        // The set-up and the mic check say the same of it.
        Some(_) if app.gain.is_some_and(|db| db > xdm100_core::gain::MAX_DB - 0.5) => {
            ("Loud enough", "No gain is left, so stay this close.", theme::live())
        }
        Some(_) => ("Loud enough", "", theme::live()),
    };
    (words.into(), advice, colour)
}

pub fn headphones(app: &MicApp, low: bool, cx: &mut Context<MicApp>) -> Div {
    let able = app.firmware().is_none_or(Firmware::can_monitor);
    let on = app.settings.monitoring && able;
    let level = able.then_some(app.settings.monitor_level);
    let words = "You hear yourself in headphones plugged into the mic, with no delay.";
    let switch = if able {
        toggle("monitoring", if on { "On" } else { "Off" }, on, on_plate(), cx, |app, cx| {
            app.edit(cx, |s| s.monitoring = !s.monitoring)
        })
    } else {
        div().id("monitoring-needs-update").child("Needs firmware 1.1.0")
    };
    let turn = dial(Control::MonitorLevel, level, if low { 52. } else { 72. }, on_plate().lit(on), cx);
    let turn = div().when(!on, |s| s.opacity(0.82)).child(turn);
    let plate = plate(theme::mix(theme::phones(), theme::cream(), if on { 0.1 } else { 0.8 })).px(px(18.)).py(px(if low { 6. } else { 12. }));
    if low {
        return plate.child(
            div()
                .id("headphones")
                .flex()
                .items_center()
                .justify_between()
                .gap_3()
                .tooltip(tip(words))
                .child(div().child(title("Headphones", 21.)).child(note("You, with no delay").text_color(theme::ink().opacity(0.8))).child(switch))
                .child(turn),
        );
    }
    plate
        .gap_1()
        .child(div().flex().items_center().justify_between().gap_3().child(title("Headphones", 23.)).child(switch))
        .child(div().flex().items_center().gap_3().child(turn).child(about(words).flex_1().min_w_0()))
}

/// What a press on the knob of the mic does, for the Settings page.
pub fn knob_press(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    let presses = [
        (ButtonMode::Mute, "Mutes the mic".into()),
        (ButtonMode::Monitor, "Turns hearing yourself on and off".into()),
    ];
    let story = match app.settings.button {
        ButtonMode::Mute => "One press mutes you in every app. Press again to be heard.",
        ButtonMode::Monitor => "One press lets you hear yourself in headphones plugged into the mic. Then mute from here, or with a key.",
    };
    panel()
        .child(title("Pressing the knob on the mic", 22.))
        .child(choices("knob-press", presses, &app.settings.button, theme::cream(), cx, |app, to, cx| app.edit(cx, |s| s.button = to)))
        .child(note(story))
}

/// The six effects as the editor of their step.
pub fn pedals(app: &MicApp, small: bool, window: &gpui::Window, cx: &mut Context<MicApp>) -> Div {
    let (wide, below) = (crate::editors::wide(window), crate::sound_view::voice_below(app, window));
    let (low, huge) = (crate::header::low(window), crate::header::huge(window));
    let gap = px(if small || (low && !wide) { 10. } else { 12. });
    // A line each, and with room for two beside each other the live voice stands under them. A laptop has the height for
    // boxes only.
    // A large monitor has the height for them to be high, with large dials.
    let lines = !small && (!below || huge) && !low;
    let high = f32::from(window.viewport_size().height);
    // Three over three with a picture each. Lower than this the pictures are too flat to say anything.
    let pictures = huge || (lines && wide && high >= 980.0);
    // A laptop between the two has room for neither: two columns, with the words beside the dials.
    let compact = low && !wide && !small;
    let large = if crate::header::huge(window) { 96. } else { 72. };
    let boxes = Pedal::ALL.map(|pedal| {
        let (shape, columns) = match pedal {
            _ if lines => (Shape::Line, 1),
            _ if compact => (Shape::Compact, 1),
            // In twelve columns: two over four.
            Pedal::Reverb if wide => (Shape::Box(large), 5),
            Pedal::Echo if wide => (Shape::Box(large), 7),
            _ if wide => (Shape::Box(large), 3),
            Pedal::Reverb => (Shape::Box(62.), 3),
            Pedal::Echo => (Shape::Box(46.), 3),
            Pedal::Disguise => (Shape::Strip, 6),
            _ => (Shape::Box(62.), 2),
        };
        let shape = match shape {
            Shape::Line if huge => Shape::Tall { picture: high > 1560.0, dial: 88. },
            Shape::Line if pictures => Shape::Tall { picture: true, dial: 60. },
            _ => shape,
        };
        pedal_box(&app.mixer.voice, shape, pedal, cx).min_w_0().col_span(columns)
    });
    let there = app.state.mic.is_some() && !app.muted() && app.state.check.is_none();
    let head = div()
        .flex()
        .flex_none()
        .items_center()
        .gap_4()
        .min_h(px(if small || low { 34. } else { 50. }))
        .child(
            div().flex_1().min_w_0().child(title("Effects", if small { 21. } else { 28. })).when(!small && !low, |s| {
                s.child(note(if wide {
                    "For fun, and heard by every app, calls too. While one is on, a yellow button at the top of every page turns it off."
                } else {
                    "For fun. Every app hears them, calls too."
                }))
            }),
        )
        .when(there, |s| {
            s.child(
                button("effects-hear", Some("play"), "Hear yourself with them", Look::Quiet, cx, |app, _, _| {
                    app.send(Request::MicCheck(true))
                })
                .tooltip(tip("Say something, and it plays you back with the effects that are on.")),
            )
        });
    panel()
        .gap(gap)
        .map(|s| if small { s.p_3() } else { s.px(px(22.)).py(px(14.)) })
        .when(compact, |s| s.py_2().gap_2())
        .child(head)
        .when(!small && !huge, |s| s.child(crate::editors::choose(scenes(app), if compact { Starts::Bare } else { Starts::Dark }, cx).flex_none()))
        .when(huge, |s| s.child(scene_cards(app, cx)))
        .map(|s| {
            let grid = div().grid().gap(gap).grid_cols(match (lines, wide) {
                _ if compact => 2,
                _ if pictures => 3,
                (true, true) => 2,
                (true, false) => 1,
                (false, true) => 12,
                _ => 6,
            });
            if lines && wide && !pictures {
                let live = div().flex().flex_col().flex_1().min_h(px(220.)).child(crate::editors::voice(app).flex_1());
                s.child(grid.flex_none().children(boxes)).child(live)
            } else {
                s.child(grid.map(|s| if lines && !pictures { s.flex_none() } else { s.flex_1().min_h_0() }).children(boxes))
            }
        })
}

/// Several effects at once, to start from.
fn scenes(app: &MicApp) -> Vec<Choice> {
    let hall = |mix| Reverb { room: Room::LargeHall, mix, ..Reverb::default() };
    let echo = |delay, mix| Echo { delay, mix, ..Echo::default() };
    let scenes: [(&str, &str, Voice); 6] = [
        ("Hall", "A church or a theatre around you.", Voice { reverb: Some(hall(0.45)), ..Voice::default() }),
        ("Phone", "Thin, as down a long line.", Voice { megaphone: Some(Megaphone { mix: 1.0, drive: 0.15 }), ..Voice::default() }),
        ("Stadium", "Over the speakers, with the echo of the stands.", Voice {
            megaphone: Some(Megaphone { mix: 0.7, drive: 0.35 }),
            echo: Some(echo(0.38, 0.4)),
            reverb: Some(hall(0.3)),
            ..Voice::default()
        }),
        ("Giant", "Very deep, in a cave.", Voice { pitch: Some(-6.0), reverb: Some(hall(0.35)), ..Voice::default() }),
        ("Alien", "Metal, with a short echo.", Voice {
            robot: Some(Robot { kind: 2, mix: 0.8 }),
            echo: Some(echo(0.09, 0.45)),
            ..Voice::default()
        }),
        ("Helium", "High and quick, as from a balloon.", Voice { pitch: Some(6.0), ..Voice::default() }),
    ];
    scenes
        .into_iter()
        .map(|(name, words, voice)| Choice {
            id: format!("scene-{}", name.to_lowercase()),
            name,
            words,
            chosen: app.mixer.voice == voice,
            pick: Box::new(move |app, cx| app.edit_voice(false, cx, |v| *v = voice.clone())),
        })
        .collect()
}

/// The same with their words in sight, for a large monitor.
fn scene_cards(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    let cards: Vec<_> = scenes(app).into_iter().map(|c| crate::editors::choice_card(c, true, cx)).collect();
    div()
        .flex()
        .flex_col()
        .flex_none()
        .gap_2()
        .child(title("Start from", 20.))
        .child(div().flex().gap_3().children(cards))
}

/// Programs that use a microphone, each one row however many streams it opens. With the mixer on, each has a choice of
/// what it hears.
pub fn hearers(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    let mut programs: Vec<(&str, Vec<&Listener>)> = Vec::new();
    for listener in &app.state.listeners {
        match programs.iter_mut().find(|(name, _)| *name == listener.name) {
            Some((_, more)) => more.push(listener),
            None => programs.push((&listener.name, vec![listener])),
        }
    }
    let (mixing, muted, there) = (app.mixer.enabled, app.muted(), app.state.mic.is_some());
    let mut list = div().flex().flex_wrap().gap_2();
    for (name, streams) in &programs {
        let first = streams[0];
        let other = matches!(first.hears, Hears::Other(_));
        let (what, colour) = match &first.hears {
            Hears::Other(mic) => (format!("Uses {mic}"), theme::amber()),
            _ if !there => ("No mic".into(), theme::amber()),
            _ if muted => ("Hears nothing".into(), theme::red()),
            _ => ("Hears you now".into(), theme::live()),
        };
        let level = match &first.hears {
            _ if muted || other || !there => 0.0,
            Hears::Mix(mix) => app.mix_meters.get(mix).map_or(0.0, |p| 1.0 + p[0].level.max(-60.0) / 60.0),
            _ => app.trail.borrow().now(),
        };
        let ids: Vec<u32> = streams.iter().map(|l| l.id).collect();
        let ways = [("Your sound", Hears::Xdm100), ("Call mix", Hears::Mix(Mix::Chat)), ("Stream mix", Hears::Mix(Mix::Stream))];
        let shown = ways.iter().find(|(_, h)| *h == first.hears).map_or("Another mic", |(n, _)| n);
        let items = ways.iter().map(|(n, h)| ((*n).into(), *h == first.hears)).collect();
        let row = div()
            .flex()
            .flex_1()
            .min_w(px(270.))
            // The choice belongs to the name, so it stays near it on a wide page.
            .when(programs.len() > 1, |s| s.max_w(px(520.)))
            .items_center()
            .gap_2()
            .px_3()
            .py_2()
            .rounded_md()
            .bg(theme::raised().opacity(0.55))
            .child(lamp(true, colour, 12.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(title((*name).to_owned(), 18.).truncate())
                    .child(div().text_size(px(13.)).line_height(px(16.)).text_color(theme::dim()).truncate().child(what))
                    .child(
                        div().mt_1().h(px(5.)).rounded_full().bg(theme::well()).child(
                            div().h_full().rounded_full().w(relative(level.clamp(0.0, 1.0))).bg(colour),
                        ),
                    ),
            )
            .when(mixing, |s| {
                s.child(menu(app, format!("listener-{}", first.id), shown, items, cx, move |app, i, cx| {
                    let hears = ways[i].1.clone();
                    let to = if let Hears::Mix(mix) = hears { Some(mix) } else { None };
                    for id in &ids {
                        if let Some(l) = app.state.listeners.iter_mut().find(|l| l.id == *id) {
                            l.hears = hears.clone();
                        }
                        app.send(Request::RouteListener { id: *id, to });
                    }
                    cx.notify();
                }))
            });
        list = list.child(row);
    }
    if programs.is_empty() && let Some(call) = &app.call {
        note(format!("Checking which microphone {} uses.", call.app))
    } else if programs.is_empty() {
        note("None now. Start a call or a recording, and what it hears is chosen here.")
    } else {
        list
    }
}

fn paint_of(pedal: Pedal) -> Hsla {
    match pedal {
        Pedal::Reverb => theme::big_bottom(),
        Pedal::Echo => theme::paint(7),
        Pedal::Pitch => theme::paint(5),
        Pedal::Robot => theme::paint(3),
        Pedal::Megaphone => theme::compressor(),
        Pedal::Disguise => theme::phones(),
    }
}

/// The six effects of the selected pad.
pub fn pedal_row(voice: &Voice, cx: &mut Context<MicApp>) -> Div {
    let mut row = div().flex().flex_wrap().gap_3();
    for pedal in Pedal::ALL {
        row = row.child(pedal_box(voice, Shape::Pad, pedal, cx));
    }
    row
}

/// How an effect is shown.
#[derive(Clone, Copy, PartialEq)]
enum Shape {
    /// On a pad.
    Pad,
    /// Its dials under its name, this large.
    Box(f32),
    /// Its name and its choice, without dials.
    Strip,
    /// All in one row.
    Line,
    /// Large, with its dials under its words, and with height enough a picture of what it does.
    Tall { picture: bool, dial: f32 },
    /// Its name over its words and its dials, side by side.
    Compact,
}

fn pedal_box(voice: &Voice, shape: Shape, pedal: Pedal, cx: &mut Context<MicApp>) -> Div {
    let (of_pad, strip, line) = (shape == Shape::Pad, shape == Shape::Strip, shape == Shape::Line);
    let size = match shape {
        Shape::Pad => 48.,
        Shape::Box(size) => size,
        Shape::Strip | Shape::Line => 40.,
        Shape::Compact => 36.,
        Shape::Tall { dial, .. } => dial,
    };
    let on = pedal.is_on(voice);
    let does = match voice.pitch {
        Some(p) if pedal == Pedal::Pitch && p.abs() < 0.05 => "No change at 0. Turn it down or up.",
        _ => pedal.about(),
    };
    let colour = paint_of(pedal);
    let id = format!(
        "{}-{}",
        if of_pad { "pad-pedal" } else { "pedal" },
        pedal.label().to_lowercase()
    );
    let mut dials = div().flex().map(|s| if of_pad { s.flex_wrap().items_end() } else if matches!(shape, Shape::Box(size) if size >= 72.) { s.flex_1().items_center().gap(px(10.)) } else { s.flex_1().items_center().justify_around() });
    for &param in pedal.params() {
        let control = if of_pad { Control::PadVoice(param) } else { Control::Voice(param) };
        // The five of the echo stand as close as their names allow.
        let wide = match shape {
            Shape::Compact if pedal == Pedal::Echo => 46.,
            Shape::Tall { dial: 60., .. } => 60.,
            _ => DIAL_WIDTH,
        };
        dials = dials.child(dial_in(wide, control, param.get(voice), size, on_plate().lit(on), cx));
    }
    let mut kind = match pedal {
        Pedal::Disguise => {
            // It has no strength of its own: it takes the pitch, and 5 semitones down without one.
            let up = voice.pitch.is_some_and(|p| p > 0.0);
            let id = if of_pad { "pad-disguise-way" } else { "disguise-way" };
            let ways = [(false, "Lower".into()), (true, "Higher".into())];
            let ways = choices(id, ways, &up, theme::cream(), cx, move |app, up, cx| {
                app.edit_voice(of_pad, cx, |v| {
                    v.disguise = true;
                    v.pitch = up.then_some(5.0);
                })
            })
            .when(!on, |s| s.opacity(0.82));
            if strip || line || matches!(shape, Shape::Compact | Shape::Tall { .. }) {
                Some(ways.into_any_element())
            } else {
                dials = dials.child(ways.py_4());
                None
            }
        }
        _ if !on => None,
        Pedal::Reverb => {
            let room = voice.reverb.as_ref().map(|r| r.room).unwrap_or_default();
            let at = ROOMS.iter().position(|(r, _)| *r == room).unwrap_or(0);
            let id = if of_pad { "pad-room" } else { "room" };
            let next = button(id, None, ROOMS[at].1, Look::Ink, cx, move |app, _, cx| {
                app.edit_voice(of_pad, cx, |v| {
                    if let Some(reverb) = &mut v.reverb {
                        reverb.room = ROOMS[(at + 1) % ROOMS.len()].0;
                    }
                })
            });
            Some(next.tooltip(tip("The size of the space. Click for the next one.")).into_any_element())
        }
        Pedal::Robot => {
            let kind = voice.robot.as_ref().map_or(1, |r| r.kind);
            let id = if of_pad { "pad-robot-kind" } else { "robot-kind" };
            let next = button(id, None, format!("Robot {kind}"), Look::Ink, cx, move |app, _, cx| {
                app.edit_voice(of_pad, cx, |v| {
                    if let Some(robot) = &mut v.robot {
                        robot.kind = kind % 3 + 1;
                    }
                })
            });
            Some(next.tooltip(tip("There are three robots. Click for the next one.")).into_any_element())
        }
        _ => None,
    };
    let switch = toggle(id, if of_pad { if on { "On" } else { "Off" } } else { "" }, on, on_plate(), cx, move |app, cx| {
        app.flip_pedal(of_pad, pedal, cx)
    });
    let colour = theme::mix(colour, theme::cream(), 0.22);
    let plate = plate(if on { colour } else { theme::faded(colour) });
    if let Shape::Tall { picture, dial } = shape {
        let slim = dial < 88.;
        let bare = pedal.params().is_empty();
        return plate
            .px(px(if slim { 16. } else { 22. }))
            .py(px(if slim { 10. } else { 16. }))
            .gap(px(if slim { 5. } else { 10. }))
            .min_h(px(if bare { 120. } else if slim { 200. } else { 236. }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_4()
                    .child(title(pedal.label(), if slim { 22. } else { 26. }).flex_1().min_w_0())
                    .children(kind)
                    .child(switch),
            )
            .child(about(does))
            .map(|s| {
                let few = pedal.params().len() <= 2;
                let dials = (!bare).then(|| dials.flex_none().gap(px(18.)));
                if !picture {
                    return s.children(dials.map(|d| d.justify_start().pt(px(8.))));
                }
                let seen = crate::effect_view::picture(voice, pedal, colour, on);
                if few {
                    // One or two dials under the picture would leave the rest of their row empty.
                    s.child(div().flex().flex_1().min_h_0().gap(px(if slim { 10. } else { 22. })).child(seen.min_w_0()).children(dials.map(|d| if slim { d.gap(px(6.)) } else { d })))
                } else {
                    s.child(seen).children(dials.map(|d| if slim && pedal.params().len() > 3 { d.justify_between().gap_0() } else if slim { d.justify_start() } else { d.justify_start().gap(px(30.)).pt(px(8.)) }))
                }
            });
    }
    if line {
        // Five dials leave room for a few words.
        let words = about(if pedal == Pedal::Echo { "Repeats what you say." } else { does });
        // Without dials its choice stands where they are.
        let (kind, choice) = if pedal.params().is_empty() { (None, kind) } else { (kind, None) };
        return plate
            .flex_row()
            .items_center()
            .gap_3()
            .h(px(86.))
            .px(px(14.))
            .child(switch)
            .child(div().flex_1().min_w_0().child(title(pedal.label(), 21.)).map(|s| match kind {
                Some(kind) => s.child(div().flex().pt(px(3.)).child(kind)),
                None => s.child(words),
            }))
            .children(choice)
            .child(dials.flex_none());
    }
    if shape == Shape::Compact {
        let count = pedal.params().len();
        let choice = if count == 0 { None } else { Some(kind.take()).flatten() };
        return plate
            .justify_between()
            .px(px(10.))
            .py(px(7.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(title(pedal.label(), 20.).flex_1().min_w_0().truncate())
                    .children(choice)
                    .child(switch),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    // Three dials or more take the width.
                    .when(count < 3, |s| s.child(about(does).flex_1().min_w_0()))
                    .children(kind)
                    .when(count > 0, |s| s.child(dials.when(count < 3, |s| s.flex_none().gap_2()))),
            );
    }
    plate
        .flex_1()
        .min_w(px(if of_pad { 180. } else { 186. }))
        .justify_between()
        .gap_1()
        .px(px(18.))
        .py(px(if of_pad { 12. } else { 9. }))
        .child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(title(pedal.label(), 22.).when(!strip, |s| s.flex_1().min_w_0()))
                .when(strip, |s| s.child(about(does).flex_1().min_w_0()))
                .children(kind)
                .child(switch),
        )
        .when(!strip, |s| s.child(about(does)).child(dials))
}
