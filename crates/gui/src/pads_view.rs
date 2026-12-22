//! The Pads page: a bank of eight rubber pads, and what the selected one does.
use crate::{
    app::{Confirm, InputField, MicApp},
    controls::{
        Control, Look, button, choices, dial, icon, note, on_rack, panel, tip, title, toggle,
    },
    mic_view::pedal_row,
    mixer_view::channel_name,
    theme,
};
use gpui::{
    BoxShadow, Context, Div, ExternalPaths, Hsla, MouseButton, Role, SharedString, Window, div,
    linear_color_stop, linear_gradient, prelude::*, px,
};
use std::collections::BTreeSet;
use xdm100_core::{
    ipc::Request,
    mixer::{BANKS, Midi, MixerAction, PADS_PER_BANK, Pad, PadAction, Play, Sample, Voice},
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

pub fn render(app: &MicApp, window: &Window, cx: &mut Context<MicApp>) -> Div {
    let banks = (0..BANKS).map(|bank| {
        let used = (0..PADS_PER_BANK).filter(|i| app.pads.contains_key(&(bank * PADS_PER_BANK + i))).count();
        let letter = (b'A' + bank) as char;
        let label = if used > 0 { format!("{letter} ({used})") } else { letter.to_string() };
        (bank, SharedString::from(label))
    });
    div()
        .flex()
        .flex_col()
        .gap_5()
        .child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(title("Pads", 26.))
                .child(note(
                    "RØDE calls these SMART pads. Each one is a button that does something the \
                     moment you press it: play a sound, change your voice, bleep out a word. Your \
                     stream and recordings hear them. A call hears them when it uses \"Mixer: Call \
                     microphone\".",
                )),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(div().text_color(theme::dim()).child("Bank"))
                        .child(choices("bank", banks, &app.bank, theme::exciter(), cx, |app, bank, cx| {
                            app.bank = bank;
                            app.selected_pad = bank * PADS_PER_BANK;
                            app.confirm = None;
                            cx.notify();
                        })),
                )
                .child(
                    button("stop-pads", Some("square"), "Stop everything", Look::Quiet, cx, |app, _, _| {
                        app.send(Request::PadStopAll)
                    })
                    .tooltip(tip("Stops every sound and switches every pad off.")),
                ),
        )
        .child(grid(app, cx))
        .child(editor(app, window, cx))
}

fn grid(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    let mut rows = div().flex().flex_col().gap_3().p_4().rounded_xl().bg(theme::well());
    let across = PADS_PER_BANK / 2;
    for row in 0..2 {
        let mut line = div().flex().gap_3();
        for column in 0..across {
            line = line.child(pad(app, app.bank * PADS_PER_BANK + row * across + column, cx));
        }
        rows = rows.child(line);
    }
    rows
}

/// A rubber pad. It lights up in its own colour while it is on.
fn pad(app: &MicApp, id: u8, cx: &mut Context<MicApp>) -> impl IntoElement {
    let slot = app.pads.get(&id);
    let status = app.state.pad_status.get(&id).copied().unwrap_or_default();
    let selected = app.selected_pad == id;
    let colour = slot.map_or(theme::line(), |p| theme::paint(p.colour));
    let on = status.active;
    let (top, bottom, text) = match slot {
        None => (theme::panel(), theme::rail(), theme::dim()),
        Some(_) if on => (theme::mix(colour, gpui::white(), 0.3), colour, theme::ink()),
        Some(_) => (
            theme::mix(theme::raised(), colour, 0.30),
            theme::mix(theme::rail(), colour, 0.14),
            theme::text(),
        ),
    };
    let missing = matches!(slot, Some(Pad { action: PadAction::Sound(s), .. }) if s.file.as_os_str().is_empty());
    let selector = format!("pad-{id}");
    div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector)
        .role(Role::Button)
        .aria_label(slot.map_or("Empty pad".to_owned(), |p| p.name.clone()))
        .tab_index(0)
        .group("pad")
        .relative()
        .flex_1()
        .min_w_0()
        .h(px(132.))
        .flex()
        .flex_col()
        .justify_between()
        .p_3()
        .rounded_lg()
        .border_2()
        .border_color(if selected { theme::text() } else { colour.opacity(0.55) })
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
                app.load_pad(id, file.clone(), cx);
            }
        }))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |app, _, _, cx| {
                app.selected_pad = id;
                app.confirm = None;
                if app.pads.contains_key(&id) {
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
                .items_center()
                .justify_between()
                .child(icon(
                    slot.map_or("plus", |p| Kind::of(&p.action).glyph()),
                    24.,
                    if on || slot.is_none() { text } else { colour },
                ))
                .when(slot.is_some(), |s| {
                    s.child(
                        div()
                            .id("edit")
                            .p_1()
                            .rounded_sm()
                            .hover(|s| s.bg(theme::text().opacity(0.2)))
                            .tooltip(tip("Change this pad without pressing it"))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |app, _, _, cx| {
                                    app.selected_pad = id;
                                    app.confirm = None;
                                    cx.stop_propagation();
                                    cx.notify();
                                }),
                            )
                            .child(icon("pencil", 16., text)),
                    )
                }),
        )
        .child(
            div()
                .child(
                    title(slot.map_or("Empty".to_owned(), |p| p.name.clone()), 20.).truncate(),
                )
                .child(
                    div()
                        .text_size(px(13.))
                        .truncate()
                        .child(match slot {
                            None => "Drop a sound here, or click",
                            Some(_) if missing => "No file chosen yet",
                            Some(p) => describe(&p.action),
                        }),
                ),
        )
        .when(on && status.progress > 0.0, |s| {
            s.child(
                div()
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

fn describe(action: &PadAction) -> &'static str {
    match action {
        PadAction::Sound(sample) => match sample.play {
            Play::OneShot => "Plays to the end",
            Play::Toggle => "Press to start and stop",
            Play::Hold => "Plays while held",
        },
        PadAction::Voice { .. } => "Voice effect",
        PadAction::Mixer { action, .. } => mixer_story(action).0,
        PadAction::Midi(_) => "MIDI",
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

fn editor(app: &MicApp, window: &Window, cx: &mut Context<MicApp>) -> Div {
    let id = app.selected_pad;
    let place = format!("Pad {}{}", (b'A' + id / PADS_PER_BANK) as char, id % PADS_PER_BANK + 1);
    let Some(pad) = app.pads.get(&id) else {
        let mut kinds = div().flex().flex_wrap().gap_3();
        for kind in Kind::ALL {
            kinds = kinds.child(kind_card(id, kind, cx));
        }
        return panel()
            .child(title(format!("{place} is empty. What should it do?"), 22.))
            .child(kinds);
    };
    let kind = Kind::of(&pad.action);
    let sure = app.confirm == Some(Confirm::ClearPad(id));
    let mut paints = div().flex().gap_2();
    for c in 0..theme::PAINT.len() as u8 {
        paints = paints.child(
            div()
                .id(("paint", c as usize))
                .role(Role::RadioButton)
                .tab_index(0)
                .size(px(26.))
                .rounded_full()
                .cursor_pointer()
                .border_3()
                .border_color(if pad.colour == c { theme::text() } else { theme::panel() })
                .focus_visible(|s| s.border_color(theme::amber()))
                .bg(theme::paint(c))
                .on_click(cx.listener(move |app, _, _, cx| app.edit_pad(cx, |p| p.colour = c))),
        );
    }
    let head = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_4()
        .child(title(place, 22.))
        .child(app.text_field("pad-name", InputField::PadName, "Pad name", px(220.), window, cx))
        .child(paints)
        .child(div().flex_1())
        .child(if sure {
            div()
                .flex()
                .items_center()
                .gap_2()
                .child("Empty this pad?")
                .child(button("clear-yes", None, "Yes", Look::Lit(theme::red()), cx, move |app, _, cx| {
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
            div().child(button("clear-pad", Some("trash-2"), "Empty", Look::Quiet, cx, move |app, _, cx| {
                app.confirm = Some(Confirm::ClearPad(id));
                cx.notify();
            }))
        });
    let kinds = Kind::ALL.map(|k| (k, SharedString::from(k.label())));
    let colour = theme::paint(pad.colour);
    panel()
        .gap_4()
        .child(head)
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_3()
                .child(choices("pad-kind", kinds, &kind, colour, cx, |app, to, cx| {
                    app.edit_pad(cx, |p| {
                        if Kind::of(&p.action) != to {
                            p.action = to.new_action();
                        }
                    })
                }))
                .child(note(kind.about())),
        )
        .child(match &pad.action {
            PadAction::Sound(sample) => sound(app, sample, colour, cx),
            PadAction::Voice { voice, latch } => voice_pad(voice, *latch, colour, cx),
            PadAction::Mixer { action, latch } => mixer_pad(app, action, *latch, colour, cx),
            PadAction::Midi(midi) => midi_pad(midi, colour, cx),
        })
}

fn kind_card(id: u8, kind: Kind, cx: &mut Context<MicApp>) -> impl IntoElement {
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
        .min_w(px(210.))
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
                        name: kind.label().into(),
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

fn sound(app: &MicApp, sample: &Sample, colour: Hsla, cx: &mut Context<MicApp>) -> Div {
    let id = app.selected_pad;
    let file = sample
        .file
        .file_name()
        .map_or("No file chosen yet".to_owned(), |f| f.to_string_lossy().into_owned());
    let plays = [
        (Play::OneShot, "Plays to the end".into()),
        (Play::Toggle, "Press to start, press to stop".into()),
        (Play::Hold, "Only while held".into()),
    ];
    let skin = on_rack(colour);
    div()
        .flex()
        .flex_col()
        .gap_4()
        .child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(icon("audio-lines", 20., colour))
                .child(div().min_w_0().truncate().child(file))
                .child(button("pad-file", Some("folder-open"), "Choose a file", Look::Quiet, cx, move |app, _, cx| {
                    app.choose_file(cx, move |app, file, cx| app.load_pad(id, file, cx))
                })),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap_3()
                .child(dial(Control::PadGain, Some(sample.gain), 64., skin, cx))
                .child(dial(Control::PadStart, Some(sample.start), 64., skin, cx))
                .child(dial(Control::PadFadeIn, Some(sample.fade_in), 64., skin, cx))
                .child(dial(Control::PadFadeOut, Some(sample.fade_out), 64., skin, cx))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .justify_center()
                        .gap_3()
                        .ml_3()
                        .child(section(
                            "When I press it",
                            choices("pad-play", plays, &sample.play, colour, cx, |app, to, cx| {
                                app.edit_pad(cx, |p| {
                                    if let PadAction::Sound(s) = &mut p.action {
                                        s.play = to;
                                    }
                                })
                            }),
                        ))
                        .child(
                            div()
                                .flex()
                                .gap_5()
                                .child(toggle("pad-repeat", "Play on a loop", sample.repeat, skin, cx, |app, cx| {
                                    app.edit_pad(cx, |p| {
                                        if let PadAction::Sound(s) = &mut p.action {
                                            s.repeat = !s.repeat;
                                        }
                                    })
                                }))
                                .child(toggle(
                                    "pad-resume",
                                    "Carry on where it stopped",
                                    sample.resume,
                                    skin,
                                    cx,
                                    |app, cx| {
                                        app.edit_pad(cx, |p| {
                                            if let PadAction::Sound(s) = &mut p.action {
                                                s.resume = !s.resume;
                                            }
                                        })
                                    },
                                )),
                        ),
                ),
        )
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
        .child(pedal_row(voice, true, cx))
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
