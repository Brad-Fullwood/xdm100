//! Sliders, switches and buttons, drawn with GPUI's own elements. GPUI has no controls of its own, and
//! `gpui-component` brings a Markdown parser, a text editor and an image renderer for these three.
//! Each is an element built from the app's current values.
use crate::{app::MicApp, theme};
use gpui::{
    AnyElement, Bounds, Context, DragMoveEvent, Empty, Hsla, KeyDownEvent, MouseButton,
    MouseDownEvent, Pixels, Role, SharedString, Stateful, Toggled, canvas, div, fill, point,
    prelude::*, px, size,
};
use xdm100_core::{
    gain,
    settings::{MONITOR_LEVEL, Param, Spec},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Slider {
    Gain,
    MonitorLevel,
    Param(Param),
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
        }
    }

    fn key(self) -> usize {
        match self {
            Self::Gain => 0,
            Self::MonitorLevel => 1,
            Self::Param(param) => 2 + param as usize,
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
        unit => format!("{value:.digits$} {unit}"),
    }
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
    let position = value.map_or(0.0, |v| spec.position(v)) as f32;
    let bounds = app.tracks.clone();
    let colour = if active { theme::live() } else { theme::dim() };
    let from_x = move |bounds: Bounds<Pixels>, x: Pixels| {
        // The handle's centre travels between the two ends less its own radius.
        (x - bounds.left() - RADIUS) / (bounds.size.width - RADIUS * 2.0)
    };
    let shown = value.map_or("".into(), |v| format(&spec, v));
    let track = div()
        .id(("slider", which.key()))
        .role(Role::Slider)
        .aria_label(spec.label)
        .aria_value(shown.clone())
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
        );
    div()
        .flex()
        .items_center()
        .gap_3()
        .child(div().w(px(84.)).text_color(theme::dim()).child(spec.label))
        .child(track)
        .child(div().w(px(66.)).text_right().child(shown))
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
    let x = area.left() + RADIUS + (area.size.width - RADIUS * 2.0) * position;
    window.paint_quad(fill(line(area.left(), area.right()), theme::track()).corner_radii(px(2.)));
    if handle {
        window.paint_quad(fill(line(area.left(), x), colour).corner_radii(px(2.)));
        let knob = Bounds::centered_at(point(x, middle), size(RADIUS * 2.0, RADIUS * 2.0));
        window.paint_quad(fill(knob, theme::text()).corner_radii(RADIUS));
    }
}

pub fn switch(
    id: &'static str,
    label: &'static str,
    on: bool,
    cx: &mut Context<MicApp>,
    toggle: impl Fn(&mut MicApp, &mut Context<MicApp>) + 'static,
) -> Stateful<gpui::Div> {
    div()
        .id(id)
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
) -> Stateful<gpui::Div> {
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
        .bg(if chosen {
            theme::live()
        } else {
            theme::track()
        })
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
pub fn meter(label: &'static str, level_db: f32, held_db: f32) -> gpui::Div {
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
