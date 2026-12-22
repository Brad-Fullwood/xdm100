//! Processing tab: XDM-100 hardware APHEX DSP (and extra-mic software APHEX DSP), presets,
//! gain assist, direct monitoring, mic button mode, and software Voice FX rack.
use crate::{
    app::{Assist, InputField, MicApp},
    controls::{Slider, button, heading, meter, panel, slider, switch},
    theme,
    workers::GainRequest,
};
use gpui::{Context, Div, Window, div, prelude::*, px};
use xdm100_core::{
    mixer::{Echo, Megaphone, Reverb, Robot, Room, Source, Voice},
    protocol::{Effect, Firmware},
    settings::{self, ButtonMode, HighPass, Param},
};

pub fn render(app: &MicApp, window: &Window, cx: &mut Context<MicApp>) -> Div {
    let is_xdm = app.processing_source == Source::Xdm100;
    let column = || div().flex().flex_col().flex_1().min_w(px(380.)).gap_3();

    let mut root = div()
        .flex()
        .flex_col()
        .gap_3()
        .child(mic_selector(app, cx))
        .child(preset_bar(app, window, cx))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_start()
                .gap_3()
                .child(
                    column()
                        .when(is_xdm, |s| s.child(input_card(app, cx)))
                        .child(high_pass_card(app, cx))
                        .child(effect_card(app, Effect::Gate, cx))
                        .when(is_xdm, |s| s.child(knob_button_card(app, cx))),
                )
                .child(
                    column()
                        .child(effect_card(app, Effect::Compressor, cx))
                        .child(effect_card(app, Effect::Exciter, cx))
                        .child(effect_card(app, Effect::BigBottom, cx))
                        .when(is_xdm, |s| s.child(monitoring_card(app, cx))),
                ),
        );

    root = root.child(voice_fx_section(app, cx));
    root
}

fn mic_selector(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    let mics: Vec<(Source, String)> = app
        .mixer
        .channels
        .iter()
        .filter(|c| c.source.is_mic())
        .map(|c| {
            let suffix = if c.source == Source::Xdm100 {
                " (Hardware DSP)"
            } else {
                " (Software DSP)"
            };
            (c.source.clone(), format!("{}{}", c.label(), suffix))
        })
        .collect();

    if mics.len() <= 1 {
        return div();
    }

    let mut bar = div().flex().flex_wrap().items_center().gap_2();
    for (idx, (source, label)) in mics.into_iter().enumerate() {
        let chosen = app.processing_source == source;
        bar = bar.child(button(
            format!("proc-mic-{idx}"),
            label,
            chosen,
            cx,
            move |app, _, cx| {
                app.processing_source = source.clone();
                cx.notify();
            },
        ));
    }
    panel()
        .child(heading(
            "Microphone channel",
            "XDM-100 runs APHEX processing onboard; additional mics use software APHEX DSP in the mixer",
        ))
        .child(bar)
}

fn input_card(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    let listening = matches!(app.assist, Assist::Listening);
    let note = match &app.assist {
        Assist::Idle => "Speak normally for 8 seconds and the gain is set for you".into(),
        Assist::Listening => "Listening. Speak as you would on a call".into(),
        Assist::Done(result) => result.clone(),
    };
    panel()
        .child(slider(
            app,
            Slider::Gain,
            app.gain.map(f64::from),
            true,
            cx,
        ))
        .child(meter("Level", app.output.level, app.output.held))
        .child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(button(
                    "assist",
                    "Gain assist",
                    listening,
                    cx,
                    |app, _, cx| {
                        if app.gain.is_some() && !matches!(app.assist, Assist::Listening) {
                            app.assist = Assist::Listening;
                            let _ = app.workers.gain.send(GainRequest::Assist);
                            cx.notify();
                        }
                    },
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_color(theme::dim())
                        .child(note),
                ),
        )
}

fn high_pass_card(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    let options = [
        (HighPass::Off, "Off"),
        (HighPass::Low, "75 Hz"),
        (HighPass::High, "150 Hz"),
    ];
    let current = app.current_processing_sound().high_pass;
    panel()
        .child(heading(
            "High-pass filter",
            "Removes rumble and desk knocks",
        ))
        .child(div().flex().gap_2().children(options.map(|(value, label)| {
            let chosen = current == value;
            button(
                format!("high-pass-{label}"),
                label,
                chosen,
                cx,
                move |app, _, cx| app.edit_processing_sound(cx, |s| s.high_pass = value),
            )
        })))
}

fn effect_card(app: &MicApp, effect: Effect, cx: &mut Context<MicApp>) -> Div {
    let (id, title, purpose) = match effect {
        Effect::Gate => ("gate", "Noise gate", "Quietens the mic between words"),
        Effect::Compressor => (
            "compressor",
            "Compressor",
            "Evens out loud and quiet speech",
        ),
        Effect::Exciter => ("exciter", "Aural Exciter", "Adds clarity and brightness"),
        Effect::BigBottom => ("big-bottom", "Big Bottom", "Adds depth to a voice"),
    };
    let sound = app.current_processing_sound();
    let on = sound.enabled.contains(&effect);
    let params = Param::ALL.into_iter().filter(|p| p.effect() == effect);
    let is_xdm = app.processing_source == Source::Xdm100;
    let adjustable = !is_xdm || app.firmware().is_none_or(|f| f.can_set(effect));
    let meters = if is_xdm {
        match effect {
            Effect::Gate if on => Some(app.gate),
            Effect::Compressor if on => Some(app.compressor),
            _ => None,
        }
    } else {
        None
    };

    panel()
        .child(
            div()
                .flex()
                .justify_between()
                .child(heading(title, purpose))
                .child(switch(id, title, on, cx, move |app, cx| {
                    app.edit_processing_sound(cx, |s| s.toggle(effect))
                })),
        )
        .children(
            params
                .filter(|_| adjustable)
                .map(|p| slider(app, Slider::Param(p), Some(sound.get(p)), on, cx))
                .collect::<Vec<_>>(),
        )
        .when(!adjustable, |s| {
            s.child(
                div()
                    .text_color(theme::dim())
                    .child("Adjusting the hardware gate needs firmware 1.1.0 (see Firmware tab)"),
            )
        })
        .children(meters.map(|[before, after]| {
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(meter("Before", before.level, before.held))
                .child(meter("After", after.level, after.held))
        }))
}

fn knob_button_card(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    let options = [
        (ButtonMode::Mute, "Mutes the mic"),
        (ButtonMode::Monitor, "Toggles monitoring"),
    ];
    panel()
        .child(heading("Mic button", "What a press on the knob does"))
        .child(div().flex().gap_2().children(options.map(|(value, label)| {
            button(
                label,
                label,
                app.settings.button == value,
                cx,
                move |app, _, cx| app.edit(cx, |s| s.button = value),
            )
        })))
}

fn monitoring_card(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    let able = app.firmware().is_none_or(Firmware::can_monitor);
    let on = app.settings.monitoring;
    panel()
        .child(
            div()
                .flex()
                .justify_between()
                .child(heading(
                    "Direct monitoring",
                    "Hear yourself in headphones plugged into the mic",
                ))
                .when(able, |s| {
                    s.child(switch(
                        "monitoring",
                        "Direct monitoring",
                        on,
                        cx,
                        |app, cx| app.edit(cx, |s| s.monitoring = !s.monitoring),
                    ))
                }),
        )
        .child(if able {
            slider(
                app,
                Slider::MonitorLevel,
                Some(app.settings.monitor_level),
                on,
                cx,
            )
        } else {
            div()
                .text_color(theme::dim())
                .child("Needs firmware 1.1.0")
                .into_any_element()
        })
}

fn preset_bar(app: &MicApp, window: &Window, cx: &mut Context<MicApp>) -> Div {
    let current = app.current_processing_sound();
    let mut bar = div().flex().flex_wrap().items_center().gap_2();
    for (name, sound) in settings::builtin_presets() {
        let chosen = *current == sound;
        bar = bar.child(button(name, name, chosen, cx, move |app, _, cx| {
            app.edit_processing_sound(cx, |s| *s = sound.clone())
        }));
    }
    for (name, sound) in &app.presets {
        let completed = sound.clone().complete();
        let chosen = *current == completed;
        bar = bar.child(button(
            format!("preset-{name}"),
            name.clone(),
            chosen,
            cx,
            move |app, _, cx| app.edit_processing_sound(cx, |s| *s = completed.clone()),
        ));
        if chosen {
            let name = name.clone();
            bar = bar.child(button(
                format!("delete-{name}"),
                "Delete",
                false,
                cx,
                move |app, _, cx| {
                    app.presets.remove(&name);
                    app.store_presets(cx);
                },
            ));
        }
    }
    match &app.naming {
        Some(_) => bar.child(app.text_input_box(
            "preset-name",
            InputField::PresetName,
            "Name, then Enter",
            px(180.),
            window,
            cx,
        )),
        None => bar.child(button(
            "save-preset",
            "Save preset",
            false,
            cx,
            |app, window, cx| {
                app.naming = Some(String::new());
                app.active_input = Some(InputField::PresetName);
                window.focus(&app.input_focus, cx);
                cx.notify();
            },
        )),
    }
}

fn voice_fx_section(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    let voice = &app.mixer.voice;
    let rev_on = voice.reverb.is_some();
    let echo_on = voice.echo.is_some();
    let robot_on = voice.robot.is_some();
    let mega_on = voice.megaphone.is_some();
    let pitch_on = voice.pitch.is_some();

    let column = || div().flex().flex_col().flex_1().min_w(px(340.)).gap_3();

    let mut reverb_card = panel().child(
        div()
            .flex()
            .justify_between()
            .child(heading("Reverb", "Room and hall ambience (mixer voice FX)"))
            .child(switch("vfx-reverb", "Reverb", rev_on, cx, |app, cx| {
                app.edit_mixer(cx, |m| {
                    m.voice.reverb = if m.voice.reverb.is_some() {
                        None
                    } else {
                        Some(Reverb::default())
                    };
                });
            })),
    );
    if let Some(rev) = &voice.reverb {
        let rooms = [
            (Room::SmallRoom, "Small room"),
            (Room::MediumRoom, "Med room"),
            (Room::LargeRoom, "Large room"),
            (Room::SmallHall, "Small hall"),
            (Room::LargeHall, "Large hall"),
        ];
        reverb_card = reverb_card
            .child(div().flex().flex_wrap().gap_1().children(rooms.map(|(r, lbl)| {
                button(
                    format!("vfx-room-{lbl}"),
                    lbl,
                    rev.room == r,
                    cx,
                    move |app, _, cx| {
                        app.edit_mixer(cx, |m| {
                            if let Some(rv) = &mut m.voice.reverb {
                                rv.room = r;
                            }
                        });
                    },
                )
            })))
            .child(slider(app, Slider::VoiceReverbMix, Some(rev.mix * 100.0), true, cx))
            .child(slider(app, Slider::VoiceReverbLowCut, Some(rev.low_cut), true, cx))
            .child(slider(app, Slider::VoiceReverbHighCut, Some(rev.high_cut), true, cx));
    }

    let mut echo_card = panel().child(
        div()
            .flex()
            .justify_between()
            .child(heading("Echo", "Filtered feedback delay"))
            .child(switch("vfx-echo", "Echo", echo_on, cx, |app, cx| {
                app.edit_mixer(cx, |m| {
                    m.voice.echo = if m.voice.echo.is_some() {
                        None
                    } else {
                        Some(Echo::default())
                    };
                });
            })),
    );
    if let Some(echo) = &voice.echo {
        echo_card = echo_card
            .child(slider(app, Slider::VoiceEchoMix, Some(echo.mix * 100.0), true, cx))
            .child(slider(app, Slider::VoiceEchoDelay, Some(echo.delay * 1000.0), true, cx))
            .child(slider(app, Slider::VoiceEchoDecay, Some(echo.decay * 100.0), true, cx))
            .child(slider(app, Slider::VoiceEchoLowCut, Some(echo.low_cut), true, cx))
            .child(slider(app, Slider::VoiceEchoHighCut, Some(echo.high_cut), true, cx));
    }

    let mut robot_card = panel().child(
        div()
            .flex()
            .justify_between()
            .child(heading("Robot", "Ring-modulated metallic voices (3 modes)"))
            .child(switch("vfx-robot", "Robot", robot_on, cx, |app, cx| {
                app.edit_mixer(cx, |m| {
                    m.voice.robot = if m.voice.robot.is_some() {
                        None
                    } else {
                        Some(Robot::default())
                    };
                });
            })),
    );
    if let Some(rob) = &voice.robot {
        robot_card = robot_card
            .child(div().flex().gap_2().children([1u8, 2, 3].map(|k| {
                button(
                    format!("vfx-robot-kind-{k}"),
                    format!("Mode {k}"),
                    rob.kind == k,
                    cx,
                    move |app, _, cx| {
                        app.edit_mixer(cx, |m| {
                            if let Some(r) = &mut m.voice.robot {
                                r.kind = k;
                            }
                        });
                    },
                )
            })))
            .child(slider(app, Slider::VoiceRobotMix, Some(rob.mix * 100.0), true, cx));
    }

    let mut mega_card = panel().child(
        div()
            .flex()
            .justify_between()
            .child(heading("Megaphone", "Band-limited saturated bullhorn"))
            .child(switch("vfx-megaphone", "Megaphone", mega_on, cx, |app, cx| {
                app.edit_mixer(cx, |m| {
                    m.voice.megaphone = if m.voice.megaphone.is_some() {
                        None
                    } else {
                        Some(Megaphone::default())
                    };
                });
            })),
    );
    if let Some(mg) = &voice.megaphone {
        mega_card = mega_card
            .child(slider(app, Slider::VoiceMegaphoneDrive, Some(mg.drive * 100.0), true, cx))
            .child(slider(app, Slider::VoiceMegaphoneMix, Some(mg.mix * 100.0), true, cx));
    }

    let mut pitch_card = panel().child(
        div()
            .flex()
            .justify_between()
            .child(heading("Pitch & Disguise", "Shift pitch by semitones or mask your voice"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(div().text_xs().text_color(theme::dim()).child("Pitch"))
                    .child(switch("vfx-pitch", "Pitch shift", pitch_on, cx, |app, cx| {
                        app.edit_mixer(cx, |m| {
                            m.voice.pitch = if m.voice.pitch.is_some() {
                                None
                            } else {
                                Some(-4.0)
                            };
                        });
                    }))
                    .child(div().text_xs().text_color(theme::dim()).child("Disguise"))
                    .child(switch("vfx-disguise", "Disguise", voice.disguise, cx, |app, cx| {
                        app.edit_mixer(cx, |m| m.voice.disguise = !m.voice.disguise);
                    })),
            ),
    );
    if let Some(st) = voice.pitch {
        pitch_card = pitch_card.child(slider(app, Slider::VoicePitch, Some(st), true, cx));
    }

    div()
        .flex()
        .flex_col()
        .gap_3()
        .pt_2()
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(heading(
                    "Voice FX (software mixer)",
                    "Applies to microphones routed through the UNIFY mixer — can also be triggered from SMART Pads",
                ))
                .when(voice.is_active(), |s| {
                    s.child(button("vfx-reset", "Bypass all Voice FX", false, cx, |app, _, cx| {
                        app.edit_mixer(cx, |m| m.voice = Voice::default());
                    }))
                }),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_start()
                .gap_3()
                .child(column().child(reverb_card).child(robot_card))
                .child(column().child(echo_card).child(mega_card).child(pitch_card)),
        )
}
