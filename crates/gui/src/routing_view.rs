//! Routing tab: full Channel × Submix matrix, add/remove virtual inputs and extra microphones,
//! and ultra-low latency engine settings.
use crate::{
    app::MicApp,
    controls::{accent_button, button, heading, panel, switch},
    theme,
};
use gpui::{Context, Div, div, prelude::*, px};
use xdm100_core::{
    ipc::Request,
    mixer::{Channel, MAX_MICS, Mix, Mixer, Send, Source, Virtual},
};

pub fn render(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_3()
        .child(routing_matrix(app, cx))
        .child(channels_manager(app, cx))
        .child(engine_settings(app, cx))
}

fn routing_matrix(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    let mut table = div().flex().flex_col().gap_1();

    let mut header = div()
        .flex()
        .items_center()
        .gap_1()
        .child(div().w(px(140.)).text_xs().text_color(theme::dim()).child("Channel"));
    for mix in Mix::ALL {
        let short = match mix {
            Mix::Stream => "Stream",
            Mix::Chat => "Chat",
            Mix::Recording => "Rec",
            Mix::Monitor => "Mon",
            Mix::Headphones1 => "HP 1",
            Mix::Headphones2 => "HP 2",
            Mix::Headphones3 => "HP 3",
            Mix::Headphones4 => "HP 4",
        };
        header = header.child(
            div()
                .w(px(76.))
                .text_center()
                .text_xs()
                .text_color(theme::dim())
                .child(short),
        );
    }
    table = table.child(header);

    for (ci, ch) in app.mixer.channels.iter().enumerate() {
        let mut row = div().flex().items_center().gap_1().child(
            div()
                .w(px(140.))
                .flex()
                .items_center()
                .gap_2()
                .child(div().size(px(8.)).rounded_full().bg(theme::channel_colour(ch.colour)))
                .child(div().text_xs().child(ch.label())),
        );
        for mix in Mix::ALL {
            let send = ch.send(mix);
            let (label, accent, active) = match send {
                Send::Linked(off) if off.abs() < 0.05 => ("Link".into(), theme::live(), true),
                Send::Linked(off) => (format!("{off:+.0}"), theme::live(), true),
                Send::Unlinked(lvl) => (format!("{lvl:.0} dB"), theme::teal(), true),
                Send::Off => ("Off".into(), theme::track(), false),
            };
            row = row.child(
                div().w(px(76.)).flex().justify_center().child(accent_button(
                    format!("route-{ci}-{}", mix as usize),
                    label,
                    active,
                    accent,
                    cx,
                    move |app, _, cx| {
                        app.edit_mixer(cx, |m| {
                            if let Some(c) = m.channels.get_mut(ci) {
                                let next = match c.send(mix) {
                                    Send::Linked(_) => {
                                        if mix == Mix::Stream {
                                            Send::Off
                                        } else {
                                            Send::Unlinked(0.0)
                                        }
                                    }
                                    Send::Unlinked(_) => Send::Off,
                                    Send::Off => Send::Linked(0.0),
                                };
                                c.sends.insert(mix, next);
                            }
                        });
                    },
                )),
            );
        }
        table = table.child(row);
    }

    panel()
        .child(heading(
            "Submix routing matrix",
            "Click any cell to cycle Linked (follows main fader) -> Independent -> Off",
        ))
        .child(table)
}

fn channels_manager(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    let mut virtual_row = div().flex().flex_wrap().gap_2();
    for v in Virtual::ALL {
        let src = Source::Virtual(v);
        let present = app.mixer.channel(&src).is_some();
        virtual_row = virtual_row.child(button(
            format!("route-virt-{}", v.pipewire_name()),
            v.pipewire_description(),
            present,
            cx,
            move |app, _, cx| {
                app.edit_mixer(cx, |m| {
                    if let Some(pos) = m.channels.iter().position(|c| c.source == src) {
                        m.channels.remove(pos);
                    } else {
                        m.channels.push(Channel::new(src.clone()));
                    }
                });
            },
        ));
    }

    let pads_present = app.mixer.channel(&Source::Pads).is_some();
    virtual_row = virtual_row.child(button(
        "route-pads",
        "SMART Pads",
        pads_present,
        cx,
        |app, _, cx| {
            app.edit_mixer(cx, |m| {
                if let Some(pos) = m.channels.iter().position(|c| c.source == Source::Pads) {
                    m.channels.remove(pos);
                } else {
                    m.channels.push(Channel::new(Source::Pads));
                }
            });
        },
    ));

    let mic_count = app.mixer.channels.iter().filter(|c| c.source.is_mic()).count();
    let mut mic_row = div().flex().flex_wrap().items_center().gap_2();
    for (idx, dev) in app.state.devices.inputs.iter().enumerate() {
        // Skip the primary XDM-100 since it always owns Source::Xdm100.
        if dev.name.contains("XDM-100") || dev.description.contains("XDM-100") {
            continue;
        }
        let src = Source::Mic(dev.name.clone());
        let present = app.mixer.channel(&src).is_some();
        let desc = dev.description.clone();
        mic_row = mic_row.child(button(
            format!("route-mic-{idx}"),
            desc.clone(),
            present,
            cx,
            move |app, _, cx| {
                let src = src.clone();
                let desc = desc.clone();
                app.edit_mixer(cx, |m| {
                    if let Some(pos) = m.channels.iter().position(|c| c.source == src) {
                        m.channels.remove(pos);
                    } else if m.channels.iter().filter(|c| c.source.is_mic()).count() < MAX_MICS {
                        let mut ch = Channel::new(src);
                        ch.name = Some(desc);
                        m.channels.push(ch);
                    }
                });
            },
        ));
    }
    mic_row = mic_row.child(button(
        "route-refresh-devs",
        "Refresh PipeWire devices",
        false,
        cx,
        |app, _, _| {
            let _ = app.workers.service.send(Request::ListDevices);
        },
    ));

    panel()
        .child(heading(
            "Virtual inputs & microphones",
            format!("Toggle PipeWire virtual playback channels and add up to {MAX_MICS} microphones ({mic_count}/{MAX_MICS} active)"),
        ))
        .child(div().text_xs().text_color(theme::dim()).child("Virtual PipeWire playback sinks:"))
        .child(virtual_row)
        .child(div().text_xs().text_color(theme::dim()).child("Additional PipeWire microphones:"))
        .child(mic_row)
}

fn engine_settings(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    panel()
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(heading(
                    "Ultra-low latency mode",
                    "Use a 2.67 ms (128-sample) PipeWire quantum instead of 5.33 ms (256-sample)",
                ))
                .child(switch(
                    "route-ull",
                    "Ultra-low latency",
                    app.mixer.ultra_low_latency,
                    cx,
                    |app, cx| app.edit_mixer(cx, |m| m.ultra_low_latency = !m.ultra_low_latency),
                )),
        )
        .child(
            div().pt_1().child(accent_button(
                "route-reset-mixer",
                "Reset mixer to defaults",
                false,
                theme::hot(),
                cx,
                |app, _, cx| {
                    app.edit_mixer(cx, |m| *m = Mixer::default());
                },
            )),
        )
}
