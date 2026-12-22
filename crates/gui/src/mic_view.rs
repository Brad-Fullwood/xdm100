//! The Mic page: a rack of painted modules for the sound made inside the mic, and a row of pedals
//! for the voice effects made on this computer.
use crate::{
    app::{Assist, InputField, MicApp},
    controls::{
        Control, Look, blocked, button, choices, dial, icon, lamp, led_row, needle, note, on_plate,
        on_rack, panel, plate, tip, title, toggle,
    },
    recordings_view::muted_warning,
    theme,
    voice::{Pedal, ROOMS},
    workers::{GainRequest, LISTEN},
};
use gpui::{Context, Div, FontWeight, Hsla, Pixels, SharedString, Window, div, prelude::*, px};
use xdm100_core::{
    ipc::{CheckPhase, Hears, Request},
    mixer::{Mix, Source, Voice},
    protocol::{Effect, Firmware},
    settings::{self, ButtonMode, HighPass, Param, Sound},
};

pub fn render(app: &MicApp, window: &Window, cx: &mut Context<MicApp>) -> Div {
    let xdm = app.sound_of == Source::Xdm100;
    let mut rack = div().flex().flex_wrap().gap_3().child(input(app, xdm, cx));
    for effect in [
        Effect::Gate,
        Effect::Compressor,
        Effect::Exciter,
        Effect::BigBottom,
    ] {
        rack = rack.child(module(app, effect, cx));
    }
    if xdm {
        rack = rack.child(headphones(app, cx));
    }
    div()
        .flex()
        .flex_col()
        .gap_5()
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_end()
                .justify_between()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(title(if xdm { "Your voice" } else { "Extra mic" }, 26.))
                        .child(note(if xdm {
                            "These modules run inside the mic, so Teams, OBS and every other app \
                             hear the result. Hover over any dial to see what it does."
                        } else {
                            "This mic has no processing of its own, so these modules run in the \
                             mixer. Apps hear them through the mixer's microphones."
                        })),
                )
                .children(which_mic(app, cx)),
        )
        .when(xdm, |s| s.child(mic_check(app, cx)))
        .child(presets(app, window, cx))
        .child(rack)
        .child(pedals(app, cx))
}

/// Shown when the mixer has more microphones than the XDM-100.
fn which_mic(app: &MicApp, cx: &mut Context<MicApp>) -> Option<Div> {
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

fn presets(app: &MicApp, window: &Window, cx: &mut Context<MicApp>) -> Div {
    let mut row = div().flex().flex_wrap().items_center().gap_2().child(
        div()
            .mr_1()
            .text_color(theme::dim())
            .child("Start from a preset"),
    );
    let builtin = settings::builtin_presets();
    for (name, sound) in &builtin {
        let on = app.sound() == sound;
        let sound = sound.clone();
        let look = if on { Look::Lit(theme::cream()) } else { Look::Quiet };
        let id = format!("preset-{name}");
        row = row.child(
            button(id, None, *name, look, cx, move |app, _, cx| {
                app.edit_sound(cx, |s| *s = sound.clone())
            })
            .tooltip(tip(if sound_is_plain(&builtin, name) {
                "Everything off: the plain sound of the mic."
            } else {
                "The sound RØDE sets the mic to when it leaves the factory."
            })),
        );
    }
    let xdm = app.sound_of == Source::Xdm100;
    for (name, preset) in &app.presets {
        let studio = preset.studio.clone().filter(|_| xdm);
        let on = *app.sound() == preset.sound && studio.as_ref().is_none_or(|s| *s == app.state.studio);
        let look = if on { Look::Lit(theme::cream()) } else { Look::Quiet };
        let (sound, delete) = (preset.sound.clone(), name.clone());
        row = row.child(
            div()
                .flex()
                .gap(px(2.))
                .child(button(
                    format!("preset-{name}"),
                    None,
                    name.clone(),
                    look,
                    cx,
                    move |app, _, cx| {
                        app.edit_sound(cx, |s| *s = sound.clone());
                        if let Some(studio) = studio.clone() {
                            app.send(Request::SetStudio(studio));
                        }
                    },
                ))
                .child(
                    button(format!("forget-{name}"), Some("x"), "", Look::Quiet, cx, move |app, _, cx| {
                        app.presets.remove(&delete);
                        app.store_presets(cx);
                    })
                    .tooltip(tip(format!("Delete the preset \"{name}\""))),
                ),
        );
    }
    if app.naming.is_some() {
        row.child(app.text_field(
            "preset-name",
            InputField::PresetName,
            "Name this sound",
            px(200.),
            window,
            cx,
        ))
        .child(button("keep-preset", Some("check"), "Save", Look::Lit(theme::amber()), cx, |app, _, cx| {
            app.accept(InputField::PresetName, cx)
        }))
        .child(button("cancel-preset", None, "Cancel", Look::Quiet, cx, |app, _, cx| {
            app.naming = None;
            cx.notify();
        }))
    } else {
        row.child(
            button("save-preset", Some("plus"), "Save current sound", Look::Quiet, cx, |app, window, cx| {
                app.naming = Some(String::new());
                app.type_into(InputField::PresetName, window, cx);
            })
            .tooltip(tip("Keeps the settings of the modules below under a name.")),
        )
    }
}

fn sound_is_plain(builtin: &[(&str, Sound)], name: &str) -> bool {
    builtin
        .iter()
        .any(|(n, sound)| *n == name && sound.enabled.is_empty())
}

fn face(colour: Hsla) -> Div {
    plate(colour)
        .flex_1()
        .min_w(px(330.))
        .px(px(24.))
        .py(px(18.))
        .gap_3()
}

fn about(text: impl Into<gpui::SharedString>) -> Div {
    div()
        .text_size(px(14.5))
        .line_height(px(19.))
        .text_color(theme::ink())
        .child(text.into())
}

fn input(app: &MicApp, xdm: bool, cx: &mut Context<MicApp>) -> Div {
    let listening = matches!(app.assist, Assist::Listening);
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
    let mut side = div().flex().flex_col().flex_1().min_w_0().gap_2();
    if xdm {
        side = side.child(match (&app.assist, app.gain) {
            (_, None) => blocked("assist", "Gain assist", "Connect the mic first").into_any_element(),
            (Assist::Listening, _) => blocked("assist", "Listening", "Keep talking").into_any_element(),
            _ => button("assist", Some("mic"), "Gain assist", Look::InkChosen, cx, |app, _, cx| {
                app.assist = Assist::Listening;
                let _ = app.workers.gain.send(GainRequest::Assist);
                cx.notify();
            })
            .into_any_element(),
        });
        side = side.child(about(match &app.assist {
            Assist::Idle => format!("Press, then talk normally for {} seconds.", LISTEN.as_secs()),
            Assist::Listening => "Talk now, at the volume you use on calls.".into(),
            Assist::Done(result) => result.clone(),
        }));
    }
    let level = if xdm {
        [app.output.level, app.output.held]
    } else {
        let peaks = app.channel_meters.get(&app.sound_of.key());
        peaks.map_or([crate::app::SILENT; 2], |p| [p[0].level, p[0].held])
    };
    face(theme::cream())
        .child(title("Input", 25.))
        .child(about("How sensitive the mic is, and a filter that removes rumble from desks, fans and traffic."))
        .child(
            div()
                .flex()
                .items_center()
                .gap_4()
                .child(dial(gain.0, gain.1, 104., on_plate(), cx))
                .child(side),
        )
        .child(led_row(level[0], level[1]))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_3()
                .child(div().child("Cut rumble below"))
                .child(choices(
                    "high-pass",
                    high_pass,
                    &app.sound().high_pass,
                    theme::cream(),
                    cx,
                    |app, to, cx| app.edit_sound(cx, |s| s.high_pass = to),
                )),
        )
        .when(listening, |s| s.opacity(0.95))
}

struct Face {
    id: &'static str,
    name: &'static str,
    colour: Hsla,
    about: &'static str,
    dials: &'static [Param],
}

fn describe(effect: Effect) -> Face {
    use Param::*;
    match effect {
        Effect::Gate => Face {
            id: "gate",
            name: "Noise gate",
            colour: theme::gate(),
            about: "Turns the mic down while you are not talking, so keyboards and fans stay out.",
            dials: &[
                GateThreshold,
                GateRange,
                GateAttack,
                GateHold,
                GateRelease,
                GateHysteresis,
            ],
        },
        Effect::Compressor => Face {
            id: "compressor",
            name: "Compressor",
            colour: theme::compressor(),
            about: "Evens out your voice: quiet words come up, loud ones come down.",
            dials: &[
                CompressorThreshold,
                CompressorRatio,
                CompressorAttack,
                CompressorRelease,
                CompressorGain,
            ],
        },
        Effect::Exciter => Face {
            id: "exciter",
            name: "Aural Exciter",
            colour: theme::exciter(),
            about: "Adds sparkle, so your voice is crisp and easy to follow.",
            dials: &[ExciterMix, ExciterTune],
        },
        Effect::BigBottom => Face {
            id: "big-bottom",
            name: "Big Bottom",
            colour: theme::big_bottom(),
            about: "Adds warmth and depth, like a radio presenter.",
            dials: &[BigBottomDrive, BigBottomTune],
        },
    }
}

fn module(app: &MicApp, effect: Effect, cx: &mut Context<MicApp>) -> Div {
    let spec = describe(effect);
    let sound = app.sound();
    let on = sound.enabled.contains(&effect);
    let in_mic = app.sound_of == Source::Xdm100;
    let needs_mixer =
        effect == Effect::Gate && in_mic && app.firmware().is_some_and(|f| !f.can_set(effect));
    let peaks = match effect {
        Effect::Gate => Some(app.gate),
        Effect::Compressor => Some(app.compressor),
        _ => None,
    }
    .filter(|_| on && in_mic);
    let reduction = peaks.map_or(0.0, |[before, after]| {
        if before.level < -60.0 { 0.0 } else { (before.level - after.level).max(0.0) }
    });
    let mut dials = div().grid().grid_cols(spec.dials.len().min(3) as u16).gap_y_2();
    let diameter = if spec.dials.len() > 2 { 66. } else { 100. };
    for &param in spec.dials {
        dials = dials.child(div().flex().justify_center().child(dial(
            Control::Param(param),
            Some(sound.get(param)),
            diameter,
            on_plate(),
            cx,
        )));
    }
    let colour = if on { spec.colour } else { theme::faded(spec.colour) };
    let mut switch_skin = on_plate();
    switch_skin.accent = theme::red();
    face(colour)
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(lamp(on, theme::red(), 14.))
                        .child(title(spec.name, 25.)),
                )
                .child(toggle(
                    spec.id,
                    if on { "On" } else { "Off" },
                    on,
                    switch_skin,
                    cx,
                    move |app, cx| app.edit_sound(cx, |s| s.toggle(effect)),
                )),
        )
        .child(
            div()
                .flex()
                .items_start()
                .justify_between()
                .gap_3()
                .child(about(spec.about).flex_1().min_w_0())
                .when(matches!(effect, Effect::Gate | Effect::Compressor) && in_mic, |s| {
                    s.child(
                        div()
                            .id(spec.id)
                            .flex_none()
                            .tooltip(tip("How much it is turning you down now, in dB."))
                            .child(needle(reduction)),
                    )
                }),
        )
        .child(dials)
        .when(needs_mixer, |s| {
            s.child(about(
                "These dials reach other apps after the firmware update. Until then they work in \
                 the mixer and in recordings.",
            ))
        })
}

fn headphones(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    let able = app.firmware().is_none_or(Firmware::can_monitor);
    let on = app.settings.monitoring && able;
    let mut skin = on_plate();
    skin.accent = theme::red();
    let presses = [
        (ButtonMode::Mute, "Mutes the mic".into()),
        (ButtonMode::Monitor, "Hear yourself".into()),
    ];
    let level = able.then_some(app.settings.monitor_level);
    face(if on { theme::phones() } else { theme::faded(theme::phones()) })
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(lamp(on, theme::red(), 14.))
                        .child(title("Hear yourself", 25.)),
                )
                .child(if able {
                    toggle(
                        "monitoring",
                        if on { "On" } else { "Off" },
                        on,
                        skin,
                        cx,
                        |app, cx| app.edit(cx, |s| s.monitoring = !s.monitoring),
                    )
                } else {
                    div().id("monitoring-needs-update").child("Needs firmware 1.1.0")
                }),
        )
        .child(about("Plays your voice in headphones plugged into the mic, with no delay."))
        .child(
            div()
                .flex()
                .items_center()
                .gap_4()
                .child(dial(Control::MonitorLevel, level, 100., on_plate(), cx))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child("Pressing the knob on the mic")
                        .child(choices(
                            "knob-press",
                            presses,
                            &app.settings.button,
                            theme::phones(),
                            cx,
                            |app, to, cx| app.edit(cx, |s| s.button = to),
                        )),
                ),
        )
}

fn pedals(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    let running = app.mixer.enabled;
    div()
        .flex()
        .flex_col()
        .gap_3()
        .child(title("Voice effects", 26.))
        .child(note(
            "Pedals for fun and for streams. They run on this computer, not in the mic. Your \
             recordings have them. For a call or a stream, pick \"With effects\" for its app below.",
        ))
        .child(listeners(app, cx))
        .when(!running, |s| {
            s.child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child("The mixer is off, so the pedals do nothing.")
                    .child(button("pedals-mixer-on", Some("power"), "Turn on the mixer", Look::Lit(theme::amber()), cx, |app, _, cx| {
                        app.edit_mixer(cx, |m| m.enabled = true)
                    })),
            )
        })
        .child(pedal_row(&app.mixer.voice, false, cx).when(!running, |s| s.opacity(0.5)))
}

/// Programs that use a microphone, each with a choice of what it hears.
pub fn listeners(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    let options: Vec<(Hears, SharedString)> = vec![
        (Hears::Xdm100, "Just the mic".into()),
        (Hears::Mix(Mix::Chat), "With effects (Call mix)".into()),
        (Hears::Mix(Mix::Stream), "With effects (Stream mix)".into()),
    ];
    let mut list = div().flex().flex_col().gap_2();
    for listener in &app.state.listeners {
        let id = listener.id;
        let other = match &listener.hears {
            Hears::Other(mic) => Some(format!("Uses {mic}")),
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
                        .w(px(200.))
                        .min_w_0()
                        .child(div().font_weight(FontWeight::SEMIBOLD).truncate().child(listener.name.clone()))
                        .children(other.map(|o| {
                            div().text_size(px(13.)).text_color(theme::dim()).truncate().child(o)
                        })),
                )
                .child(choices(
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
                )),
        );
    }
    panel()
        .child(title("Apps using your mic now", 22.))
        .child(if app.state.listeners.is_empty() {
            note("None. Start a call or a recording in any app and it shows up here.")
        } else {
            list
        })
        .child(note(
            "\"Just the mic\" is the XDM-100 with the modules inside it. \"With effects\" adds the \
             pedals, the pads and whatever else the mix holds. The choice is remembered for each app.",
        ))
}

/// The same in every state, so that the dials below stay where they are.
const CHECK_HEIGHT: Pixels = px(96.);

/// Plays back what was said, again and again, while the dials are being turned.
fn mic_check(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    let Some(check) = &app.state.check else {
        return panel().min_h(CHECK_HEIGHT).justify_center().child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_4()
                .child(if app.connected {
                    button("mic-check", Some("mic"), "Start mic check", Look::Lit(theme::amber()), cx, |app, _, _| {
                        app.send(Request::MicCheck(true))
                    })
                } else {
                    blocked("mic-check", "Start mic check", "The mic is not connected")
                })
                .child(
                    div().flex_1().min_w(px(280.)).child(note(
                        "Say something, then stop: you hear it back. Turn a dial, say it again, and hear \
                         the difference. It keeps going until you press Stop.",
                    )),
                ),
        );
    };
    let (words, colour) = match (check.phase, check.level_db) {
        (CheckPhase::Waiting, None) => ("Say something", theme::live()),
        (CheckPhase::Waiting, _) => ("Turn a dial, then talk again", theme::live()),
        (CheckPhase::Speaking, _) => ("Stop talking to hear it back", theme::red()),
        (CheckPhase::Playing, _) => ("This is what you sounded like", theme::amber()),
    };
    let level = check.level_db.zip(check.raised_db).map(|(level, raised)| {
        let words = match level {
            l if l < -45 => "very quiet, so turn up the gain",
            l if l < -32 => "a little quiet",
            l if l < -14 => "a good level",
            _ => "loud, so turn down the gain",
        };
        let played = match raised {
            0 => String::new(),
            r if r > 0 => format!(" Played {r} dB louder than it was, to make it easy to judge."),
            r => format!(" Played {} dB quieter than it was.", -r),
        };
        format!("Your voice was {words} ({level} dB on average).{played}")
    });
    let muted = app.state.mic.as_ref().is_some_and(|m| m.muted);
    panel()
        .min_h(CHECK_HEIGHT)
        .gap_3()
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_4()
                .child(button("mic-check", Some("square"), "Stop", Look::Lit(theme::red()), cx, |app, _, _| {
                    app.send(Request::MicCheck(false))
                }))
                .child(lamp(true, colour, 14.))
                .child(title(words, 26.).flex_1().min_w(px(280.)))
                .when(check.level_db.is_some(), |s| {
                    s.child(
                        button("mic-check-again", Some("play"), "Play it again", Look::Quiet, cx, |app, _, _| {
                            app.send(Request::MicCheckReplay)
                        })
                        .tooltip(tip(
                            "Plays the same words with the voice effects as they are now. The modules \
                             run inside the mic, so for those you need to talk again.",
                        )),
                    )
                }),
        )
        .child(note(level.unwrap_or_else(|| {
            "It plays about a second after you stop. One go can be up to 20 seconds.".into()
        })))
        .when(muted, |s| s.child(muted_warning("Your mic is muted, so nothing is heard.", cx)))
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
    let mut dials = div().flex().flex_wrap().justify_center().gap_1();
    for &param in pedal.params() {
        let control = if of_pad { Control::PadVoice(param) } else { Control::Voice(param) };
        let diameter = match pedal.params().len() {
            1 => 96.,
            2 => 60.,
            _ => 44.,
        };
        dials = dials.child(dial(control, param.get(voice), diameter, on_plate(), cx));
    }
    plate(if on { colour } else { theme::faded(colour) })
        .flex_1()
        .min_w(px(if of_pad { 180. } else { 186. }))
        .items_center()
        .gap_2()
        .px(px(12.))
        .pt(px(14.))
        .pb(px(18.))
        .child(
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap_2()
                .child(lamp(on, theme::red(), 12.))
                .child(title(pedal.label(), 24.))
                .child(about(pedal.about()).text_center().px_2().min_h(px(38.))),
        )
        .child(dials)
        .when(on && pedal == Pedal::Reverb, |s| {
            let room = voice.reverb.as_ref().map(|r| r.room).unwrap_or_default();
            let at = ROOMS.iter().position(|(r, _)| *r == room).unwrap_or(0);
            let id = if of_pad { "pad-room" } else { "room" };
            s.child(
                button(id, None, ROOMS[at].1, Look::Ink, cx, move |app, _, cx| {
                    app.edit_voice(of_pad, cx, |v| {
                        if let Some(reverb) = &mut v.reverb {
                            reverb.room = ROOMS[(at + 1) % ROOMS.len()].0;
                        }
                    })
                })
                .tooltip(tip("The size of the space. Click for the next one.")),
            )
        })
        .when(on && pedal == Pedal::Robot, |s| {
            let kind = voice.robot.as_ref().map_or(1, |r| r.kind);
            let id = if of_pad { "pad-robot-kind" } else { "robot-kind" };
            s.child(
                button(id, None, format!("Robot {kind}"), Look::Ink, cx, move |app, _, cx| {
                    app.edit_voice(of_pad, cx, |v| {
                        if let Some(robot) = &mut v.robot {
                            robot.kind = kind % 3 + 1;
                        }
                    })
                })
                .tooltip(tip("There are three robots. Click for the next one.")),
            )
        })
        .child(div().flex_1())
        .child(foot_switch(id, pedal, of_pad, on, cx))
}

/// The big round stomp switch.
fn foot_switch(
    id: String,
    pedal: Pedal,
    of_pad: bool,
    on: bool,
    cx: &mut Context<MicApp>,
) -> impl IntoElement {
    let selector = id.clone();
    let skin = on_rack(theme::text());
    div()
        .id(gpui::SharedString::from(id))
        .debug_selector(move || selector)
        .role(gpui::Role::Switch)
        .aria_label(pedal.label())
        .aria_toggled(if on { gpui::Toggled::True } else { gpui::Toggled::False })
        .tab_index(0)
        .mt_1()
        .size(px(46.))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(theme::ink())
        .cursor_pointer()
        .focus_visible(|s| s.border_2().border_color(theme::text()))
        .tooltip(tip(if on { "Stamp to switch off" } else { "Stamp to switch on" }))
        .on_click(cx.listener(move |app, _, _, cx| app.flip_pedal(of_pad, pedal, cx)))
        .child(
            div()
                .size(px(34.))
                .rounded_full()
                .bg(gpui::linear_gradient(
                    180.,
                    gpui::linear_color_stop(gpui::rgb(0xe4e0d8), 0.),
                    gpui::linear_color_stop(gpui::rgb(0x8f8a82), 1.),
                ))
                .border_1()
                .border_color(skin.soft)
                .hover(|s| s.opacity(0.85)),
        )
}
