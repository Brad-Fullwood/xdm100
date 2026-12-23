//! The Mixer page: where the sound goes, how loud each part is there, and which program plays into
//! which channel.
use crate::{
    app::{Confirm, MicApp, SILENT},
    controls::{
        Control, FADER_HEIGHT, Look, button, choices, dial, fader, format, icon, lamp, led_column,
        led_row, menu, note, on_rack, panel, tip, title, toggle,
    },
    theme,
};
use gpui::{Context, Div, FontWeight, Hsla, Role, SharedString, Toggled, div, prelude::*, px};
use xdm100_core::{
    ipc::Request,
    mixer::{Channel, FADER, MAX_MICS, Mix, Mixer, Send, Source, Virtual},
};

/// The outputs for extra headphones, which most people do not have.
const EXTRA: [Mix; 3] = [Mix::Headphones2, Mix::Headphones3, Mix::Headphones4];

pub fn mix_name(mix: Mix) -> &'static str {
    match mix {
        Mix::Stream => "Stream",
        Mix::Chat => "Call",
        Mix::Recording => "Recording",
        Mix::Monitor => "Speakers",
        Mix::Headphones1 => "Headphones",
        Mix::Headphones2 => "Headphones 2",
        Mix::Headphones3 => "Headphones 3",
        Mix::Headphones4 => "Headphones 4",
    }
}

fn mix_look(mix: Mix) -> (&'static str, Hsla, &'static str) {
    match mix {
        Mix::Stream => ("radio", theme::exciter(), "What your viewers hear"),
        Mix::Chat => ("phone", theme::gate(), "What people on a call hear"),
        Mix::Recording => ("circle", theme::compressor(), "What goes in the file"),
        Mix::Monitor => ("speaker", theme::big_bottom(), "What your speakers play"),
        _ => ("headphones", theme::phones(), "What you hear in headphones"),
    }
}

fn mix_story(mix: Mix) -> &'static str {
    match mix {
        Mix::Stream => {
            "In OBS, choose \"Mixer: Stream microphone\" as the audio source. This is the main mix: \
             the other mixes copy its faders until you change them."
        }
        Mix::Chat => {
            "In Teams, Zoom or Discord, choose \"Mixer: Call microphone\" as the microphone when you \
             want callers to hear your music, pads or voice effects. For a normal call choose the \
             XDM-100 itself and ignore this mix."
        }
        Mix::Recording => {
            "The Record button saves this mix. Your mic goes in at full level whatever its Stream \
             fader says."
        }
        Mix::Monitor => {
            "What you hear from your speakers. Your own mic is left out so that it does not howl."
        }
        _ => {
            "A separate mix for headphones, so you can hear things your viewers and callers do not."
        }
    }
}

/// A device's readable name.
fn device_name(app: &MicApp, node: &str) -> SharedString {
    app.state
        .devices
        .inputs
        .iter()
        .chain(&app.state.devices.outputs)
        .find(|d| d.name == node)
        .map_or_else(|| node.to_owned(), |d| d.description.clone())
        .into()
}

pub fn channel_name(app: &MicApp, channel: &Channel) -> SharedString {
    match (&channel.name, &channel.source) {
        (Some(name), _) => name.clone().into(),
        (None, Source::Mic(node)) => device_name(app, node),
        (None, Source::Xdm100) => "Your mic".into(),
        (None, Source::Virtual(v)) => virtual_name(*v).into(),
        (None, Source::Pads) => "Pads".into(),
    }
}

fn virtual_name(v: Virtual) -> &'static str {
    match v {
        Virtual::System => "System",
        Virtual::Game => "Game",
        Virtual::Music => "Music",
        Virtual::Browser => "Browser",
        Virtual::Chat => "Call",
        Virtual::Virtual1 => "Spare 1",
        Virtual::Virtual2 => "Spare 2",
    }
}

fn source_look(source: &Source) -> (&'static str, &'static str) {
    match source {
        Source::Xdm100 => ("mic", "The XDM-100"),
        Source::Mic(_) => ("mic", "Another microphone"),
        Source::Pads => ("layout-grid", "Sounds from the Pads page"),
        Source::Virtual(v) => match v {
            Virtual::System => ("monitor", "Notifications and anything else"),
            Virtual::Game => ("gamepad-2", "Your game"),
            Virtual::Music => ("music", "Your music player"),
            Virtual::Browser => ("globe", "Your web browser"),
            Virtual::Chat => ("message-circle", "The people on your call"),
            _ => ("volume-2", "Use it for anything"),
        },
    }
}

fn shown_mixes(mixer: &Mixer) -> Vec<Mix> {
    Mix::ALL
        .into_iter()
        .filter(|mix| !EXTRA.contains(mix) || mixer.output(*mix).enabled)
        .collect()
}

pub fn render(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    let on = app.mixer.enabled;
    let page = div().flex().flex_col().gap_5().child(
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
                    .child(title("Mixer", 26.))
                    .child(note(
                        "Combines your mic, your programs and your pads, and makes a different \
                         blend for each place the sound goes. You only need it for streaming, for \
                         playing sounds into a call, or for recording more than your voice.",
                    )),
            )
            .child(toggle(
                "mixer-power",
                if on { "Mixer on" } else { "Mixer off" },
                on,
                on_rack(theme::live()),
                cx,
                |app, cx| app.edit_mixer(cx, |m| m.enabled = !m.enabled),
            )),
    );
    if !on {
        return page.child(
            panel()
                .items_center()
                .py_8()
                .child(icon("sliders-vertical", 44., theme::dim()))
                .child(title("The mixer is off", 24.))
                .child(note(
                    "The XDM-100 works as a normal microphone and nothing extra shows up in your \
                     sound settings. Turning the mixer on adds its microphones and channels to them.",
                ).text_center())
                .child(button("mixer-on", Some("power"), "Turn on the mixer", Look::Lit(theme::live()), cx, |app, _, cx| {
                    app.edit_mixer(cx, |m| m.enabled = true)
                })),
        );
    }
    page.child(destinations(app, cx))
        .child(strips(app, cx))
        .child(programs(app, cx))
        .child(crate::controls::panel().gap_3().child(crate::controls::title("Apps that hear you", 23.)).child(crate::mic_view::hearers(app, cx)))
        .child(options(app, cx))
}

/// The mixes to choose from, and what the chosen one is for.
fn destinations(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    let mixes = shown_mixes(&app.mixer);
    let mut row = div().flex().flex_wrap().gap_2();
    for mix in &mixes {
        row = row.child(destination(app, *mix, cx));
    }
    let mix = app.active_mix;
    let (_, colour, _) = mix_look(mix);
    let output = app.mixer.output(mix);
    let enabled = output.enabled;
    let muted = output.muted;
    let mut tools = div().flex().flex_wrap().items_center().gap_4();
    tools = tools.child(toggle(
        "mix-enabled",
        if enabled { "In use" } else { "Not in use" },
        enabled,
        on_rack(colour),
        cx,
        move |app, cx| {
            app.edit_mixer(cx, |m| {
                let output = m.outputs.entry(mix).or_default();
                output.enabled = !output.enabled;
            });
            if EXTRA.contains(&mix) {
                app.active_mix = Mix::Headphones1;
            }
        },
    ));
    if enabled {
        tools = tools.child(
            button(
                "mix-mute",
                Some(if muted { "volume-x" } else { "volume-2" }),
                if muted { "Silenced" } else { "Silence" },
                if muted { Look::Lit(theme::red()) } else { Look::Quiet },
                cx,
                move |app, _, cx| {
                    app.edit_mixer(cx, |m| {
                        let output = m.outputs.entry(mix).or_default();
                        output.muted = !output.muted;
                    })
                },
            )
            .tooltip(tip("Stops all sound going to this mix.")),
        );
        if mix.is_output() {
            tools = tools.child(playback_device(app, mix, cx)).child(hears(app, mix, cx));
        }
        if mix == Mix::Recording {
            tools = tools.child(toggle(
                "auto-level",
                "Make finished recordings a normal loudness",
                app.mixer.auto_level,
                on_rack(colour),
                cx,
                |app, cx| app.edit_mixer(cx, |m| m.auto_level = !m.auto_level),
            ));
        }
        let next = EXTRA.into_iter().find(|m| !app.mixer.output(*m).enabled);
        if let Some(next) = next.filter(|_| mix >= Mix::Headphones1) {
            tools = tools.child(
                button("add-headphones", Some("plus"), "Add another pair", Look::Quiet, cx, move |app, _, cx| {
                    app.edit_mixer(cx, |m| m.outputs.entry(next).or_default().enabled = true);
                    app.active_mix = next;
                })
                .tooltip(tip("Makes a separate mix for headphones on another device, such as a guest's.")),
            );
        }
    }
    div().flex().flex_col().gap_2().child(row).child(
        panel()
            .flex_row()
            .items_center()
            .gap_4()
            .when(enabled, |s| {
                s.child(dial(
                    Control::MixLevel(mix),
                    Some(output.level),
                    64.,
                    on_rack(colour),
                    cx,
                ))
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap_3()
                    .child(note(mix_story(mix)).text_color(theme::text()))
                    .child(tools),
            ),
    )
}

fn destination(app: &MicApp, mix: Mix, cx: &mut Context<MicApp>) -> impl IntoElement {
    let (glyph, colour, what) = mix_look(mix);
    let chosen = app.active_mix == mix;
    let output = app.mixer.output(mix);
    let live = output.enabled && !output.muted;
    let level = app.mix_meters.get(&mix).filter(|_| live).map_or([SILENT; 2], |p| {
        [p[0].level.max(p[1].level), p[0].held.max(p[1].held)]
    });
    let text = if chosen { theme::ink() } else { theme::text() };
    let id = format!("mix-{}", mix_name(mix).to_lowercase().replace(' ', "-"));
    div()
        .id(SharedString::from(id.clone()))
        .debug_selector(move || id)
        .role(Role::Tab)
        .aria_label(mix_name(mix))
        .aria_toggled(if chosen { Toggled::True } else { Toggled::False })
        .tab_index(0)
        .flex_1()
        .min_w(px(190.))
        .flex()
        .flex_col()
        .gap_2()
        .p_3()
        .rounded_lg()
        .cursor_pointer()
        .bg(if chosen { colour } else { theme::panel() })
        .text_color(text)
        .when(!chosen, |s| s.hover(|s| s.bg(theme::raised())))
        .focus_visible(|s| s.border_2().border_color(theme::text()))
        .on_click(cx.listener(move |app, _, _, cx| {
            app.active_mix = mix;
            app.menu = None;
            cx.notify();
        }))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(icon(glyph, 20., if chosen { theme::ink() } else { colour }))
                .child(title(mix_name(mix), 21.).flex_1())
                .child(lamp(live, theme::live(), 10.)),
        )
        .child(
            div()
                .text_size(px(13.5))
                .line_height(px(17.))
                .text_color(if chosen { theme::ink() } else { theme::dim() })
                .child(if output.enabled { what } else { "Not in use" }),
        )
        .child(led_row(level[0], level[1]))
}

fn playback_device(app: &MicApp, mix: Mix, cx: &mut Context<MicApp>) -> Div {
    let chosen = app.mixer.output(mix).device;
    let usual = if mix == Mix::Headphones1 {
        "The socket on the XDM-100"
    } else {
        "Your default speakers"
    };
    let outputs = app.state.devices.outputs.clone();
    let mut items = vec![(SharedString::from(usual), chosen.is_none())];
    items.extend(
        outputs
            .iter()
            .map(|d| (d.description.clone().into(), chosen.as_ref() == Some(&d.name))),
    );
    let shown = chosen.as_ref().map_or(usual.into(), |node| device_name(app, node));
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(div().text_color(theme::dim()).child("Plays on"))
        .child(menu(app, "mix-device", shown, items, cx, move |app, i, cx| {
            let device = i.checked_sub(1).and_then(|i| outputs.get(i)).map(|d| d.name.clone());
            app.edit_mixer(cx, |m| m.outputs.entry(mix).or_default().device = device);
        }))
}

/// Which mix a person listening here hears.
fn hears(app: &MicApp, mix: Mix, cx: &mut Context<MicApp>) -> Div {
    let now = app.mixer.hears.get(&mix).copied().unwrap_or(mix);
    let others: Vec<Mix> = std::iter::once(mix)
        .chain([Mix::Stream, Mix::Chat, Mix::Recording].into_iter().filter(|m| *m != mix))
        .collect();
    let label = |other: Mix| -> SharedString {
        if other == mix {
            "Its own mix".into()
        } else {
            format!("Exactly what {} gets", mix_name(other)).into()
        }
    };
    let items = others.iter().map(|m| (label(*m), *m == now)).collect();
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(div().text_color(theme::dim()).child("You hear"))
        .child(menu(app, "mix-hears", label(now), items, cx, move |app, i, cx| {
            let to = others[i];
            app.edit_mixer(cx, |m| {
                if to == mix {
                    m.hears.remove(&mix);
                } else {
                    m.hears.insert(mix, to);
                }
            });
        }))
}

fn strips(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    let mix = app.active_mix;
    let mut row = div().flex().flex_wrap().gap_2();
    for index in 0..app.mixer.channels.len() {
        row = row.child(strip(app, index, cx));
    }
    row = row.children(add_channel(app, cx));
    div()
        .flex()
        .flex_col()
        .gap_3()
        .child(title(format!("Levels in the {} mix", mix_name(mix)), 22.))
        .when(mix != Mix::Stream, |s| {
            s.child(note(
                "A linked fader moves together with the same fader in the Stream mix. Unlink it to \
                 give it a level of its own here.",
            ))
        })
        .child(row)
}

fn strip(app: &MicApp, index: usize, cx: &mut Context<MicApp>) -> Div {
    let channel = &app.mixer.channels[index];
    let mix = app.active_mix;
    let source = channel.source.clone();
    let name = channel_name(app, channel);
    let (glyph, what) = source_look(&source);
    let colour = theme::paint(channel.colour);
    let send = channel.send(mix);
    let included = mix == Mix::Stream || send != Send::Off;
    let peaks = app
        .channel_meters
        .get(&source.key())
        .map_or([[SILENT; 2]; 2], |sides| sides.map(|p| [p.level, p.held]));
    let value = app.fader(index);
    let (muted, listen) = (channel.muted, channel.listen);
    let removable = source != Source::Xdm100;

    let head = div()
        .flex()
        .items_center()
        .gap_2()
        .px_3()
        .py_2()
        .rounded_t_lg()
        .bg(if included && !muted { colour } else { theme::faded(colour) })
        .text_color(theme::ink())
        .child(icon(glyph, 18., theme::ink()))
        .child(title(name.clone(), 19.).flex_1().min_w_0().truncate())
        .when(removable, |s| {
            let source = source.clone();
            s.child(
                div()
                    .id(SharedString::from(format!("remove-{index}")))
                    .debug_selector(move || format!("remove-{index}"))
                    .role(Role::Button)
                    .aria_label(format!("Remove {name}"))
                    .tab_index(0)
                    .p(px(2.))
                    .rounded_sm()
                    .cursor_pointer()
                    .hover(|s| s.bg(theme::ink().opacity(0.18)))
                    .focus_visible(|s| s.bg(theme::ink().opacity(0.3)))
                    .tooltip(tip("Remove this channel. You can add it back."))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        let source = source.clone();
                        app.edit_mixer(cx, |m| m.channels.retain(|c| c.source != source))
                    }))
                    .child(icon("x", 14., theme::ink())),
            )
        });

    let mut keys = div().flex().flex_wrap().gap_1().child(
        button(
            format!("mute-{index}"),
            None,
            if muted { "Muted" } else { "Mute" },
            if muted { Look::Lit(theme::red()) } else { Look::Quiet },
            cx,
            move |app, _, cx| {
                app.edit_mixer(cx, |m| {
                    if let Some(c) = m.channels.get_mut(index) {
                        c.muted = !c.muted;
                    }
                })
            },
        )
        .flex_1()
        .px(px(4.))
        .tooltip(tip("Mute this channel in every mix")),
    );
    keys = keys.child(
        button(
            format!("listen-{index}"),
            None,
            "Listen",
            if listen { Look::Lit(theme::amber()) } else { Look::Quiet },
            cx,
            move |app, _, cx| {
                app.edit_mixer(cx, |m| {
                    if let Some(c) = m.channels.get_mut(index) {
                        c.listen = !c.listen;
                    }
                })
            },
        )
        .flex_1()
        .px(px(4.))
        .tooltip(tip("Listen to only this channel in your own speakers and headphones")),
    );
    if mix != Mix::Stream && included {
        let linked = matches!(send, Send::Linked(_));
        keys = keys.child(
            button(
                format!("link-{index}"),
                Some(if linked { "link" } else { "unlink" }),
                if linked { "Follows Stream" } else { "Own level" },
                if linked { Look::Lit(colour) } else { Look::Quiet },
                cx,
                move |app, _, cx| {
                    let level = app.fader(index).unwrap_or(0.0);
                    app.edit_mixer(cx, |m| {
                        if let Some(c) = m.channels.get_mut(index) {
                            let to = if linked { Send::Unlinked(level) } else { Send::Linked(0.0) };
                            c.sends.insert(mix, to);
                        }
                    })
                },
            )
            .w_full()
            .px(px(4.))
            .tooltip(tip(if linked {
                "Linked to the Stream fader. Click to give it its own level here."
            } else {
                "Has its own level here. Click to follow the Stream fader again."
            })),
        );
    }

    let playing: Vec<_> = match &source {
        Source::Virtual(v) => app
            .state
            .apps
            .iter()
            .filter(|a| a.to == Some(*v))
            .map(|a| a.name.clone())
            .collect(),
        _ => Vec::new(),
    };
    let caption = if playing.is_empty() { what.to_owned() } else { playing.join(", ") };

    let body = div()
        .flex()
        .flex_col()
        .gap_2()
        .p_3()
        .child(
            div()
                .h(px(34.))
                .text_size(px(13.))
                .line_height(px(17.))
                .overflow_hidden()
                .text_color(if playing.is_empty() { theme::dim() } else { theme::text() })
                .child(caption),
        )
        .child(
            div()
                .flex()
                .justify_center()
                .gap_2()
                .child(fader(Control::Fader(index), value, colour, cx))
                .child(led_column(peaks, FADER_HEIGHT)),
        )
        .child(
            div()
                .text_center()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(if included { theme::text() } else { theme::dim() })
                .child(value.map_or("Left out".into(), |v| format(&FADER, v))),
        )
        .child(keys)
        .when(mix != Mix::Stream, |s| {
            s.child(
                button(
                    format!("send-{index}"),
                    Some(if included { "check" } else { "plus" }),
                    if included { "In this mix" } else { "Add to mix" },
                    Look::Quiet,
                    cx,
                    move |app, _, cx| {
                        app.edit_mixer(cx, |m| {
                            if let Some(c) = m.channels.get_mut(index) {
                                let to = if included { Send::Off } else { Send::Linked(0.0) };
                                c.sends.insert(mix, to);
                            }
                        })
                    },
                )
                .tooltip(tip(if included {
                    "Click to leave this channel out of this mix"
                } else {
                    "Click to put this channel into this mix"
                })),
            )
        });
    div()
        .flex_1()
        .flex()
        .flex_col()
        .min_w(px(138.))
        .max_w(px(210.))
        .rounded_lg()
        .bg(theme::panel())
        .child(head)
        .child(body)
}

fn add_channel(app: &MicApp, cx: &mut Context<MicApp>) -> Option<Div> {
    let mics = app.mixer.channels.iter().filter(|c| c.source.is_mic()).count();
    let mut found: Vec<(Source, SharedString)> = Virtual::ALL
        .into_iter()
        .map(|v| (Source::Virtual(v), virtual_name(v).into()))
        .collect();
    found.push((Source::Pads, "Pads".into()));
    if mics < MAX_MICS {
        found.extend(
            app.state
                .devices
                .inputs
                .iter()
                .map(|d| (Source::Mic(d.name.clone()), format!("Mic: {}", d.description).into())),
        );
    }
    found.retain(|(source, _)| app.mixer.channel(source).is_none());
    if found.is_empty() {
        return None;
    }
    let items = found.iter().map(|(_, label)| (label.clone(), false)).collect();
    let sources: Vec<Source> = found.into_iter().map(|(source, _)| source).collect();
    Some(
        div()
            .flex_1()
            .min_w(px(138.))
            .max_w(px(210.))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_3()
            .p_3()
            .rounded_lg()
            .border_1()
            .border_dashed()
            .border_color(theme::line())
            .child(icon("plus", 26., theme::dim()))
            .child(note("Another mic, or a separate fader for a kind of program.").text_center().text_size(px(13.)))
            .child(menu(app, "add-channel", "Add channel", items, cx, move |app, i, cx| {
                let source = sources[i].clone();
                app.edit_mixer(cx, |m| m.channels.push(Channel::new(source)));
            })),
    )
}

/// The programs making sound now, each with the channel it plays into.
fn programs(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    let mut channels: Vec<(Option<Virtual>, SharedString)> = vec![(None, "Not in the mixer".into())];
    channels.extend(app.mixer.channels.iter().filter_map(|c| match c.source {
        Source::Virtual(v) => Some((Some(v), channel_name(app, c))),
        _ => None,
    }));
    let mut list = div().flex().flex_col().gap_2();
    for stream in &app.state.apps {
        let id = stream.id;
        let quiet = stream.media.is_empty() || stream.media == stream.name;
        list = list.child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_3()
                .child(icon("volume-2", 18., theme::amber()))
                .child(
                    div()
                        .w(px(230.))
                        .min_w_0()
                        .child(div().font_weight(FontWeight::SEMIBOLD).truncate().child(stream.name.clone()))
                        .when(!quiet, |s| {
                            s.child(
                                div()
                                    .text_size(px(13.))
                                    .text_color(theme::dim())
                                    .truncate()
                                    .child(stream.media.clone()),
                            )
                        }),
                )
                .child(choices(
                    format!("program-{id}"),
                    channels.clone(),
                    &stream.to,
                    theme::amber(),
                    cx,
                    move |app, to, cx| {
                        if let Some(stream) = app.state.apps.iter_mut().find(|a| a.id == id) {
                            stream.to = to;
                        }
                        app.send(Request::RouteApp { id, to });
                        cx.notify();
                    },
                )),
        );
    }
    panel()
        .child(title("Programs playing sound now", 22.))
        .child(note(
            "Put a program on a channel to give it its own fader. \"Not in the mixer\" sends it \
             straight to your speakers, where streams, calls and recordings do not pick it up.",
        ))
        .child(if app.state.apps.is_empty() {
            div()
                .py_2()
                .text_color(theme::text())
                .child("Nothing is playing. Start some music or a video and it shows up here.")
        } else {
            list
        })
}

fn options(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    let sure = app.confirm == Some(Confirm::ResetMixer);
    let mut row = div().flex().flex_wrap().items_center().gap_5().child(
        toggle(
            "low-latency",
            "Lowest delay",
            app.mixer.ultra_low_latency,
            on_rack(theme::live()),
            cx,
            |app, cx| app.edit_mixer(cx, |m| m.ultra_low_latency = !m.ultra_low_latency),
        )
        .tooltip(tip(
            "Makes the mixer react faster and use more processor. Turn it off if you hear crackling.",
        )),
    );
    row = if sure {
        row.child("Put every fader and channel back?")
            .child(button("reset-yes", None, "Yes, reset", Look::Lit(theme::red()), cx, |app, _, cx| {
                app.confirm = None;
                app.active_mix = Mix::Stream;
                app.sound_of = Source::Xdm100;
                app.edit_mixer(cx, |m| *m = Mixer::default());
            }))
            .child(button("reset-no", None, "Keep it", Look::Quiet, cx, |app, _, cx| {
                app.confirm = None;
                cx.notify();
            }))
    } else {
        row.child(button("reset-mixer", Some("refresh-cw"), "Reset the mixer", Look::Quiet, cx, |app, _, cx| {
            app.confirm = Some(Confirm::ResetMixer);
            cx.notify();
        }))
    };
    row
}
