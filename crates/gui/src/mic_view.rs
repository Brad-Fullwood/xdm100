//! Around the steps of the Sound page: the mic's own controls, the pedals, and the programs that hear
//! the result.
use crate::{
    app::{Assist, MicApp},
    controls::{
        Control, Look, about, blocked, button, choices, dial, lamp, menu, note, on_plate,
        panel, plate, tip, title, toggle,
    },
    theme,
    voice::{Pedal, ROOMS},
    workers::{GainRequest, LISTEN},
};
use gpui::{Context, Div, FontWeight, Hsla, div, prelude::*, px, relative};
use xdm100_core::{
    ipc::{Hears, Listener, Request},
    mixer::{Mix, Voice},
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

pub fn input(app: &MicApp, xdm: bool, small: bool, low: bool, cx: &mut Context<MicApp>) -> Div {
    let high_pass = [
        (HighPass::Off, "Off".into()),
        (HighPass::Low, "75 Hz".into()),
        (HighPass::High, "150 Hz".into()),
    ];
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
    let (words, colour) = match &app.assist {
        _ if setting_up => ("The set-up is listening".to_owned(), theme::live()),
        Assist::Listening => ("Talk now, as you do on calls".to_owned(), theme::live()),
        Assist::Done(result) if !xdm || app.output.held < crate::history::FLOOR => (result.clone(), theme::live()),
        _ if !xdm => ("How loud this mic is in the mixer".to_owned(), theme::ink()),
        _ => verdict(app),
    };
    let able = match (&app.assist, app.gain) {
        _ if app.gain.is_none() || app.state.mic.is_none() => on_paint(blocked("assist", "Set it for me", "Connect the mic first")),
        _ if app.muted() => on_paint(blocked("assist", "Set it for me", "Unmute the mic first")),
        (Assist::Listening, _) => on_paint(blocked("assist", "Listening", "Keep talking")),
        _ => button("assist", Some("wand"), "Set it for me", Look::InkChosen, cx, |app, _, cx| {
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
        .child(about(words).flex_1().min_w_0().font_weight(FontWeight::SEMIBOLD));
    let rumble = div()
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
        .child(choices("high-pass", high_pass, &app.sound().high_pass, theme::cream(), cx, |app, to, cx| {
            app.edit_sound(cx, |s| s.high_pass = to)
        }));
    let head = div()
        .flex()
        .flex_none()
        .items_center()
        .justify_between()
        .gap_2()
        .child(title("The mic", if small { 21. } else { 23. }))
        .when(xdm, |s| s.child(able));
    let plate = plate(theme::cream()).px(px(18.)).py(px(if small { 10. } else { 14. })).gap(px(if small { 6. } else { 10. }));
    if small {
        // Its gain is with the dials of the open step, which come first in a small window.
        let gain = (!xdm).then(|| dial(gain.0, gain.1, 58., on_plate(), cx));
        return plate.child(head).child(div().flex().items_center().gap_3().children(gain).child(judged)).child(rumble);
    }
    plate
        .child(head)
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap_3()
                .child(dial(gain.0, gain.1, if low { 84. } else { 112. }, on_plate(), cx))
                .child(judged),
        )
        .child(rumble)
}

/// A blocked button on a painted plate, where grey words are hard to read.
fn on_paint(button: gpui::Stateful<Div>) -> gpui::Stateful<Div> {
    button.text_color(theme::ink().opacity(0.62)).border_color(theme::ink().opacity(0.35))
}

/// Whether the level is right, in words, from what was said in the last seconds.
fn verdict(app: &MicApp) -> (String, Hsla) {
    if app.state.mic.is_none() {
        return ("The mic is not plugged in".into(), theme::amber());
    }
    if app.state.mic.as_ref().is_some_and(|m| m.muted) {
        return ("Muted".into(), theme::red());
    }
    let (words, colour) = match app.history.borrow().loudness(6.0) {
        None => ("Say something to check your level", theme::amber()),
        Some([loudest, _]) if loudest > -1.0 => ("Too loud: it distorts. Turn the gain down", theme::red()),
        Some([loudest, _]) if loudest > -4.0 => ("Close to the limit. A little less gain is safer", theme::amber()),
        Some([_, most]) if most < -36.0 => ("Very quiet. Come closer, or turn the gain up", theme::red()),
        Some([_, most]) if most < -28.0 => ("A little quiet. A hand's width from the mic is best", theme::amber()),
        Some(_) => ("A good level", theme::live()),
    };
    (words.into(), colour)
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
    let turn = dial(Control::MonitorLevel, level, if low { 44. } else { 72. }, on_plate().lit(on), cx);
    let plate = plate(if on { theme::phones() } else { theme::faded(theme::phones()) }).px(px(18.)).py(px(if low { 6. } else { 12. }));
    if low {
        return plate.child(
            div()
                .id("headphones")
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .tooltip(tip(words))
                .child(title("Headphones", 21.))
                .child(turn)
                .child(switch),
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
    panel().child(title("Pressing the knob on the mic", 22.)).child(choices(
        "knob-press",
        presses,
        &app.settings.button,
        theme::phones(),
        cx,
        |app, to, cx| app.edit(cx, |s| s.button = to),
    ))
}

/// The six effects as the editor of their step.
pub fn pedals(app: &MicApp, small: bool, wide: bool, cx: &mut Context<MicApp>) -> Div {
    let gap = px(if small { 10. } else { 12. });
    // The two effects with the most dials take the first row. With less width the disguise, which has none, is a strip
    // under the others.
    let boxes = Pedal::ALL.map(|pedal| {
        let (size, columns) = match pedal {
            Pedal::Reverb if wide => (84., 2),
            Pedal::Echo if wide => (84., 2),
            _ if wide => (84., 1),
            Pedal::Reverb => (62., 3),
            Pedal::Echo => (46., 3),
            Pedal::Disguise => (0., 6),
            _ => (62., 2),
        };
        pedal_box(&app.mixer.voice, Some(size), pedal, cx).min_w_0().col_span(columns)
    });
    let there = app.state.mic.is_some() && !app.muted() && app.state.check.is_none();
    let head = div()
        .flex()
        .flex_none()
        .items_center()
        .gap_4()
        .min_h(px(if small { 34. } else { 50. }))
        .child(
            div().flex_1().min_w_0().child(title("Effects", if small { 21. } else { 28. })).when(!small, |s| {
                s.child(note(if wide {
                    "For fun, and heard by every app, calls too. A yellow button at the top turns them off again."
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
        .child(head)
        .child(div().grid().grid_cols(if wide { 4 } else { 6 }).gap(gap).flex_1().children(boxes))
}

/// Programs that use a microphone, each one row however many streams it opens. With the mixer on, each has a choice of
/// what it hears.
pub fn hearers(app: &MicApp, small: bool, cx: &mut Context<MicApp>) -> Div {
    let mut programs: Vec<(&str, Vec<&Listener>)> = Vec::new();
    for listener in &app.state.listeners {
        match programs.iter_mut().find(|(name, _)| *name == listener.name) {
            Some((_, more)) => more.push(listener),
            None => programs.push((&listener.name, vec![listener])),
        }
    }
    let (mixing, muted, there) = (app.mixer.enabled, app.muted(), app.state.mic.is_some());
    let list = div().id("hearers").flex().flex_col().gap_2();
    let mut list = if small { list } else { list.flex_1().min_h_0().overflow_y_scroll() };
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
        let ways = [("Your voice", Hears::Xdm100), ("Call mix", Hears::Mix(Mix::Chat)), ("Stream mix", Hears::Mix(Mix::Stream))];
        let shown = ways.iter().find(|(_, h)| *h == first.hears).map_or("Another mic", |(n, _)| n);
        let items = ways.iter().map(|(n, h)| ((*n).into(), *h == first.hears)).collect();
        let row = div()
            .flex()
            .flex_none()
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
    div().flex().flex_col().flex_1().min_h_0().gap_3().child(title("Who hears you", 23.)).child(if programs.is_empty() {
        note("No app uses the mic now. Start a call or a recording and it shows up here.").into_any_element()
    } else {
        list.into_any_element()
    })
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
        row = row.child(pedal_box(voice, None, pedal, cx));
    }
    row
}

/// `size` is that of the dials on the page of the effects, and 0 makes a strip. The boxes of a pad have none.
fn pedal_box(voice: &Voice, size: Option<f32>, pedal: Pedal, cx: &mut Context<MicApp>) -> Div {
    let (of_pad, strip) = (size.is_none(), size == Some(0.));
    let short = size.is_some_and(|s| s < 80.);
    let on = pedal.is_on(voice);
    let colour = paint_of(pedal);
    let id = format!(
        "{}-{}",
        if of_pad { "pad-pedal" } else { "pedal" },
        pedal.label().to_lowercase()
    );
    let mut dials = div().flex().map(|s| if of_pad { s.flex_wrap().items_end() } else { s.flex_1().items_center().justify_around() });
    for &param in pedal.params() {
        let control = if of_pad { Control::PadVoice(param) } else { Control::Voice(param) };
        dials = dials.child(dial(control, param.get(voice), size.unwrap_or(48.), on_plate().lit(on), cx));
    }
    let kind = match pedal {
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
            });
            if strip {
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
    plate(if on { colour } else { theme::faded(colour) })
        .flex_1()
        .min_w(px(if of_pad { 180. } else { 186. }))
        .justify_between()
        .gap_1()
        .px(px(18.))
        .py(px(if short { 9. } else { 12. }))
        .child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(title(pedal.label(), 22.).when(!strip, |s| s.flex_1().min_w_0()))
                .when(strip, |s| s.child(about(pedal.about()).flex_1().min_w_0()))
                .children(kind)
                .child(
                    toggle(id, if short { "" } else if on { "On" } else { "Off" }, on, on_plate(), cx, move |app, cx| {
                        app.flip_pedal(of_pad, pedal, cx)
                    }),
                ),
        )
        .when(!strip, |s| s.child(about(pedal.about())).child(dials))
}
