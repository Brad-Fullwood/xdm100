//! Mixer tab: submix switcher, active submix master strip, and per-channel strips with faders,
//! stereo meters, mute/listen, and linked/unlinked/off submix sends.
use crate::{
    app::{MicApp, ViewTab},
    controls::{Slider, accent_button, button, compact_slider, heading, panel, stereo_meter, switch},
    theme,
};
use gpui::{Context, Div, div, prelude::*, px};
use xdm100_core::{
    ipc::Request,
    mixer::{FADER, Mix, Send, Source},
};

pub fn render(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    let mut root = div().flex().flex_col().gap_3();

    if !app.mixer.enabled {
        root = root.child(
            div()
                .px_4()
                .py_3()
                .rounded_lg()
                .bg(theme::panel())
                .border_1()
                .border_color(theme::hot())
                .flex()
                .items_center()
                .justify_between()
                .gap_3()
                .child(
                    div()
                        .text_color(theme::text())
                        .child("Virtual mixer is off. PipeWire sees the XDM-100 directly with no virtual devices. Turn the mixer on to enable UNIFY channels, submixes, SMART Pads, Voice FX and recording."),
                )
                .child(accent_button(
                    "mixer-enable-banner",
                    "Turn mixer on",
                    true,
                    theme::ok(),
                    cx,
                    |app, _, cx| app.edit_mixer(cx, |m| m.enabled = true),
                )),
        );
    }

    root = root
        .child(submix_bar(app, cx))
        .child(active_submix_master(app, cx))
        .child(channel_strips(app, cx));

    root
}

fn submix_bar(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    let mut row = div().flex().flex_wrap().items_center().gap_2();
    for mix in Mix::ALL {
        let out = app.mixer.output(mix);
        let selected = app.active_mix == mix;
        let label = if out.enabled {
            mix.label().to_string()
        } else {
            format!("{} (off)", mix.label())
        };
        row = row.child(button(
            format!("mix-tab-{}", mix.label().to_lowercase().replace(' ', "-")),
            label,
            selected,
            cx,
            move |app, _, cx| {
                app.active_mix = mix;
                cx.notify();
            },
        ));
    }
    panel()
        .child(heading(
            "Submixes",
            "Choose a mix to adjust its master output and independent channel sends",
        ))
        .child(row)
}

fn active_submix_master(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    let mix = app.active_mix;
    let out = app.mixer.output(mix);
    let peaks = app.mix_meters.get(&mix).copied().unwrap_or([0.0, 0.0]);
    let subtitle = match mix {
        Mix::Stream => "Main broadcast mix — creates PipeWire source \"UNIFY Stream\"",
        Mix::Chat => "Call/voice-chat mix (mix-minus excludes Chat input by default) — creates \"UNIFY Chat\"",
        Mix::Recording => "Internal feed for Stereo & Multitrack recordings",
        Mix::Monitor => "Desk speakers / main monitoring output",
        Mix::Headphones1 => "Primary headphones (defaults to XDM-100 headphone jack)",
        Mix::Headphones2 | Mix::Headphones3 | Mix::Headphones4 => "Additional headphone output",
    };

    let mut card = panel()
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_3()
                .child(heading(format!("{} mix", mix.label()), subtitle))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().text_xs().text_color(theme::dim()).child("Enabled"))
                        .child(switch("mix-enabled", "Enable submix", out.enabled, cx, move |app, cx| {
                            app.edit_mixer(cx, |m| {
                                let entry = m.outputs.entry(mix).or_default();
                                entry.enabled = !entry.enabled;
                            });
                        }))
                        .child(accent_button(
                            "mix-mute",
                            if out.muted { "Unmute mix" } else { "Mute mix" },
                            out.muted,
                            theme::muted(),
                            cx,
                            move |app, _, cx| {
                                app.edit_mixer(cx, |m| {
                                    let entry = m.outputs.entry(mix).or_default();
                                    entry.muted = !entry.muted;
                                });
                            },
                        )),
                ),
        )
        .child(stereo_meter(peaks, theme::live()))
        .child(compact_slider(
            app,
            Slider::MixOutputLevel(mix),
            "Master",
            out.level,
            if out.muted { theme::muted() } else { theme::live() },
            cx,
        ));

    if mix.is_output() {
        let current_device = out
            .device
            .as_deref()
            .and_then(|name| {
                app.state
                    .devices
                    .outputs
                    .iter()
                    .find(|d| d.name == name)
                    .map(|d| d.description.clone())
                    .or_else(|| Some(name.to_owned()))
            })
            .unwrap_or_else(|| {
                if mix == Mix::Headphones1 {
                    "Auto (XDM-100 Headphones / Default)".into()
                } else {
                    "System default output".into()
                }
            });

        let mut device_row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(div().text_xs().text_color(theme::dim()).child("Output device:"))
            .child(button(
                "mix-device-auto",
                "Auto",
                out.device.is_none(),
                cx,
                move |app, _, cx| {
                    app.edit_mixer(cx, |m| {
                        m.outputs.entry(mix).or_default().device = None;
                    });
                },
            ));

        for (idx, dev) in app.state.devices.outputs.iter().enumerate() {
            let chosen = out.device.as_deref() == Some(dev.name.as_str());
            let dev_name = dev.name.clone();
            let short = if dev.description.chars().count() > 28 {
                format!("{}...", dev.description.chars().take(25).collect::<String>())
            } else {
                dev.description.clone()
            };
            device_row = device_row.child(button(
                format!("mix-dev-{idx}"),
                short,
                chosen,
                cx,
                move |app, _, cx| {
                    let name = dev_name.clone();
                    app.edit_mixer(cx, |m| {
                        m.outputs.entry(mix).or_default().device = Some(name);
                    });
                },
            ));
        }
        device_row = device_row.child(button(
            "mix-dev-refresh",
            "Refresh",
            false,
            cx,
            |app, _, _| {
                let _ = app.workers.service.send(Request::ListDevices);
            },
        ));

        let heard = app.mixer.hears.get(&mix).copied().unwrap_or(mix);
        let mut hear_row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(div().text_xs().text_color(theme::dim()).child("Audition mix:"));
        for candidate in [Mix::Stream, Mix::Chat, Mix::Recording, mix] {
            let chosen = heard == candidate;
            let label = if candidate == mix {
                format!("Own ({})", mix.label())
            } else {
                candidate.label().to_string()
            };
            hear_row = hear_row.child(button(
                format!("mix-hear-{}-{}", mix as usize, candidate as usize),
                label,
                chosen,
                cx,
                move |app, _, cx| {
                    app.edit_mixer(cx, |m| {
                        if candidate == mix {
                            m.hears.remove(&mix);
                        } else {
                            m.hears.insert(mix, candidate);
                        }
                    });
                },
            ));
        }

        card = card
            .child(div().text_xs().text_color(theme::dim()).child(format!("Active device: {current_device}")))
            .child(device_row)
            .child(hear_row);
    }

    let acts = app.state.actions;
    if acts.censor || acts.trash_talk || acts.faded || acts.backchannel || acts.ducking {
        let mut badges = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .pt_1()
            .child(div().text_xs().text_color(theme::dim()).child("Active actions:"));
        for (on, label) in [
            (acts.censor, "CENSOR"),
            (acts.trash_talk, "TRASH-TALK"),
            (acts.faded, "FADED"),
            (acts.backchannel, "BACKCHANNEL"),
            (acts.ducking, "DUCKING"),
        ] {
            if on {
                badges = badges.child(
                    div()
                        .px_2()
                        .py_0p5()
                        .rounded_sm()
                        .bg(theme::hot())
                        .text_color(theme::background())
                        .text_xs()
                        .child(label),
                );
            }
        }
        badges = badges.child(button("mixer-clear-actions", "Stop all actions", false, cx, |app, _, _| {
            let _ = app.workers.service.send(Request::PadStopAll);
        }));
        card = card.child(badges);
    }

    card
}

fn channel_strips(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    let mix = app.active_mix;
    let mut grid = div().flex().flex_wrap().items_stretch().gap_3();

    for (idx, ch) in app.mixer.channels.iter().enumerate() {
        let accent = theme::channel_colour(ch.colour);
        let peaks = app
            .channel_meters
            .get(&ch.source.key())
            .copied()
            .unwrap_or([0.0, 0.0]);
        let send = ch.send(mix);
        let eff_db = ch.level_in(mix);
        let source_for_dsp = ch.source.clone();

        let mut strip = div()
            .flex()
            .flex_col()
            .gap_2()
            .w(px(252.))
            .p_3()
            .rounded_lg()
            .bg(theme::panel())
            .border_1()
            .border_color(if ch.listen { theme::hot() } else { theme::border() })
            .child(div().h(px(4.)).rounded_sm().bg(accent))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_base()
                            .child(ch.label()),
                    )
                    .when(ch.source.is_mic(), |s| {
                        s.child(button(
                            format!("ch-dsp-{idx}"),
                            "DSP",
                            false,
                            cx,
                            move |app, _, cx| {
                                app.processing_source = source_for_dsp.clone();
                                app.active_tab = ViewTab::Processing;
                                cx.notify();
                            },
                        ))
                    }),
            )
            .child(stereo_meter(peaks, accent))
            .child(compact_slider(
                app,
                Slider::ChannelLevel(idx),
                "Fader",
                ch.level,
                if ch.muted { theme::muted() } else { accent },
                cx,
            ));

        if ch.source != Source::Xdm100 {
            strip = strip.child(compact_slider(
                app,
                Slider::ChannelGain(idx),
                "Trim",
                ch.gain,
                theme::dim(),
                cx,
            ));
        }

        if mix != Mix::Stream {
            let eff_label = match eff_db {
                Some(db) => format!("In {}: {db:+.1} dB", mix.label()),
                None => format!("In {}: Off", mix.label()),
            };
            let is_linked = matches!(send, Send::Linked(_));
            let is_unlinked = matches!(send, Send::Unlinked(_));
            let is_off = matches!(send, Send::Off);

            let mut send_box = div()
                .flex()
                .flex_col()
                .gap_1()
                .p_2()
                .rounded_md()
                .bg(theme::surface())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(div().text_xs().text_color(theme::dim()).child(eff_label)),
                )
                .child(
                    div()
                        .flex()
                        .gap_1()
                        .child(button(
                            format!("send-link-{idx}"),
                            "Link",
                            is_linked,
                            cx,
                            move |app, _, cx| {
                                app.edit_mixer(cx, |m| {
                                    if let Some(c) = m.channels.get_mut(idx) {
                                        c.sends.insert(mix, Send::Linked(0.0));
                                    }
                                });
                            },
                        ))
                        .child(accent_button(
                            format!("send-indep-{idx}"),
                            "Indep",
                            is_unlinked,
                            theme::teal(),
                            cx,
                            move |app, _, cx| {
                                app.edit_mixer(cx, |m| {
                                    if let Some(c) = m.channels.get_mut(idx) {
                                        let lvl = c.level_in(mix).unwrap_or(0.0);
                                        c.sends.insert(mix, Send::Unlinked(lvl));
                                    }
                                });
                            },
                        ))
                        .child(accent_button(
                            format!("send-off-{idx}"),
                            "Off",
                            is_off,
                            theme::muted(),
                            cx,
                            move |app, _, cx| {
                                app.edit_mixer(cx, |m| {
                                    if let Some(c) = m.channels.get_mut(idx) {
                                        c.sends.insert(mix, Send::Off);
                                    }
                                });
                            },
                        )),
                );

            match send {
                Send::Linked(offset) => {
                    send_box = send_box.child(compact_slider(
                        app,
                        Slider::ChannelSendOffset(idx),
                        "Offset",
                        offset,
                        theme::live(),
                        cx,
                    ));
                }
                Send::Unlinked(level) => {
                    send_box = send_box.child(compact_slider(
                        app,
                        Slider::ChannelSendLevel(idx),
                        "Send",
                        level.clamp(FADER.min, FADER.max),
                        theme::teal(),
                        cx,
                    ));
                }
                Send::Off => {}
            }
            strip = strip.child(send_box);
        }

        strip = strip.child(
            div()
                .flex()
                .gap_2()
                .pt_1()
                .child(accent_button(
                    format!("ch-mute-{idx}"),
                    if ch.muted { "Muted" } else { "Mute" },
                    ch.muted,
                    theme::muted(),
                    cx,
                    move |app, _, cx| {
                        app.edit_mixer(cx, |m| {
                            if let Some(c) = m.channels.get_mut(idx) {
                                c.muted = !c.muted;
                            }
                        });
                    },
                ))
                .child(accent_button(
                    format!("ch-listen-{idx}"),
                    "Listen",
                    ch.listen,
                    theme::hot(),
                    cx,
                    move |app, _, cx| {
                        app.edit_mixer(cx, |m| {
                            if let Some(c) = m.channels.get_mut(idx) {
                                c.listen = !c.listen;
                            }
                        });
                    },
                )),
        );

        grid = grid.child(strip);
    }

    grid
}
