//! Around the steps of the Sound page: the mic's own controls, the pedals, and the programs that hear
//! the result.
use crate::{
    app::{Assist, MicApp},
    controls::{
        Control, Look, about, blocked, button, choices, dial, face, icon, lamp, led_row, led_scale, menu, note, on_plate,
        panel, plate, tip, title, toggle,
    },
    theme,
    voice::{Pedal, ROOMS},
    workers::{GainRequest, LISTEN},
};
use gpui::{Context, Div, FontWeight, Hsla, SharedString, div, prelude::*, px, relative};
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

pub fn input(app: &MicApp, xdm: bool, small: bool, cx: &mut Context<MicApp>) -> Div {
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
    let level = if xdm {
        [app.output.level, app.output.held]
    } else {
        let peaks = app.channel_meters.get(&app.sound_of.key());
        peaks.map_or([crate::app::SILENT; 2], |p| [p[0].level, p[0].held])
    };
    let (words, colour) = match &app.assist {
        Assist::Listening => ("Talk now, as you do on calls".to_owned(), theme::live()),
        Assist::Done(result) if !xdm || app.output.held < crate::history::FLOOR => (result.clone(), theme::live()),
        _ if !xdm => ("How loud this mic is".to_owned(), theme::ink()),
        _ => verdict(app),
    };
    let able = match (&app.assist, app.gain) {
        (_, None) => blocked("assist", "Set it for me", "Connect the mic first"),
        (Assist::Listening, _) => blocked("assist", "Listening", "Keep talking"),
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
    let turn = dial(gain.0, gain.1, if small { 84. } else { 124. }, on_plate(), cx);
    let meter = div()
        .flex()
        .flex_col()
        .flex_none()
        .gap(px(2.))
        .child(led_row(level[0], level[1]))
        .child(led_scale(theme::ink()));
    let judged = div()
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .min_h(px(38.))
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
    let plate = face(theme::cream()).px(px(18.)).py(px(if small { 12. } else { 16. }));
    if small {
        return plate.child(
            div()
                .flex()
                .items_center()
                .gap_4()
                .child(div().flex().flex_col().items_center().gap_1().child(title("The mic", 21.)).child(turn))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(div().flex().items_center().gap_3().when(xdm, |s| s.child(able)).child(judged.flex_1().min_w_0()))
                        .child(meter)
                        .child(rumble),
                ),
        );
    }
    plate
        .justify_between()
        .child(title("The mic", 25.))
        .child(
            div().flex().items_center().justify_between().gap_3().child(turn).when(xdm, |s| {
                s.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .items_start()
                        .gap_2()
                        .child(able)
                        .child(about("Louder or quieter, for everyone.")),
                )
            }),
        )
        .child(meter)
        .child(judged)
        .child(rumble)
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
    face(if on { theme::phones() } else { theme::faded(theme::phones()) })
        .px(px(18.))
        .py(px(14.))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_3()
                .child(title("Headphones", 23.))
                .child(if able {
                    toggle("monitoring", if on { "On" } else { "Off" }, on, on_plate(), cx, |app, cx| {
                        app.edit(cx, |s| s.monitoring = !s.monitoring)
                    })
                } else {
                    div().id("monitoring-needs-update").child("Needs firmware 1.1.0")
                }),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(dial(Control::MonitorLevel, level, if low { 52. } else { 78. }, on_plate().lit(on), cx))
                .child(about(if low {
                    "Plug them into the mic to hear yourself."
                } else {
                    "You hear yourself in headphones plugged into the mic, with no delay."
                }).flex_1().min_w_0()),
        )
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
pub fn pedals(app: &MicApp, small: bool, cx: &mut Context<MicApp>) -> Div {
    let gap = px(if small { 10. } else { 12. });
    let boxes = Pedal::ALL.map(|pedal| pedal_box(&app.mixer.voice, false, pedal, cx).min_w_0());
    div()
        .flex()
        .flex_col()
        .gap(gap)
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap_4()
                .child(title("Effects", if small { 23. } else { 28. }))
                .child(note("Every app hears these, calls too. While one is on, a yellow button at the top turns it off.").flex_1().min_w_0()),
        )
        .child(div().grid().grid_cols(2).gap(gap).flex_1().children(boxes))
}

/// Programs that use a microphone. With the mixer on, each has a choice of what it hears.
pub fn listeners(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    let options: Vec<(Hears, SharedString)> = vec![
        (Hears::Xdm100, "Just your voice".into()),
        (Hears::Mix(Mix::Chat), "The Call mix".into()),
        (Hears::Mix(Mix::Stream), "The Stream mix".into()),
    ];
    let mixing = app.mixer.enabled;
    let mut list = div().flex().flex_col().gap_2();
    for listener in &app.state.listeners {
        let id = listener.id;
        let hears = match &listener.hears {
            Hears::Other(mic) => Some(format!("Uses {mic}")),
            Hears::Xdm100 if !mixing => Some("Hears your voice as it is set up here".into()),
            _ => None,
        };
        list = list.child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_3()
                .child(icon("mic", 18., theme::amber()))
                .child(
                    div()
                        .w(px(if mixing { 200. } else { 420. }))
                        .min_w_0()
                        .child(div().font_weight(FontWeight::SEMIBOLD).truncate().child(listener.name.clone()))
                        .children(hears.map(|o| {
                            div().text_size(px(13.)).text_color(theme::dim()).truncate().child(o)
                        })),
                )
                .when(mixing, |s| {
                    s.child(choices(
                        format!("listener-{id}"),
                        options.clone(),
                        &listener.hears,
                        theme::amber(),
                        cx,
                        move |app, hears, cx| {
                            let to = match hears {
                                Hears::Mix(mix) => Some(mix),
                                _ => None,
                            };
                            if let Some(l) = app.state.listeners.iter_mut().find(|l| l.id == id) {
                                l.hears = hears;
                            }
                            app.send(Request::RouteListener { id, to });
                            cx.notify();
                        },
                    ))
                }),
        );
    }
    panel()
        .child(title("Apps using your mic now", 22.))
        .child(if app.state.listeners.is_empty() {
            note("None. Start a call or a recording in any app and it shows up here.")
        } else {
            list
        })
        .when(mixing, |s| {
            s.child(note(
                "\"Just your voice\" is right for calls. A mix adds the pads, music and whatever else \
                 its faders let in. The choice is remembered for each app.",
            ))
        })
}

/// The same in a column: one row for each program, however many streams it opens.
pub fn hearers(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    let mut programs: Vec<(&str, Vec<&Listener>)> = Vec::new();
    for listener in &app.state.listeners {
        match programs.iter_mut().find(|(name, _)| *name == listener.name) {
            Some((_, more)) => more.push(listener),
            None => programs.push((&listener.name, vec![listener])),
        }
    }
    let (mixing, muted) = (app.mixer.enabled, app.muted());
    let mut list = div().id("hearers").flex().flex_col().gap_2().max_h(px(230.)).overflow_y_scroll();
    for (name, streams) in &programs {
        let first = streams[0];
        let other = matches!(first.hears, Hears::Other(_));
        let (what, colour) = match &first.hears {
            Hears::Other(mic) => (format!("Uses {mic}"), theme::amber()),
            _ if muted => ("Hears nothing, you are muted".into(), theme::red()),
            _ => ("Hears you now".into(), theme::live()),
        };
        let level = match &first.hears {
            _ if muted || other => 0.0,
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
    div().flex().flex_col().flex_none().gap_3().child(title("Who hears you", 23.)).child(if programs.is_empty() {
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

/// The six pedals, for the mixer's voice or for the selected pad's.
pub fn pedal_row(voice: &Voice, of_pad: bool, cx: &mut Context<MicApp>) -> Div {
    let mut row = div().flex().flex_wrap().gap_3();
    for pedal in Pedal::ALL {
        row = row.child(pedal_box(voice, of_pad, pedal, cx));
    }
    row
}

fn pedal_box(voice: &Voice, of_pad: bool, pedal: Pedal, cx: &mut Context<MicApp>) -> Div {
    let on = pedal.is_on(voice);
    let colour = paint_of(pedal);
    let id = format!(
        "{}-{}",
        if of_pad { "pad-pedal" } else { "pedal" },
        pedal.label().to_lowercase()
    );
    let mut dials = div().flex().flex_wrap().items_end();
    for &param in pedal.params() {
        let control = if of_pad { Control::PadVoice(param) } else { Control::Voice(param) };
        let diameter = match pedal.params().len() {
            _ if of_pad => 48.,
            5.. => 48.,
            _ => 58.,
        };
        dials = dials.child(dial(control, param.get(voice), diameter, on_plate().lit(on), cx));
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
            dials = dials.child(ways.py_4());
            None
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
            Some(next.tooltip(tip("The size of the space. Click for the next one.")))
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
            Some(next.tooltip(tip("There are three robots. Click for the next one.")))
        }
        _ => None,
    };
    plate(if on { colour } else { theme::faded(colour) })
        .flex_1()
        .min_w(px(if of_pad { 180. } else { 186. }))
        .justify_between()
        .gap_1()
        .px(px(18.))
        .py(px(12.))
        .child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(title(pedal.label(), 22.))
                        .child(about(pedal.about())),
                )
                .children(kind)
                .child(
                    toggle(id, if on { "On" } else { "Off" }, on, on_plate(), cx, move |app, cx| {
                        app.flip_pedal(of_pad, pedal, cx)
                    }),
                ),
        )
        .child(dials)
}
