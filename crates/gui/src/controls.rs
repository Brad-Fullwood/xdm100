//! Reusable GPUI controls: sliders, switches, buttons, meters, panels, and inline text inputs.
use crate::{app::MicApp, theme};
use gpui::{
    AnyElement, Bounds, Context, Div, DragMoveEvent, Empty, Hsla, KeyDownEvent, MouseButton,
    MouseDownEvent, Pixels, Role, SharedString, Stateful, Toggled, canvas, div, fill, point,
    prelude::*, px, size,
};
use xdm100_core::{
    gain,
    mixer::{FADER, Mix},
    settings::{MONITOR_LEVEL, Param, Spec},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Slider {
    Gain,
    MonitorLevel,
    Param(Param),
    ChannelLevel(usize),
    ChannelGain(usize),
    ChannelSendOffset(usize),
    ChannelSendLevel(usize),
    MixOutputLevel(Mix),
    VoiceReverbMix,
    VoiceReverbLowCut,
    VoiceReverbHighCut,
    VoiceEchoMix,
    VoiceEchoDelay,
    VoiceEchoDecay,
    VoiceEchoLowCut,
    VoiceEchoHighCut,
    VoiceRobotMix,
    VoiceMegaphoneMix,
    VoiceMegaphoneDrive,
    VoicePitch,
    PadSampleGain,
    PadFadeIn,
    PadFadeOut,
    PadMixerFadeIn,
    PadMixerFadeOut,
    PadDuckDepth,
}

impl Slider {
    pub fn spec(self) -> Spec {
        match self {
            Self::Gain => Spec {
                label: "Input gain",
                unit: "dB",
                min: 0.0,
                max: gain::MAX_DB as f64,
                default: gain::MAX_DB as f64,
                log: false,
            },
            Self::MonitorLevel => MONITOR_LEVEL,
            Self::Param(param) => param.spec(),
            Self::ChannelLevel(_) => FADER,
            Self::ChannelGain(_) => Spec {
                label: "Trim",
                unit: "dB",
                min: -24.0,
                max: 60.0,
                default: 0.0,
                log: false,
            },
            Self::ChannelSendOffset(_) => Spec {
                label: "Offset",
                unit: "dB",
                min: -72.0,
                max: 72.0,
                default: 0.0,
                log: false,
            },
            Self::ChannelSendLevel(_) => Spec {
                label: "Send",
                unit: "dB",
                min: FADER.min,
                max: FADER.max,
                default: 0.0,
                log: false,
            },
            Self::MixOutputLevel(_) => Spec {
                label: "Master",
                unit: "dB",
                min: FADER.min,
                max: FADER.max,
                default: 0.0,
                log: false,
            },
            Self::VoiceReverbMix | Self::VoiceEchoMix => Spec {
                label: "Mix",
                unit: "%",
                min: 0.0,
                max: 100.0,
                default: 35.0,
                log: false,
            },
            Self::VoiceReverbLowCut | Self::VoiceEchoLowCut => Spec {
                label: "Low cut",
                unit: "Hz",
                min: 20.0,
                max: 2000.0,
                default: 120.0,
                log: true,
            },
            Self::VoiceReverbHighCut | Self::VoiceEchoHighCut => Spec {
                label: "High cut",
                unit: "Hz",
                min: 1000.0,
                max: 20000.0,
                default: 8000.0,
                log: true,
            },
            Self::VoiceEchoDelay => Spec {
                label: "Delay",
                unit: "ms",
                min: 20.0,
                max: 1000.0,
                default: 300.0,
                log: false,
            },
            Self::VoiceEchoDecay => Spec {
                label: "Decay",
                unit: "%",
                min: 0.0,
                max: 95.0,
                default: 40.0,
                log: false,
            },
            Self::VoiceRobotMix | Self::VoiceMegaphoneMix => Spec {
                label: "Mix",
                unit: "%",
                min: 0.0,
                max: 100.0,
                default: 100.0,
                log: false,
            },
            Self::VoiceMegaphoneDrive => Spec {
                label: "Drive",
                unit: "%",
                min: 0.0,
                max: 100.0,
                default: 60.0,
                log: false,
            },
            Self::VoicePitch => Spec {
                label: "Pitch",
                unit: "st",
                min: -12.0,
                max: 12.0,
                default: 0.0,
                log: false,
            },
            Self::PadSampleGain => Spec {
                label: "Gain",
                unit: "dB",
                min: -36.0,
                max: 12.0,
                default: 0.0,
                log: false,
            },
            Self::PadFadeIn | Self::PadMixerFadeIn => Spec {
                label: "Fade in",
                unit: "s",
                min: 0.0,
                max: 10.0,
                default: 0.0,
                log: false,
            },
            Self::PadFadeOut | Self::PadMixerFadeOut => Spec {
                label: "Fade out",
                unit: "s",
                min: 0.0,
                max: 10.0,
                default: 0.0,
                log: false,
            },
            Self::PadDuckDepth => Spec {
                label: "Duck depth",
                unit: "dB",
                min: -40.0,
                max: -3.0,
                default: -18.0,
                log: false,
            },
        }
    }

    pub fn key(self) -> usize {
        match self {
            Self::Gain => 0,
            Self::MonitorLevel => 1,
            Self::Param(param) => 10 + param as usize,
            Self::ChannelLevel(i) => 100 + i,
            Self::ChannelGain(i) => 200 + i,
            Self::ChannelSendOffset(i) => 300 + i,
            Self::ChannelSendLevel(i) => 400 + i,
            Self::MixOutputLevel(m) => 500 + m as usize,
            Self::VoiceReverbMix => 600,
            Self::VoiceReverbLowCut => 601,
            Self::VoiceReverbHighCut => 602,
            Self::VoiceEchoMix => 603,
            Self::VoiceEchoDelay => 604,
            Self::VoiceEchoDecay => 605,
            Self::VoiceEchoLowCut => 606,
            Self::VoiceEchoHighCut => 607,
            Self::VoiceRobotMix => 608,
            Self::VoiceMegaphoneMix => 609,
            Self::VoiceMegaphoneDrive => 610,
            Self::VoicePitch => 611,
            Self::PadSampleGain => 700,
            Self::PadFadeIn => 701,
            Self::PadFadeOut => 702,
            Self::PadMixerFadeIn => 703,
            Self::PadMixerFadeOut => 704,
            Self::PadDuckDepth => 705,
        }
    }
}

struct Dragged(Slider);

pub fn format(spec: &Spec, value: f64) -> String {
    let digits = if value.abs() < 10.0 && spec.max - spec.min < 100.0 {
        1
    } else {
        0
    };
    match spec.unit {
        "Hz" if value >= 1000.0 => format!("{:.2} kHz", value / 1000.0),
        ":1" => format!("{value:.1}:1"),
        "%" => format!("{value:.0}%"),
        "s" => format!("{value:.1} s"),
        "st" => format!("{value:+.1} st"),
        "dB" if spec.min == FADER.min && value <= FADER.min + 0.05 => "-inf".into(),
        unit => format!("{value:.digits$} {unit}"),
    }
}

fn slider_track(
    app: &MicApp,
    which: Slider,
    value: Option<f64>,
    colour: Hsla,
    cx: &mut Context<MicApp>,
) -> Stateful<Div> {
    let spec = which.spec();
    let position = value.map_or(0.0, |v| spec.position(v)) as f32;
    let bounds = app.tracks.clone();
    let from_x = move |bounds: Bounds<Pixels>, x: Pixels| {
        (x - bounds.left() - RADIUS) / (bounds.size.width - RADIUS * 2.0)
    };
    let shown = value.map_or("".into(), |v| format(&spec, v));
    div()
        .id(("slider", which.key()))
        .role(Role::Slider)
        .aria_label(spec.label)
        .aria_value(shown)
        .tab_index(0)
        .flex_1()
        .h(px(22.))
        .rounded_sm()
        .cursor_pointer()
        .focus_visible(|s| s.bg(theme::track()))
        .on_mouse_down(MouseButton::Left, {
            let bounds = bounds.clone();
            cx.listener(move |app, event: &MouseDownEvent, _, cx| {
                if event.click_count == 2 {
                    app.slide_to(which, spec.position(spec.default) as f32, cx);
                } else if let Some(&bounds) = bounds.borrow().get(&which) {
                    app.slide_to(which, from_x(bounds, event.position.x), cx);
                }
            })
        })
        .on_drag(Dragged(which), |_, _, _, cx| cx.new(|_| Empty))
        .on_drag_move(
            cx.listener(move |app, event: &DragMoveEvent<Dragged>, _, cx| {
                if event.drag(cx).0 == which {
                    app.slide_to(which, from_x(event.bounds, event.event.position.x), cx);
                }
            }),
        )
        .on_key_down(cx.listener(move |app, event: &KeyDownEvent, _, cx| {
            let to = match event.keystroke.key.as_str() {
                "left" | "down" => position - 0.01,
                "right" | "up" => position + 0.01,
                "home" => 0.0,
                "end" => 1.0,
                _ => return,
            };
            cx.stop_propagation();
            app.slide_to(which, to, cx);
        }))
        .child(
            canvas(
                move |area, _, _| {
                    bounds.borrow_mut().insert(which, area);
                },
                move |area, (), window, _| {
                    paint_track(area, position, value.is_some(), colour, window)
                },
            )
            .size_full(),
        )
}

/// Label, track and value on one line. `value` is `None` when there is nothing to show yet.
pub fn slider(
    app: &MicApp,
    which: Slider,
    value: Option<f64>,
    active: bool,
    cx: &mut Context<MicApp>,
) -> AnyElement {
    let spec = which.spec();
    let colour = if active { theme::live() } else { theme::dim() };
    let shown = value.map_or("".into(), |v| format(&spec, v));
    div()
        .flex()
        .items_center()
        .gap_3()
        .child(div().w(px(84.)).text_color(theme::dim()).child(spec.label))
        .child(slider_track(app, which, value, colour, cx))
        .child(div().w(px(66.)).text_right().child(shown))
        .into_any_element()
}

/// Compact slider with custom accent colour, short label, and readout for mixer strips.
pub fn compact_slider(
    app: &MicApp,
    which: Slider,
    label: &'static str,
    value: f64,
    colour: Hsla,
    cx: &mut Context<MicApp>,
) -> AnyElement {
    let spec = which.spec();
    let shown = format(&spec, value);
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(div().w(px(48.)).text_xs().text_color(theme::dim()).child(label))
        .child(slider_track(app, which, Some(value), colour, cx))
        .child(div().w(px(52.)).text_xs().text_right().child(shown))
        .into_any_element()
}

const RADIUS: Pixels = px(7.);

fn paint_track(
    area: Bounds<Pixels>,
    position: f32,
    handle: bool,
    colour: Hsla,
    window: &mut gpui::Window,
) {
    let middle = area.center().y;
    let line = |from: Pixels, to: Pixels| {
        Bounds::new(point(from, middle - px(2.)), size(to - from, px(4.)))
    };
    let x = area.left() + RADIUS + (area.size.width - RADIUS * 2.0) * position.clamp(0.0, 1.0);
    window.paint_quad(fill(line(area.left(), area.right()), theme::track()).corner_radii(px(2.)));
    if handle {
        window.paint_quad(fill(line(area.left(), x), colour).corner_radii(px(2.)));
        let knob = Bounds::centered_at(point(x, middle), size(RADIUS * 2.0, RADIUS * 2.0));
        window.paint_quad(fill(knob, theme::text()).corner_radii(RADIUS));
    }
}

pub fn switch(
    id: impl Into<SharedString>,
    label: &'static str,
    on: bool,
    cx: &mut Context<MicApp>,
    toggle: impl Fn(&mut MicApp, &mut Context<MicApp>) + 'static,
) -> Stateful<Div> {
    let id = id.into();
    div()
        .id(id.clone())
        .debug_selector(|| id.into())
        .role(Role::Switch)
        .aria_label(label)
        .aria_toggled(if on { Toggled::True } else { Toggled::False })
        .tab_index(0)
        .w(px(38.))
        .h(px(22.))
        .p(px(3.))
        .rounded_full()
        .flex()
        .cursor_pointer()
        .bg(if on { theme::live() } else { theme::track() })
        .when(on, |s| s.justify_end())
        .focus_visible(|s| s.border_1().border_color(theme::text()))
        .child(div().size(px(16.)).rounded_full().bg(theme::text()))
        .on_click(cx.listener(move |app, _, _, cx| toggle(app, cx)))
}

pub fn button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    chosen: bool,
    cx: &mut Context<MicApp>,
    click: impl Fn(&mut MicApp, &mut gpui::Window, &mut Context<MicApp>) + 'static,
) -> Stateful<Div> {
    accent_button(id, label, chosen, theme::live(), cx, click)
}

pub fn accent_button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    chosen: bool,
    accent: Hsla,
    cx: &mut Context<MicApp>,
    click: impl Fn(&mut MicApp, &mut gpui::Window, &mut Context<MicApp>) + 'static,
) -> Stateful<Div> {
    let (id, label) = (id.into(), label.into());
    div()
        .id(id.clone())
        .debug_selector(|| id.into())
        .role(Role::Button)
        .aria_label(label.clone())
        .tab_index(0)
        .px_3()
        .py_1()
        .rounded_md()
        .cursor_pointer()
        .bg(if chosen { accent } else { theme::track() })
        .text_color(if chosen {
            theme::background()
        } else {
            theme::text()
        })
        .hover(|s| s.opacity(0.85))
        .focus_visible(|s| s.border_1().border_color(theme::text()))
        .child(label)
        .on_click(cx.listener(move |app, _, window, cx| click(app, window, cx)))
}

/// Peak from -60 to 0 dBFS, with a mark at the recent maximum.
pub fn meter(label: &'static str, level_db: f32, held_db: f32) -> Div {
    let at = |db: f32| ((db + 60.0) / 60.0).clamp(0.0, 1.0);
    let colour = if held_db > -3.0 {
        theme::muted()
    } else if held_db > -9.0 {
        theme::hot()
    } else {
        theme::live()
    };
    let bar = canvas(
        |_, _, _| (),
        move |area, (), window, _| {
            window.paint_quad(fill(area, theme::track()).corner_radii(px(3.)));
            let filled = Bounds::new(
                area.origin,
                size(area.size.width * at(level_db), area.size.height),
            );
            window.paint_quad(fill(filled, colour).corner_radii(px(3.)));
            if held_db > -60.0 {
                let x = area.left() + (area.size.width - px(2.)) * at(held_db);
                window.paint_quad(fill(
                    Bounds::new(point(x, area.top()), size(px(2.), area.size.height)),
                    theme::text(),
                ));
            }
        },
    )
    .h(px(8.))
    .flex_1();
    let shown = if held_db > -60.0 {
        format!("{held_db:.0} dB")
    } else {
        "".into()
    };
    div()
        .flex()
        .items_center()
        .gap_3()
        .child(div().w(px(84.)).text_color(theme::dim()).child(label))
        .child(bar)
        .child(div().w(px(66.)).text_right().child(shown))
}

/// Compact dual L/R horizontal level bar for mixer channels and submix masters.
pub fn stereo_meter(peaks: [f32; 2], accent: Hsla) -> Div {
    let bar = |peak: f32| {
        let db = 20.0 * peak.max(1e-6).log10();
        let pct = ((db + 60.0) / 60.0).clamp(0.0, 1.0);
        let colour = if db > -3.0 {
            theme::muted()
        } else if db > -9.0 {
            theme::hot()
        } else {
            accent
        };
        canvas(
            |_, _, _| (),
            move |area, (), window, _| {
                window.paint_quad(fill(area, theme::track()).corner_radii(px(2.)));
                let filled = Bounds::new(area.origin, size(area.size.width * pct, area.size.height));
                window.paint_quad(fill(filled, colour).corner_radii(px(2.)));
            },
        )
        .h(px(5.))
        .flex_1()
    };
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(bar(peaks[0]))
        .child(bar(peaks[1]))
}

pub fn panel() -> Div {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .p_4()
        .rounded_lg()
        .bg(theme::panel())
        .border_1()
        .border_color(theme::border())
}

pub fn heading(title: impl Into<SharedString>, purpose: impl Into<SharedString>) -> Div {
    div()
        .pb_1()
        .child(div().text_base().child(title.into()))
        .child(div().text_xs().text_color(theme::dim()).child(purpose.into()))
}

pub fn format_duration(secs: f64) -> String {
    let total = secs.max(0.0).round() as u64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{h:02}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}
