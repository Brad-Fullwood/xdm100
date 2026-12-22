//! SMART Pads tab: 8 banks × 8 pads (64 pads total) with live press/hold trigger, progress
//! indicator, and full editor for Sound, Voice FX, Mixer Actions, and MIDI pads.
use crate::{
    app::{InputField, MicApp},
    controls::{Slider, accent_button, button, heading, panel, slider, switch},
    theme,
};
use gpui::{Context, Div, MouseButton, Window, div, prelude::*, px};
use std::collections::BTreeSet;
use xdm100_core::{
    ipc::Request,
    mixer::{
        BANKS, Echo, Megaphone, Midi, MixerAction, PADS_PER_BANK, Pad, PadAction, Play, Reverb,
        Robot, Sample, Voice,
    },
};

pub fn render(app: &MicApp, window: &Window, cx: &mut Context<MicApp>) -> Div {
    let mut bank_bar = div().flex().flex_wrap().items_center().gap_2();
    for b in 0..BANKS {
        bank_bar = bank_bar.child(button(
            format!("pad-bank-{b}"),
            format!("Bank {}", b + 1),
            app.active_bank == b,
            cx,
            move |app, _, cx| {
                app.active_bank = b;
                app.selected_pad = b * PADS_PER_BANK;
                cx.notify();
            },
        ));
    }
    bank_bar = bank_bar.child(div().flex_1()).child(accent_button(
        "pads-stop-all",
        "Stop all pads",
        false,
        theme::muted(),
        cx,
        |app, _, _| {
            let _ = app.workers.service.send(Request::PadStopAll);
        },
    ));

    div()
        .flex()
        .flex_col()
        .gap_3()
        .child(panel().child(bank_bar))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_start()
                .gap_3()
                .child(pad_grid(app, cx))
                .child(pad_editor(app, window, cx)),
        )
}

fn pad_grid(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    let base = app.active_bank * PADS_PER_BANK;
    let mut grid = div()
        .flex()
        .flex_wrap()
        .gap_3()
        .flex_1()
        .min_w(px(500.));

    for slot in 0..PADS_PER_BANK {
        let id = base + slot;
        let pad = app.pads.get(&id);
        let status = app.state.pad_status.get(&id).copied().unwrap_or_default();
        let selected = app.selected_pad == id;
        let accent = pad
            .map(|p| theme::channel_colour(p.colour))
            .unwrap_or_else(theme::track);
        let title = pad
            .map(|p| {
                if p.name.is_empty() {
                    format!("Pad {}", slot + 1)
                } else {
                    p.name.clone()
                }
            })
            .unwrap_or_else(|| format!("Pad {} (Empty)", slot + 1));
        let kind = match pad.map(|p| &p.action) {
            Some(PadAction::Sound(s)) => match s.play {
                Play::OneShot => "Sound · One-shot",
                Play::Toggle => "Sound · Toggle",
                Play::Hold => "Sound · Hold",
            },
            Some(PadAction::Voice { latch: true, .. }) => "Voice FX · Latch",
            Some(PadAction::Voice { latch: false, .. }) => "Voice FX · Hold",
            Some(PadAction::Mixer { action, .. }) => match action {
                MixerAction::Censor { .. } => "Action · Censor",
                MixerAction::TrashTalk => "Action · Trash-Talk",
                MixerAction::Fade { .. } => "Action · Fade",
                MixerAction::BackChannel { .. } => "Action · Backchannel",
                MixerAction::Ducking { .. } => "Action · Ducking",
            },
            Some(PadAction::Midi(m)) => {
                if m.note {
                    "MIDI · Note"
                } else {
                    "MIDI · CC"
                }
            }
            None => "Unassigned",
        };

        let tile = div()
            .id(format!("pad-tile-{id}"))
            .debug_selector(move || format!("pad-tile-{id}"))
            .w(px(148.))
            .h(px(124.))
            .p_3()
            .rounded_lg()
            .flex()
            .flex_col()
            .justify_between()
            .cursor_pointer()
            .bg(if status.active {
                accent
            } else {
                theme::panel()
            })
            .text_color(if status.active {
                theme::background()
            } else {
                theme::text()
            })
            .border_2()
            .border_color(if selected {
                theme::text()
            } else {
                accent
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |app, _, _, cx| {
                    app.selected_pad = id;
                    if app.pads.contains_key(&id) {
                        let _ = app.workers.service.send(Request::PadPress(id));
                    }
                    cx.notify();
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |app, _, _, _| {
                    if app.pads.contains_key(&id) {
                        let _ = app.workers.service.send(Request::PadRelease(id));
                    }
                }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(div().text_xs().child(format!("#{}", slot + 1)))
                    .child(div().text_xs().child(if status.active { "ON" } else { "" })),
            )
            .child(div().text_sm().child(title))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_xs().opacity(0.8).child(kind))
                    .child(
                        div()
                            .h(px(4.))
                            .rounded_sm()
                            .bg(theme::track())
                            .child(
                                div()
                                    .h_full()
                                    .rounded_sm()
                                    .bg(if status.active {
                                        theme::text()
                                    } else {
                                        accent
                                    })
                                    .w(px(120. * status.progress.clamp(0.0, 1.0))),
                            ),
                    ),
            );

        grid = grid.child(tile);
    }

    panel()
        .flex_1()
        .min_w(px(520.))
        .child(heading(
            format!("SMART Pads — Bank {}", app.active_bank + 1),
            "Click or hold a pad to trigger it live and select it in the editor",
        ))
        .child(grid)
}

fn pad_editor(app: &MicApp, window: &Window, cx: &mut Context<MicApp>) -> Div {
    let id = app.selected_pad;
    let slot = (id % PADS_PER_BANK) + 1;
    let bank = (id / PADS_PER_BANK) + 1;
    let pad = app.pads.get(&id).cloned();

    let mut card = panel().w(px(420.)).child(
        div()
            .flex()
            .items_center()
            .justify_between()
            .child(heading(
                format!("Pad editor (Bank {bank}, #{slot})"),
                "Changes save immediately to xdm100d",
            ))
            .when(pad.is_some(), |s| {
                s.child(accent_button(
                    "pad-clear",
                    "Clear pad",
                    false,
                    theme::muted(),
                    cx,
                    move |app, _, cx| {
                        app.edit_pads(cx, |p| {
                            p.remove(&id);
                        });
                    },
                ))
            }),
    );

    let kind_is_sound = matches!(pad.as_ref().map(|p| &p.action), Some(PadAction::Sound(_)));
    let kind_is_voice = matches!(pad.as_ref().map(|p| &p.action), Some(PadAction::Voice { .. }));
    let kind_is_mixer = matches!(pad.as_ref().map(|p| &p.action), Some(PadAction::Mixer { .. }));
    let kind_is_midi = matches!(pad.as_ref().map(|p| &p.action), Some(PadAction::Midi(_)));

    card = card.child(
        div()
            .flex()
            .flex_wrap()
            .gap_1()
            .child(button("pad-type-sound", "Sound", kind_is_sound, cx, move |app, _, cx| {
                app.edit_pads(cx, |p| {
                    let e = p.entry(id).or_insert_with(|| Pad {
                        name: format!("Sound {slot}"),
                        colour: slot,
                        action: PadAction::Sound(Sample::default()),
                    });
                    e.action = PadAction::Sound(Sample::default());
                });
            }))
            .child(button("pad-type-voice", "Voice FX", kind_is_voice, cx, move |app, _, cx| {
                app.edit_pads(cx, |p| {
                    let e = p.entry(id).or_insert_with(|| Pad {
                        name: format!("Voice {slot}"),
                        colour: slot,
                        action: PadAction::Voice {
                            voice: Voice {
                                robot: Some(Robot::default()),
                                ..Voice::default()
                            },
                            latch: true,
                        },
                    });
                    e.action = PadAction::Voice {
                        voice: Voice {
                            robot: Some(Robot::default()),
                            ..Voice::default()
                        },
                        latch: true,
                    };
                });
            }))
            .child(button("pad-type-mixer", "Mixer Action", kind_is_mixer, cx, move |app, _, cx| {
                app.edit_pads(cx, |p| {
                    let e = p.entry(id).or_insert_with(|| Pad {
                        name: "Censor".into(),
                        colour: 7,
                        action: PadAction::Mixer {
                            action: MixerAction::Censor { file: None },
                            latch: false,
                        },
                    });
                    e.action = PadAction::Mixer {
                        action: MixerAction::Censor { file: None },
                        latch: false,
                    };
                });
            }))
            .child(button("pad-type-midi", "MIDI", kind_is_midi, cx, move |app, _, cx| {
                app.edit_pads(cx, |p| {
                    let e = p.entry(id).or_insert_with(|| Pad {
                        name: format!("MIDI {slot}"),
                        colour: 2,
                        action: PadAction::Midi(Midi::default()),
                    });
                    e.action = PadAction::Midi(Midi::default());
                });
            })),
    );

    let Some(pad) = pad else {
        return card.child(
            div()
                .text_color(theme::dim())
                .child("Choose an action type above to assign this pad."),
        );
    };

    // Name + colour row
    let mut colours = div().flex().gap_1();
    for c in 0..8u8 {
        let col = theme::channel_colour(c);
        colours = colours.child(
            div()
                .id(format!("pad-col-{c}"))
                .size(px(22.))
                .rounded_full()
                .bg(col)
                .cursor_pointer()
                .border_2()
                .border_color(if pad.colour == c {
                    theme::text()
                } else {
                    theme::panel()
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |app, _, _, cx| {
                        app.edit_pads(cx, |p| {
                            if let Some(entry) = p.get_mut(&id) {
                                entry.colour = c;
                            }
                        });
                    }),
                ),
        );
    }

    card = card
        .child(div().text_xs().text_color(theme::dim()).child("Label"))
        .child(app.text_input_box("pad-name", InputField::PadName, "Pad label", px(380.), window, cx))
        .child(div().text_xs().text_color(theme::dim()).child("Colour"))
        .child(colours);

    match pad.action {
        PadAction::Sound(sample) => {
            card = card
                .child(div().text_xs().text_color(theme::dim()).child("Audio file path (WAV / MP3 / FLAC / OGG / AAC)"))
                .child(app.text_input_box(
                    "pad-file",
                    InputField::PadFile,
                    "/path/to/sound.wav",
                    px(380.),
                    window,
                    cx,
                ))
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(button("pad-play-oneshot", "One-shot", sample.play == Play::OneShot, cx, move |app, _, cx| {
                            app.edit_pads(cx, |p| {
                                if let Some(Pad { action: PadAction::Sound(s), .. }) = p.get_mut(&id) {
                                    s.play = Play::OneShot;
                                }
                            });
                        }))
                        .child(button("pad-play-toggle", "Toggle", sample.play == Play::Toggle, cx, move |app, _, cx| {
                            app.edit_pads(cx, |p| {
                                if let Some(Pad { action: PadAction::Sound(s), .. }) = p.get_mut(&id) {
                                    s.play = Play::Toggle;
                                }
                            });
                        }))
                        .child(button("pad-play-hold", "Hold", sample.play == Play::Hold, cx, move |app, _, cx| {
                            app.edit_pads(cx, |p| {
                                if let Some(Pad { action: PadAction::Sound(s), .. }) = p.get_mut(&id) {
                                    s.play = Play::Hold;
                                }
                            });
                        })),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_4()
                        .child(div().text_xs().text_color(theme::dim()).child("Loop"))
                        .child(switch("pad-repeat", "Loop sample", sample.repeat, cx, move |app, cx| {
                            app.edit_pads(cx, |p| {
                                if let Some(Pad { action: PadAction::Sound(s), .. }) = p.get_mut(&id) {
                                    s.repeat = !s.repeat;
                                }
                            });
                        }))
                        .child(div().text_xs().text_color(theme::dim()).child("Resume"))
                        .child(switch("pad-resume", "Resume sample", sample.resume, cx, move |app, cx| {
                            app.edit_pads(cx, |p| {
                                if let Some(Pad { action: PadAction::Sound(s), .. }) = p.get_mut(&id) {
                                    s.resume = !s.resume;
                                }
                            });
                        })),
                )
                .child(slider(app, Slider::PadSampleGain, Some(sample.gain), true, cx))
                .child(slider(app, Slider::PadFadeIn, Some(sample.fade_in), true, cx))
                .child(slider(app, Slider::PadFadeOut, Some(sample.fade_out), true, cx));
        }
        PadAction::Voice { voice, latch } => {
            card = card
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(div().text_xs().text_color(theme::dim()).child("Latching (toggle vs hold)"))
                        .child(switch("pad-voice-latch", "Latch voice pad", latch, cx, move |app, cx| {
                            app.edit_pads(cx, |p| {
                                if let Some(Pad { action: PadAction::Voice { latch, .. }, .. }) = p.get_mut(&id) {
                                    *latch = !*latch;
                                }
                            });
                        })),
                )
                .child(button("pad-voice-copy", "Copy current Voice FX rack", false, cx, move |app, _, cx| {
                    let current = app.mixer.voice.clone();
                    app.edit_pads(cx, |p| {
                        if let Some(Pad { action: PadAction::Voice { voice, .. }, .. }) = p.get_mut(&id) {
                            *voice = current;
                        }
                    });
                }))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_1()
                        .child(button("pad-v-rev", "Reverb", voice.reverb.is_some(), cx, move |app, _, cx| {
                            app.edit_pads(cx, |p| {
                                if let Some(Pad { action: PadAction::Voice { voice, .. }, .. }) = p.get_mut(&id) {
                                    voice.reverb = if voice.reverb.is_some() { None } else { Some(Reverb::default()) };
                                }
                            });
                        }))
                        .child(button("pad-v-echo", "Echo", voice.echo.is_some(), cx, move |app, _, cx| {
                            app.edit_pads(cx, |p| {
                                if let Some(Pad { action: PadAction::Voice { voice, .. }, .. }) = p.get_mut(&id) {
                                    voice.echo = if voice.echo.is_some() { None } else { Some(Echo::default()) };
                                }
                            });
                        }))
                        .child(button("pad-v-robot", "Robot", voice.robot.is_some(), cx, move |app, _, cx| {
                            app.edit_pads(cx, |p| {
                                if let Some(Pad { action: PadAction::Voice { voice, .. }, .. }) = p.get_mut(&id) {
                                    voice.robot = if voice.robot.is_some() { None } else { Some(Robot::default()) };
                                }
                            });
                        }))
                        .child(button("pad-v-mega", "Megaphone", voice.megaphone.is_some(), cx, move |app, _, cx| {
                            app.edit_pads(cx, |p| {
                                if let Some(Pad { action: PadAction::Voice { voice, .. }, .. }) = p.get_mut(&id) {
                                    voice.megaphone = if voice.megaphone.is_some() { None } else { Some(Megaphone::default()) };
                                }
                            });
                        }))
                        .child(button("pad-v-pitch", "Pitch -4st", voice.pitch.is_some(), cx, move |app, _, cx| {
                            app.edit_pads(cx, |p| {
                                if let Some(Pad { action: PadAction::Voice { voice, .. }, .. }) = p.get_mut(&id) {
                                    voice.pitch = if voice.pitch.is_some() { None } else { Some(-4.0) };
                                }
                            });
                        }))
                        .child(button("pad-v-disg", "Disguise", voice.disguise, cx, move |app, _, cx| {
                            app.edit_pads(cx, |p| {
                                if let Some(Pad { action: PadAction::Voice { voice, .. }, .. }) = p.get_mut(&id) {
                                    voice.disguise = !voice.disguise;
                                }
                            });
                        })),
                );
        }
        PadAction::Mixer { action, latch } => {
            card = card
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(div().text_xs().text_color(theme::dim()).child("Latching (toggle vs hold)"))
                        .child(switch("pad-act-latch", "Latch mixer action", latch, cx, move |app, cx| {
                            app.edit_pads(cx, |p| {
                                if let Some(Pad { action: PadAction::Mixer { latch, .. }, .. }) = p.get_mut(&id) {
                                    *latch = !*latch;
                                }
                            });
                        })),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_1()
                        .child(button("pad-act-censor", "Censor", matches!(action, MixerAction::Censor { .. }), cx, move |app, _, cx| {
                            app.edit_pads(cx, |p| {
                                if let Some(Pad { action: PadAction::Mixer { action, .. }, .. }) = p.get_mut(&id) {
                                    *action = MixerAction::Censor { file: None };
                                }
                            });
                        }))
                        .child(button("pad-act-trash", "Trash-Talk", matches!(action, MixerAction::TrashTalk), cx, move |app, _, cx| {
                            app.edit_pads(cx, |p| {
                                if let Some(Pad { action: PadAction::Mixer { action, .. }, .. }) = p.get_mut(&id) {
                                    *action = MixerAction::TrashTalk;
                                }
                            });
                        }))
                        .child(button("pad-act-fade", "Fade", matches!(action, MixerAction::Fade { .. }), cx, move |app, _, cx| {
                            app.edit_pads(cx, |p| {
                                if let Some(Pad { action: PadAction::Mixer { action, .. }, .. }) = p.get_mut(&id) {
                                    *action = MixerAction::Fade {
                                        in_seconds: 1.5,
                                        out_seconds: 1.5,
                                        exclude_host: true,
                                    };
                                }
                            });
                        }))
                        .child(button("pad-act-back", "Backchannel", matches!(action, MixerAction::BackChannel { .. }), cx, move |app, _, cx| {
                            app.edit_pads(cx, |p| {
                                if let Some(Pad { action: PadAction::Mixer { action, .. }, .. }) = p.get_mut(&id) {
                                    *action = MixerAction::BackChannel {
                                        sources: BTreeSet::new(),
                                    };
                                }
                            });
                        }))
                        .child(button("pad-act-duck", "Ducking", matches!(action, MixerAction::Ducking { .. }), cx, move |app, _, cx| {
                            app.edit_pads(cx, |p| {
                                if let Some(Pad { action: PadAction::Mixer { action, .. }, .. }) = p.get_mut(&id) {
                                    *action = MixerAction::Ducking { depth: -18.0 };
                                }
                            });
                        })),
                );

            match action {
                MixerAction::Censor { .. } => {
                    card = card
                        .child(div().text_xs().text_color(theme::dim()).child("Optional custom censor sound (leave blank for 1 kHz bleep)"))
                        .child(app.text_input_box(
                            "pad-censor-file",
                            InputField::PadCensorFile,
                            "1 kHz bleep (default)",
                            px(380.),
                            window,
                            cx,
                        ));
                }
                MixerAction::Fade {
                    in_seconds,
                    out_seconds,
                    exclude_host,
                } => {
                    card = card
                        .child(slider(app, Slider::PadMixerFadeIn, Some(in_seconds), true, cx))
                        .child(slider(app, Slider::PadMixerFadeOut, Some(out_seconds), true, cx))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(div().text_xs().text_color(theme::dim()).child("Keep host mic unfaded"))
                                .child(switch("pad-fade-host", "Exclude host", exclude_host, cx, move |app, cx| {
                                    app.edit_pads(cx, |p| {
                                        if let Some(Pad {
                                            action:
                                                PadAction::Mixer {
                                                    action: MixerAction::Fade { exclude_host, .. },
                                                    ..
                                                },
                                            ..
                                        }) = p.get_mut(&id)
                                        {
                                            *exclude_host = !*exclude_host;
                                        }
                                    });
                                })),
                        );
                }
                MixerAction::Ducking { depth } => {
                    card = card.child(slider(app, Slider::PadDuckDepth, Some(depth), true, cx));
                }
                MixerAction::BackChannel { sources } => {
                    let mut row = div().flex().flex_wrap().gap_1();
                    for (ci, ch) in app.mixer.channels.iter().enumerate() {
                        let chosen = sources.contains(&ch.source);
                        let src = ch.source.clone();
                        row = row.child(button(
                            format!("pad-bc-src-{ci}"),
                            ch.label(),
                            chosen,
                            cx,
                            move |app, _, cx| {
                                let src = src.clone();
                                app.edit_pads(cx, |p| {
                                    if let Some(Pad {
                                        action:
                                            PadAction::Mixer {
                                                action: MixerAction::BackChannel { sources },
                                                ..
                                            },
                                        ..
                                    }) = p.get_mut(&id)
                                        && !sources.remove(&src)
                                    {
                                        sources.insert(src);
                                    }
                                });
                            },
                        ));
                    }
                    card = card
                        .child(div().text_xs().text_color(theme::dim()).child("Private backchannel targets:"))
                        .child(row);
                }
                MixerAction::TrashTalk => {
                    card = card.child(
                        div()
                            .text_xs()
                            .text_color(theme::dim())
                            .child("Mutes Chat output feed while Stream and Monitor continue normally."),
                    );
                }
            }
        }
        PadAction::Midi(midi) => {
            card = card
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(button("pad-midi-cc", "Control Change (CC)", !midi.note, cx, move |app, _, cx| {
                            app.edit_pads(cx, |p| {
                                if let Some(Pad { action: PadAction::Midi(m), .. }) = p.get_mut(&id) {
                                    m.note = false;
                                }
                            });
                        }))
                        .child(button("pad-midi-note", "Note", midi.note, cx, move |app, _, cx| {
                            app.edit_pads(cx, |p| {
                                if let Some(Pad { action: PadAction::Midi(m), .. }) = p.get_mut(&id) {
                                    m.note = true;
                                }
                            });
                        })),
                )
                .child(stepper("Channel", midi.channel, 1, 16, "midi-ch", cx, move |app, v, cx| {
                    app.edit_pads(cx, |p| {
                        if let Some(Pad { action: PadAction::Midi(m), .. }) = p.get_mut(&id) {
                            m.channel = v;
                        }
                    });
                }))
                .child(stepper(
                    if midi.note { "Note #" } else { "CC #" },
                    midi.number,
                    0,
                    127,
                    "midi-num",
                    cx,
                    move |app, v, cx| {
                        app.edit_pads(cx, |p| {
                            if let Some(Pad { action: PadAction::Midi(m), .. }) = p.get_mut(&id) {
                                m.number = v;
                            }
                        });
                    },
                ))
                .child(stepper("Value", midi.value, 0, 127, "midi-val", cx, move |app, v, cx| {
                    app.edit_pads(cx, |p| {
                        if let Some(Pad { action: PadAction::Midi(m), .. }) = p.get_mut(&id) {
                            m.value = v;
                        }
                    });
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_4()
                        .child(div().text_xs().text_color(theme::dim()).child("On press"))
                        .child(switch("pad-midi-press", "MIDI on press", midi.on_press, cx, move |app, cx| {
                            app.edit_pads(cx, |p| {
                                if let Some(Pad { action: PadAction::Midi(m), .. }) = p.get_mut(&id) {
                                    m.on_press = !m.on_press;
                                }
                            });
                        }))
                        .child(div().text_xs().text_color(theme::dim()).child("On release"))
                        .child(switch("pad-midi-rel", "MIDI on release", midi.on_release, cx, move |app, cx| {
                            app.edit_pads(cx, |p| {
                                if let Some(Pad { action: PadAction::Midi(m), .. }) = p.get_mut(&id) {
                                    m.on_release = !m.on_release;
                                }
                            });
                        })),
                );
        }
    }

    card
}

fn stepper(
    label: &'static str,
    val: u8,
    min: u8,
    max: u8,
    id: &'static str,
    cx: &mut Context<MicApp>,
    set: impl Fn(&mut MicApp, u8, &mut Context<MicApp>) + Clone + 'static,
) -> Div {
    let set_minus = set.clone();
    div()
        .flex()
        .items_center()
        .justify_between()
        .child(div().text_xs().text_color(theme::dim()).child(label))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(button(format!("{id}-dec"), "-", false, cx, move |app, _, cx| {
                    set_minus(app, val.saturating_sub(1).max(min), cx);
                }))
                .child(div().w(px(36.)).text_center().child(format!("{val}")))
                .child(button(format!("{id}-inc"), "+", false, cx, move |app, _, cx| {
                    set(app, val.saturating_add(1).min(max), cx);
                })),
        )
}
