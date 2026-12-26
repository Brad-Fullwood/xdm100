//! The parts every page is built from: dials, faders, lamps, LED meters, switches, buttons and
//! menus.
use crate::{
    bar::Scrolls,
    app::MicApp,
    material,
    studio_view::Module,
    theme,
    voice::VoiceParam,
};
use gpui::{
    Anchor, AnyElement, AnyView, App, BorderStyle, Bounds, BoxShadow, ClickEvent, Context, Corners,
    CursorStyle, Div, DragMoveEvent, Empty, Hsla, KeyDownEvent, MouseButton, MouseDownEvent,
    PathBuilder, Pixels, Point, Render, Role, ScrollEvent, SharedString, Stateful, Svg, Toggled,
    Window, anchored, canvas, deferred, div, fill, linear_color_stop, linear_gradient, point,
    prelude::*, px, quad, size, svg,
};
use std::f32::consts::PI;
use xdm100_core::{
    gain,
    mixer::{FADER, Mix},
    settings::{MONITOR_LEVEL, Param, Spec},
    studio::{AMOUNT, BANDS, EQ_FREQ, EQ_GAIN, EQ_Q, Eq},
};

/// Everything with a dial or a fader.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Control {
    Gain,
    MonitorLevel,
    Param(Param),
    /// The dial of a studio sound module.
    Studio(Module),
    /// The same two on the Voice page, where they change only what is tried.
    Try(Module),
    TryBand(usize),
    /// A point of the equaliser.
    BandGain(usize),
    BandFreq(usize),
    BandWidth(usize),
    /// The mixer's voice effects.
    Voice(VoiceParam),
    /// The selected pad's voice effects.
    PadVoice(VoiceParam),
    Trim(usize),
    /// A channel's fader in the mix on screen.
    Fader(usize),
    MixLevel(Mix),
    PadGain,
    /// Include the pad number so a pending edit cannot trim a different sound.
    PadStart(u8),
    PadStop(u8),
    PadFadeIn,
    PadFadeOut,
    PadMixFadeIn,
    PadMixFadeOut,
    PadDuckDepth,
    ExportLoudness,
    ExportPeak,
}

impl Control {
    pub fn spec(self) -> Spec {
        let linear = |label, unit, min, max, default| Spec {
            label,
            unit,
            min,
            max,
            default,
            log: false,
        };
        match self {
            Self::Gain => linear(
                "Mic gain",
                "dB",
                0.0,
                gain::MAX_DB as f64,
                gain::MAX_DB as f64,
            ),
            Self::MonitorLevel => MONITOR_LEVEL,
            Self::Param(param) => param.spec(),
            Self::Studio(_) => AMOUNT,
            Self::Try(module) => Spec {
                label: match module {
                    Module::Clean => "De-noise",
                    Module::Deess => "De-esser",
                    Module::Steady => "Steady",
                },
                default: 0.0,
                ..AMOUNT
            },
            Self::TryBand(i) => Spec { label: BANDS[i].0, default: 0.0, ..EQ_GAIN },
            Self::BandGain(i) => Spec { default: Eq::default().bands[i].gain, ..EQ_GAIN },
            Self::BandFreq(i) => Spec { default: Eq::default().bands[i].freq, ..EQ_FREQ },
            Self::BandWidth(i) => Spec { label: "Focus", default: Eq::default().bands[i].q, ..EQ_Q },
            Self::Voice(param) | Self::PadVoice(param) => param.spec(),
            Self::Trim(_) => linear("Gain", "dB", -24.0, 60.0, 0.0),
            Self::Fader(_) => FADER,
            Self::MixLevel(_) => Spec {
                label: "Overall level",
                ..FADER
            },
            // The actual file length and the other end are checked by move_edge.
            Self::PadStart(_) => linear("Start", "s", 0.0, 86_400.0, 0.0),
            Self::PadStop(_) => linear("End", "s", 0.0, 86_400.0, 0.0),
            Self::PadGain => linear("Volume", "dB", -36.0, 12.0, 0.0),
            Self::PadFadeIn | Self::PadMixFadeIn => linear("Fade in", "s", 0.0, 10.0, 0.0),
            Self::PadFadeOut | Self::PadMixFadeOut => linear("Fade out", "s", 0.0, 10.0, 0.0),
            Self::PadDuckDepth => linear("Lower by", "dB", -40.0, -3.0, -18.0),
            Self::ExportLoudness => linear("Loudness", "LUFS", -36.0, -6.0, -14.0),
            Self::ExportPeak => linear("Peak limit", "dB", -6.0, -0.1, -1.0),
        }
    }

    /// What it does, for someone who has not used audio gear.
    pub fn about(self) -> &'static str {
        use Param::*;
        match self {
            Self::Gain => {
                "How sensitive the mic is. Too low and you are quiet, too high and loud speech \
                 distorts. Gain assist sets it for you."
            }
            Self::MonitorLevel => "How loud you hear yourself in headphones plugged into the mic.",
            Self::Param(param) => match param {
                GateThreshold => "Anything quieter than this counts as background noise.",
                GateRange => "How much the background noise is turned down.",
                GateAttack => "How quickly the gate opens when you start talking.",
                GateHold => "How long it stays open after you stop, so word endings are kept.",
                GateRelease => "How gradually it closes again.",
                GateHysteresis => {
                    "Stops the gate flickering when your voice is close to the threshold."
                }
                CompressorThreshold => "Speech louder than this gets turned down.",
                CompressorRatio => "How firmly loud speech is turned down. 2:1 is gentle.",
                CompressorAttack => "How quickly it reacts to a loud word.",
                CompressorRelease => "How quickly it lets go again.",
                CompressorGain => "Raises everything afterwards to make up the lost loudness.",
                ExciterMix => "How much sparkle is added.",
                ExciterTune => "The pitch the sparkle starts from. Higher is airier.",
                BigBottomDrive => "How much warmth is added.",
                BigBottomTune => "The pitch of the warmth. Lower is deeper.",
            },
            Self::TryBand(i) => BANDS[i].1,
            Self::Studio(Module::Clean) | Self::Try(Module::Clean) => {
                "How much of the noise goes. At 100% a very noisy room can make your voice sound \
                 thin, so use what you need."
            }
            Self::Studio(Module::Deess) | Self::Try(Module::Deess) => "How much a sharp S is turned down.",
            Self::Studio(Module::Steady) | Self::Try(Module::Steady) => {
                "How closely your loudness is held. Lower keeps more of the difference between \
                 quiet and loud."
            }
            Self::BandGain(_) => "More or less of this part of your voice.",
            Self::BandFreq(_) => "Which part of your voice this point changes. Higher is brighter.",
            Self::BandWidth(_) => "How narrow the change is. Higher touches fewer notes around it.",
            Self::Voice(param) | Self::PadVoice(param) => param.about(),
            Self::Trim(_) => "Makes this mic louder or quieter before its fader.",
            Self::Fader(_) => "How loud this is in the mix shown above. 0 dB leaves it as it is.",
            Self::MixLevel(_) => "Turns this whole mix up or down.",
            Self::PadStart(_) => "Where to start playing, in seconds.",
            Self::PadStop(_) => "Where to stop playing, in seconds.",
            Self::PadGain => "How loud the sound plays.",
            Self::PadFadeIn => "Brings the sound in gradually.",
            Self::PadFadeOut => "Fades the sound away when it stops.",
            Self::PadMixFadeIn => "How long the mix takes to come back.",
            Self::PadMixFadeOut => "How long the mix takes to fade away.",
            Self::PadDuckDepth => "How far everything else drops while you talk.",
            Self::ExportLoudness => "Average loudness of the exported file. Closer to 0 is louder.",
            Self::ExportPeak => "The highest peak allowed, so players do not distort.",
        }
    }
}

/// The control being dragged, and where it has got to.
pub struct Grab {
    control: Control,
    y: Pixels,
    position: f32,
}

struct Dragged(Control);

pub fn format(spec: &Spec, value: f64) -> String {
    match spec.unit {
        "Hz" if value >= 1000.0 => format!("{:.1} kHz", value / 1000.0),
        "Hz" => format!("{value:.0} Hz"),
        "" => format!("{value:.1}"),
        ":1" => format!("{value:.1}:1"),
        "%" => format!("{value:.0}%"),
        "s" if spec.max > 60.0 => format!("{value:.2} s"),
        "s" => format!("{value:.1} s"),
        "st" if value.abs() < 0.05 => "No change".into(),
        "st" => format!("{value:+.1}"),
        "ms" if value < 10.0 => format!("{value:.1} ms"),
        "ms" => format!("{value:.0} ms"),
        "dB" if spec.min == FADER.min && spec.max == FADER.max && value <= FADER.min + 0.05 => {
            "Silent".into()
        }
        // Rounding must not print "-0.0".
        unit => format!("{:.1} {unit}", (value * 10.0).round() / 10.0 + 0.0),
    }
}

/// A number that was typed, with its unit or without. "3.5k" and "3.5 kHz" are 3500 Hz.
pub fn read(spec: &Spec, text: &str) -> Option<f64> {
    let text = text.trim().to_lowercase().replace(',', ".").replace('\u{2212}', "-");
    let end = text.find(|c: char| !(c.is_ascii_digit() || "+-.".contains(c))).unwrap_or(text.len());
    let value: f64 = text[..end].parse().ok()?;
    let unit = text[end..].trim_start();
    let value = if spec.unit == "Hz" && unit.starts_with('k') { value * 1000.0 } else { value };
    value.is_finite().then_some(value)
}

/// Colours for a control: on paint, or on the dark rack.
#[derive(Clone, Copy)]
pub struct Skin {
    pub text: Hsla,
    pub accent: Hsla,
    /// The light ring of a dial.
    pub light: Hsla,
    /// Off for a module that is switched off: its dials still show where they stand.
    pub lit: bool,
}

impl Skin {
    pub fn lit(self, lit: bool) -> Self {
        Self { lit, ..self }
    }
}

pub fn on_plate() -> Skin {
    Skin {
        text: theme::ink(),
        accent: theme::ink(),
        light: theme::glow(),
        lit: true,
    }
}

pub fn on_rack(accent: Hsla) -> Skin {
    Skin {
        text: theme::text(),
        accent,
        light: accent,
        lit: true,
    }
}

/// Dragging up and down, the wheel, arrow keys and a double click to reset. `travel` is how many
/// pixels cover the whole range.
fn adjustable(
    control: Control,
    value: Option<f64>,
    travel: f32,
    cx: &mut Context<MicApp>,
) -> Stateful<Div> {
    let spec = control.spec();
    let base = div()
        .id(("control", hash(control)))
        .debug_selector(move || format!("{control:?}"))
        .role(Role::Slider)
        .aria_label(spec.label)
        .aria_value(value.map_or(String::new(), |v| format(&spec, v)))
        .tooltip(tip_with(
            control.about(),
            "Drag up or down, Shift for fine steps, double-click to reset, click the number to type one",
        ));
    let Some(value) = value else { return base };
    let position = spec.position(value) as f32;
    base.tab_index(0)
        .cursor(CursorStyle::ResizeUpDown)
        .rounded_md()
        .focus_visible(|s| s.bg(theme::text().opacity(0.16)))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |app, event: &MouseDownEvent, _, cx| {
                app.wheel = Some(control);
                app.grab = (event.click_count < 2).then_some(Grab {
                    control,
                    y: event.position.y,
                    position,
                });
                if event.click_count == 2 {
                    app.turn_to(control, spec.position(spec.default) as f32, cx);
                }
            }),
        )
        .on_drag(Dragged(control), |_, _, _, cx| cx.new(|_| Empty))
        .on_drag_move(
            cx.listener(move |app, event: &DragMoveEvent<Dragged>, _, cx| {
                if event.drag(cx).0 != control {
                    return;
                }
                let Some(grab) = app.grab.as_mut().filter(|g| g.control == control) else {
                    return;
                };
                let fine = if event.event.modifiers.shift { 8.0 } else { 1.0 };
                let moved = f32::from(grab.y - event.event.position.y) / travel / fine;
                grab.y = event.event.position.y;
                grab.position = (grab.position + moved).clamp(0.0, 1.0);
                let to = grab.position;
                app.turn_to(control, to, cx);
            }),
        )
        // The wheel scrolls the page unless this control was the last one touched.
        .on_hover(cx.listener(move |app, inside: &bool, _, _| {
            if !inside && app.wheel == Some(control) {
                app.wheel = None;
            }
        }))
        .on_scroll(cx.listener(move |app, event: &ScrollEvent, _, cx| {
            if app.wheel == Some(control) {
                let up = f32::from(event.delta.pixel_delta(px(20.)).y);
                app.turn_to(control, position + up / 1500.0, cx);
                cx.stop_propagation();
            }
        }))
        .on_key_down(cx.listener(move |app, event: &KeyDownEvent, _, cx| {
            let step = if event.keystroke.modifiers.shift { 0.002 } else { 0.02 };
            let to = match event.keystroke.key.as_str() {
                "left" | "down" => position - step,
                "right" | "up" => position + step,
                "home" => 0.0,
                "end" => 1.0,
                _ => return,
            };
            cx.stop_propagation();
            app.turn_to(control, to, cx);
        }))
}

fn hash(control: Control) -> usize {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    control.hash(&mut hasher);
    hasher.finish() as usize
}

/// The angle of a dial position, clockwise from 3 o'clock.
fn angle(position: f32) -> f32 {
    (135.0 + 270.0 * position) * PI / 180.0
}

fn around(centre: Point<Pixels>, radius: f32, angle: f32) -> Point<Pixels> {
    point(
        centre.x + px(radius * angle.cos()),
        centre.y + px(radius * angle.sin()),
    )
}

fn line(from: Point<Pixels>, to: Point<Pixels>, width: f32, colour: Hsla, window: &mut Window) {
    let mut path = PathBuilder::stroke(px(width));
    path.move_to(from);
    path.line_to(to);
    if let Ok(path) = path.build() {
        window.paint_path(path, colour);
    }
}

fn disc(centre: Point<Pixels>, radius: f32) -> Bounds<Pixels> {
    Bounds::new(
        point(centre.x - px(radius), centre.y - px(radius)),
        size(px(radius * 2.0), px(radius * 2.0)),
    )
}

/// Lights around the knob of a dial.
const LIGHTS: usize = 31;

/// `from` is where the lit arc starts: the left end, or the middle for a dial that goes both ways.
fn paint_dial(area: Bounds<Pixels>, position: f32, from: f32, skin: Skin, window: &mut Window) {
    let centre = area.center();
    let outer = f32::from(area.size.width) / 2.0;
    // A black collar carries the lights.
    window.paint_quad(quad(
        disc(centre, outer),
        px(outer),
        linear_gradient(
            180.,
            linear_color_stop(theme::well(), 0.),
            linear_color_stop(theme::mix(theme::knob(), theme::text(), 0.10), 1.),
        ),
        px(1.),
        theme::ink(),
        BorderStyle::Solid,
    ));
    let width = (outer * 0.13).clamp(3.2, 6.0);
    let ring = outer - width * 0.5 - 2.0;
    let count = if outer < 28.0 { LIGHTS / 2 + 1 } else { LIGHTS };
    let (low, high) = (from.min(position), from.max(position));
    let step = 1.0 / (count - 1) as f32;
    let strength = if skin.lit { 1.0 } else { 0.38 };
    for i in 0..count {
        let at = i as f32 * step;
        // The light at the edge fades in, so a slow turn moves smoothly.
        let on = ((high - at) / step + 1.0).clamp(0.0, 1.0) * ((at - low) / step + 1.0).clamp(0.0, 1.0);
        let turn = angle(at);
        let (inside, outside) = (around(centre, ring - width / 2.0, turn), around(centre, ring + width / 2.0, turn));
        let thick = (outer * 0.052).clamp(1.5, 2.6);
        line(inside, outside, thick, theme::mix(theme::well(), skin.light, 0.16 + 0.84 * on * strength), window);
        if on > 0.0 && skin.lit {
            line(inside, outside, thick * 2.6, skin.light.opacity(0.20 * on), window);
        }
    }
    let body = outer - width - 5.0;
    material::knob(disc(centre, body * 1.5), window);
    let at = angle(position);
    line(
        around(centre, body * 0.34, at),
        around(centre, body * 0.90, at),
        (body * 0.13).max(2.2),
        theme::text(),
        window,
    );
}

/// The room that every name under a dial fits in.
pub const DIAL_WIDTH: f32 = 66.0;

/// A knob with its name and value under it. `value` is `None` when it has nothing to control.
pub fn dial(control: Control, value: Option<f64>, diameter: f32, skin: Skin, cx: &mut Context<MicApp>) -> AnyElement {
    dial_in(DIAL_WIDTH, control, value, diameter, skin, cx)
}

/// The same, at least this wide.
pub fn dial_in(
    wide: f32,
    control: Control,
    value: Option<f64>,
    diameter: f32,
    skin: Skin,
    cx: &mut Context<MicApp>,
) -> AnyElement {
    let spec = control.spec();
    // With nothing to control it rests at its default, dimmed.
    let position = spec.position(value.unwrap_or(spec.default)) as f32;
    // What goes both ways is lit from where it changes nothing.
    let from = if spec.min < 0.0 && spec.max > 0.0 { spec.position(0.0) as f32 } else { 0.0 };
    adjustable(control, value, 200.0, cx)
        .flex()
        .flex_col()
        .items_center()
        .w(px(if wide < DIAL_WIDTH { wide } else { (diameter + 20.0).max(wide) }))
        .py_1()
        .child(
            // Only the dial is dimmed: its words stay as easy to read as any others.
            canvas(|_, _, _| (), move |area, (), window, _| {
                paint_dial(area, position, from, skin, window)
            })
            .size(px(diameter))
            .when(value.is_none(), |s| s.opacity(0.85)),
        )
        .child(
            div()
                .font_family(theme::LABEL)
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_size(px(15.))
                .line_height(px(17.))
                .whitespace_nowrap()
                .text_color(skin.text)
                .child(spec.label),
        )
        .child(value_of(control, value, skin, cx))
        .into_any_element()
}

/// The same with its name and value beside it, for a low row.
pub fn dial_beside(control: Control, value: Option<f64>, diameter: f32, skin: Skin, cx: &mut Context<MicApp>) -> AnyElement {
    let spec = control.spec();
    let position = spec.position(value.unwrap_or(spec.default)) as f32;
    adjustable(control, value, 200.0, cx)
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .pr_1()
        .child(canvas(|_, _, _| (), move |area, (), window, _| paint_dial(area, position, 0.0, skin, window)).size(px(diameter)).when(value.is_none(), |s| s.opacity(0.85)))
        .child(
            div()
                .w(px(58.))
                .child(
                    div()
                        .font_family(theme::LABEL)
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_size(px(15.))
                        .line_height(px(17.))
                        .whitespace_nowrap()
                        .text_color(skin.text)
                        .child(spec.label),
                )
                .child(div().flex().child(value_of(control, value, skin, cx))),
        )
        .into_any_element()
}

fn dial_text(control: Control, value: Option<f64>) -> String {
    let spec = control.spec();
    match (value, control) {
        (Some(v), _) => format(&spec, v),
        // A failed PipeWire read tells us nothing about whether the mic is live.
        (None, Control::Gain) => "Unknown".into(),
        // An effect that is off starts from here.
        (None, Control::Voice(_) | Control::PadVoice(_)) => format(&spec, spec.default),
        _ => "off".into(),
    }
}

/// The number of a dial. A click on it lets one be typed.
fn value_of(control: Control, value: Option<f64>, skin: Skin, cx: &mut Context<MicApp>) -> Stateful<Div> {
    div()
        .id("value")
        .debug_selector(move || format!("{control:?}-value"))
        .px_1()
        .rounded_sm()
        .text_size(px(14.))
        .font_weight(gpui::FontWeight::MEDIUM)
        .line_height(px(16.))
        .whitespace_nowrap()
        .text_color(skin.text)
        .when_some(value, |s, value| {
            s.cursor_text()
                .hover(|s| s.bg(skin.text.opacity(0.16)))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |app, event: &gpui::ClickEvent, window, cx| {
                    app.type_value(control, value, event.position(), window, cx);
                }))
        })
        .child(dial_text(control, value))
}

const CAP: f32 = 26.0;

/// The marks of a fader, in dB.
const FADER_MARKS: [f64; 9] = [12.0, 6.0, 0.0, -6.0, -12.0, -24.0, -36.0, -48.0, -60.0];

/// The numbers beside a fader this high.
pub fn fader_scale(height: f32) -> Div {
    let place = |db: f64| CAP / 2.0 + (height - CAP) * (1.0 - FADER.position(db) as f32);
    // A low one has no room for all of them.
    let shown = FADER_MARKS.into_iter().filter(move |db| height > 240.0 || [12.0, 0.0, -12.0, -24.0, -36.0, -60.0].contains(db));
    div().relative().flex_none().w(px(24.)).h(px(height)).children(shown.map(|db| {
        div()
            .absolute()
            .right_0()
            .top(px(place(db) - 7.0))
            .text_size(px(12.))
            .line_height(px(14.))
            .text_color(if db == 0.0 { theme::text() } else { theme::dim() })
            .child(if db > 0.0 { format!("+{db}") } else { db.to_string() })
    }))
}

/// A vertical fader with a scale mark at 0 dB.
pub fn fader(
    control: Control,
    value: Option<f64>,
    colour: Hsla,
    height: f32,
    cx: &mut Context<MicApp>,
) -> Stateful<Div> {
    let spec = control.spec();
    let position = value.map(|v| spec.position(v) as f32);
    adjustable(control, value, height - CAP, cx).child(
        canvas(|_, _, _| (), move |area, (), window, _| {
            let travel = area.size.height - px(CAP);
            let y = |p: f32| area.top() + px(CAP / 2.) + travel * (1.0 - p);
            let x = area.center().x;
            for db in FADER_MARKS {
                let at = y(spec.position(db) as f32);
                let zero = db == 0.0;
                let half = if zero { 17.0 } else { 11.0 };
                let mark = Bounds::new(point(x - px(half), at), size(px(half * 2.), px(if zero { 2. } else { 1. })));
                window.paint_quad(fill(mark, if zero { theme::dim() } else { theme::line() }));
            }
            let slot = Bounds::new(
                point(x - px(3.), area.top() + px(4.)),
                size(px(6.), area.size.height - px(8.)),
            );
            window.paint_quad(fill(slot, theme::well()).corner_radii(px(3.)));
            let Some(position) = position else { return };
            let at = y(position);
            let lit = Bounds::from_corners(point(x - px(1.5), at), point(x + px(1.5), slot.bottom()));
            window.paint_quad(fill(lit, colour).corner_radii(px(1.5)));
            let cap = Bounds::new(point(x - px(17.), at - px(CAP / 2.)), size(px(34.), px(CAP)));
            window.paint_drop_shadows(
                cap,
                Corners::all(px(5.)),
                &[BoxShadow::new(px(0.), px(4.), gpui::black().opacity(0.55)).blur_radius(px(7.))],
            );
            window.paint_quad(quad(
                cap,
                px(5.),
                linear_gradient(
                    180.,
                    linear_color_stop(theme::mix(theme::raised(), theme::text(), 0.3), 0.),
                    linear_color_stop(theme::raised(), 1.),
                ),
                px(1.),
                theme::well(),
                BorderStyle::Solid,
            ));
            let stripe = Bounds::new(point(cap.left() + px(5.), at - px(1.5)), size(px(24.), px(3.)));
            window.paint_quad(fill(stripe, colour).corner_radii(px(1.5)));
        })
        .w(px(44.))
        .h(px(height)),
    )
}

pub fn decibels(peak: f32) -> f32 {
    20.0 * peak.max(1e-6).log10()
}

/// Segment `i` of `count` on a meter from -60 to 0 dB.
fn led(i: usize, count: usize, level: f32, held: f32) -> Hsla {
    let db = |i: usize| -60.0 + 60.0 * i as f32 / count as f32;
    let colour = match db(i + 1) {
        // The same limits as the level in the top strip.
        d if d > -3.0 => theme::red(),
        d if d > -6.0 => theme::amber(),
        _ => theme::live(),
    };
    let peak = held > db(i) && held <= db(i + 1);
    if level > db(i) || peak {
        colour
    } else {
        colour.opacity(0.14)
    }
}

/// LED meters side by side, one for each `[level, held]` in dB.
/// Two columns of lights, each this `wide`.
pub fn led_column<const N: usize>(peaks: [[f32; 2]; N], height: f32, wide: f32) -> Div {
    div().p(px(3.)).rounded_sm().bg(theme::well()).child(
        canvas(|_, _, _| (), move |area, (), window, _| {
            const PITCH: f32 = 7.0;
            // The same scale as the fader beside it, so the numbers there count for both. Nothing is louder than 0 dB.
            let place = |db: f32| CAP / 2.0 - 3.0 + (height - CAP) * FADER.position(f64::from(db)) as f32;
            let count = ((place(0.0) / PITCH) as usize).max(1);
            for (column, [level, held]) in peaks.into_iter().enumerate() {
                let (level, held) = (place(level), place(held));
                for i in 0..count {
                    let (from, to) = (i as f32 * PITCH, (i + 1) as f32 * PITCH);
                    let colour = match to {
                        t if t > place(-3.0) => theme::red(),
                        t if t > place(-6.0) => theme::amber(),
                        _ => theme::live(),
                    };
                    let lit = (level > from && level > place(-59.0)) || (held > from && held <= to && held > place(-59.0));
                    let segment = Bounds::new(
                        point(
                            area.left() + px(column as f32 * (wide + 2.0)),
                            area.bottom() - px((i + 1) as f32 * PITCH),
                        ),
                        size(px(wide), px(PITCH - 2.)),
                    );
                    window.paint_quad(fill(segment, if lit { colour } else { colour.opacity(0.14) }).corner_radii(px(1.)));
                }
            }
        })
        .w(px(N as f32 * (wide + 2.0) - 2.0))
        .h(px(height - 6.0)),
    )
}

pub fn led_row(level: f32, held: f32) -> Div {
    div().w_full().p(px(3.)).rounded_sm().bg(theme::well()).child(
        canvas(|_, _, _| (), move |area, (), window, _| {
            const PITCH: f32 = 8.0;
            let count = (f32::from(area.size.width) / PITCH) as usize;
            for i in 0..count {
                let segment = Bounds::new(
                    point(area.left() + px(i as f32 * PITCH), area.top()),
                    size(px(PITCH - 2.), area.size.height),
                );
                window.paint_quad(fill(segment, led(i, count, level, held)).corner_radii(px(1.)));
            }
        })
        .w_full()
        .h(px(9.)),
    )
}

/// The same in one colour, where two people have a meter each and the colour says who it is. Too loud is still red.
pub fn led_row_in(colour: Hsla, level: f32) -> Div {
    div().w_full().p(px(3.)).rounded_sm().bg(theme::well()).child(
        canvas(|_, _, _| (), move |area, (), window, _| {
            const PITCH: f32 = 8.0;
            let count = (f32::from(area.size.width) / PITCH) as usize;
            for i in 0..count {
                let from = -60.0 + 60.0 * i as f32 / count as f32;
                let shade = if from > -3.0 { theme::red() } else { colour };
                let segment =
                    Bounds::new(point(area.left() + px(i as f32 * PITCH), area.top()), size(px(PITCH - 2.), area.size.height));
                window.paint_quad(fill(segment, shade.opacity(if level > from { 1.0 } else { 0.14 })).corner_radii(px(1.)));
            }
        })
        .w_full()
        .h(px(9.)),
    )
}

/// How far a stage turns the sound down, in dB, on a needle meter. Dark without a reading.
pub fn needle(reduction: Option<f32>) -> Div {
    let marks = [(0.0, "0", false), (3.0, "3", false), (6.0, "6", false), (10.0, "10", true), (20.0, "20", true)];
    // Small changes get most of the scale.
    let place = |db: f32| (db.clamp(0.0, 20.0) / 20.0).powf(0.62);
    gauge(marks.map(|(db, name, hot)| (place(db), name, hot)), reduction.map(place), -62.0, -56.0)
}

/// How far a stage turns the sound up or down, in dB, on a needle meter that rests in the middle.
pub fn swing(change: Option<f32>) -> Div {
    let marks = [(-12.0, "-12", false), (-6.0, "-6", false), (0.0, "0", false), (6.0, "+6", false), (12.0, "+12", false)];
    let place = |db: f32| 0.5 + db / 24.0;
    gauge(marks.map(|(db, name, hot)| (place(db), name, hot)), change.map(place), -118.0, 56.0)
}

const GAUGE: (f32, f32) = (132.0, 70.0);

/// Marks and the needle from 0 to 1 along an arc in degrees. A mark can be red.
fn gauge<const N: usize>(marks: [(f32, &'static str, bool); N], reading: Option<f32>, start: f32, sweep: f32) -> Div {
    let turn = move |part: f32| (start + sweep * part.clamp(0.0, 1.0)) * PI / 180.0;
    // Below the paper, so the needle swings along a shallow arc.
    let (pivot, reach) = (GAUGE.1 + 26.0, 74.0);
    let mut face = div()
        .relative()
        .flex_none()
        .w(px(GAUGE.0))
        .h(px(GAUGE.1))
        .rounded_md()
        .overflow_hidden()
        .child(
            canvas(|_, _, _| (), move |area, (), window, _| {
                material::gauge(area, reading.is_some(), window);
                let pivot = point(area.center().x, area.top() + px(pivot));
                let ink = theme::ink().opacity(0.85);
                let mut path = PathBuilder::stroke(px(1.4));
                for i in 0..=24 {
                    let to = around(pivot, reach - 8.0, turn(i as f32 / 24.0));
                    if i == 0 { path.move_to(to) } else { path.line_to(to) }
                }
                if let Ok(path) = path.build() {
                    window.paint_path(path, ink);
                }
                for (mark, _, hot) in marks {
                    line(
                        around(pivot, reach - 8.0, turn(mark)),
                        around(pivot, reach - 1.0, turn(mark)),
                        1.8,
                        if hot { theme::mix(theme::red(), theme::ink(), 0.25) } else { ink },
                        window,
                    );
                }
                let at = turn(reading.unwrap_or(if start > -90.0 { 0.0 } else { 0.5 }));
                let needle = |by: f32, colour: Hsla, window: &mut Window| {
                    let by = point(px(by), px(by));
                    line(around(pivot, 20.0, at) + by, around(pivot, reach + 2.0, at) + by, 1.9, colour, window);
                };
                needle(2.5, theme::ink().opacity(0.22), window);
                needle(0.0, theme::ink(), window);
                window.paint_quad(quad(
                    area,
                    px(5.),
                    gpui::transparent_black(),
                    px(2.),
                    theme::ink(),
                    BorderStyle::Solid,
                ));
            })
            .absolute()
            .inset_0(),
        );
    for (mark, name, hot) in marks {
        let at = around(point(px(GAUGE.0 / 2.0), px(pivot)), reach + 7.0, turn(mark));
        face = face.child(
            div()
                .absolute()
                .left(at.x - px(12.))
                .top(at.y - px(7.))
                .w(px(24.))
                .text_center()
                .font_family(theme::LABEL)
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_size(px(11.5))
                .line_height(px(13.))
                .text_color(if hot { theme::mix(theme::red(), theme::ink(), 0.35) } else { theme::ink() })
                .child(name),
        );
    }
    face
}

/// A small jewel lamp, glowing when lit.
pub fn lamp(on: bool, colour: Hsla, diameter: f32) -> Div {
    div().flex_none().size(px(diameter)).child(
        canvas(|_, _, _| (), move |area, (), window, _| {
            material::lamp(disc(area.center(), diameter * 1.5), on, colour, window)
        })
        .size_full(),
    )
}

pub fn icon(name: &str, side: f32, colour: Hsla) -> Svg {
    svg()
        .path(format!("icons/{name}.svg"))
        .flex_none()
        .size(px(side))
        .text_color(colour)
}

struct Tip {
    text: SharedString,
    hint: Option<SharedString>,
    /// Over the mouse, where it hides nothing that is being turned. GPUI puts every tooltip under the mouse and has
    /// no setting for it, so the box takes no height and its content hangs over it.
    above: bool,
}

impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let words = div()
            .px_3()
            .py_2()
            .rounded_md()
            .bg(theme::cream())
            .text_color(theme::ink())
            .font_family(theme::BODY)
            .text_size(px(14.))
            .line_height(px(19.))
            .shadow_lg()
            .child(self.text.clone())
            .children(self.hint.clone().map(|hint| {
                div()
                    .mt_1()
                    .text_size(px(12.5))
                    .text_color(theme::ink().opacity(0.75))
                    .child(hint)
            }));
        if self.above {
            div().relative().w(px(270.)).h_0().child(words.absolute().left_0().bottom(px(64.)).w(px(270.)))
        } else {
            words.max_w(px(300.))
        }
    }
}

pub fn tip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text = text.into();
    move |_, cx| {
        let text = text.clone();
        cx.new(|_| Tip { text, hint: None, above: false }).into()
    }
}

fn tip_with(
    text: &'static str,
    hint: &'static str,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    move |_, cx| {
        cx.new(|_| Tip {
            text: text.into(),
            hint: Some(hint.into()),
            above: true,
        })
        .into()
    }
}

#[derive(Clone, Copy)]
pub enum Look {
    /// One of several, or a secondary action.
    Quiet,
    /// Chosen or switched on, in a colour.
    Lit(Hsla),
    /// Sits on a painted plate.
    Ink,
    InkChosen,
}

/// A button with an optional icon.
pub fn button(
    id: impl Into<SharedString>,
    glyph: Option<&'static str>,
    label: impl Into<SharedString>,
    look: Look,
    cx: &mut Context<MicApp>,
    on_click: impl Fn(&mut MicApp, &mut Window, &mut Context<MicApp>) + 'static,
) -> Stateful<Div> {
    let (id, label) = (id.into(), label.into());
    let selector = id.to_string();
    let (back, over, text, edge) = match look {
        Look::Quiet => (theme::raised(), theme::mix(theme::raised(), theme::text(), 0.12), theme::text(), theme::line()),
        Look::Lit(c) => (c, theme::mix(c, gpui::white(), 0.18), theme::ink(), c),
        Look::Ink => (
            gpui::transparent_black(),
            theme::ink().opacity(0.12),
            theme::ink(),
            theme::ink().opacity(0.55),
        ),
        Look::InkChosen => (theme::ink(), theme::mix(theme::ink(), theme::text(), 0.15), theme::cream(), theme::ink()),
    };
    div()
        .id(id)
        .debug_selector(move || selector)
        .role(Role::Button)
        .aria_label(label.clone())
        .tab_index(0)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .px(px(if label.is_empty() { 7. } else { 11. }))
        .min_h(px(30.))
        .rounded_md()
        .border_1()
        .border_color(edge)
        .bg(back)
        .text_color(text)
        .text_size(px(14.))
        .font_weight(gpui::FontWeight::MEDIUM)
        .whitespace_nowrap()
        .cursor_pointer()
        .hover(move |s| s.bg(over))
        .active(|s| s.opacity(0.8))
        .focus_visible(|s| s.border_2().border_color(theme::text()))
        .on_click(cx.listener(move |app, _: &ClickEvent, window, cx| on_click(app, window, cx)))
        .children(glyph.map(|name| icon(name, 16., text)))
        .when(!label.is_empty(), |s| s.child(label))
}

/// A button that cannot be used now, with the reason in its tooltip.
pub fn blocked(id: &'static str, label: &'static str, why: impl Into<SharedString>) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .whitespace_nowrap()
        .debug_selector(move || id.into())
        .flex()
        .items_center()
        .px(px(11.))
        .min_h(px(30.))
        .rounded_md()
        .border_1()
        .border_color(theme::line())
        .bg(theme::raised())
        .text_color(theme::text())
        .text_size(px(14.))
        // Everything that waits looks like itself at half strength.
        .opacity(0.5)
        .cursor(CursorStyle::OperationNotAllowed)
        .tooltip(tip(why))
        .child(label)
}

fn switch_box(on: bool, lit: Hsla) -> Div {
    div()
        .flex_none()
        .flex()
        .items_center()
        .w(px(42.))
        .h(px(22.))
        .rounded_md()
        .bg(theme::well())
        // On a black surface only its edge shows.
        .border_1()
        .border_color(theme::line())
        .p(px(1.))
        .when(on, |s| s.justify_end())
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .w(px(22.))
                .h(px(18.))
                .rounded_sm()
                .bg(if on { lit } else { theme::raised() })
                // A line for on and a ring for off, for who cannot tell the colours apart.
                .child(if on {
                    div().w(px(2.)).h(px(9.)).rounded_full().bg(theme::ink())
                } else {
                    div().size(px(8.)).rounded_full().border_2().border_color(theme::dim())
                }),
        )
}

/// A rocker switch with its name beside it.
pub fn toggle(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    on: bool,
    skin: Skin,
    cx: &mut Context<MicApp>,
    flip: impl Fn(&mut MicApp, &mut Context<MicApp>) + 'static,
) -> Stateful<Div> {
    let (id, label) = (id.into(), label.into());
    let selector = id.to_string();
    // Red is for muted, recording and deleting, so "on" is green on every colour of paint.
    let lit = if skin.accent == theme::ink() { theme::live() } else { skin.accent };
    div()
        .id(id)
        .debug_selector(move || selector)
        .role(Role::Switch)
        .aria_label(label.clone())
        .aria_toggled(if on { Toggled::True } else { Toggled::False })
        .tab_index(0)
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .py_1()
        .cursor_pointer()
        .rounded_md()
        .focus_visible(|s| s.bg(theme::text().opacity(0.16)))
        .on_click(cx.listener(move |app, _, _, cx| flip(app, cx)))
        .child(switch_box(on, lit))
        .when(!label.is_empty(), |s| {
            s.child(
                div()
                    .text_size(px(14.))
                    .text_color(skin.text)
                    .child(label),
            )
        })
}

/// A sunken row of choices, one chosen.
pub fn choices<T: PartialEq + Clone + 'static>(
    id: impl Into<SharedString>,
    options: impl IntoIterator<Item = (T, SharedString)>,
    chosen: &T,
    colour: Hsla,
    cx: &mut Context<MicApp>,
    choose: impl Fn(&mut MicApp, T, &mut Context<MicApp>) + Clone + 'static,
) -> Div {
    let id = id.into();
    let named = options.into_iter().enumerate().map(|(i, (value, label))| (format!("{id}-{i}"), value, label));
    choices_by_id(named, chosen, colour, cx, choose)
}

/// The same, for options that come and go: each has its own id, whatever stands beside it.
pub fn choices_by_id<T: PartialEq + Clone + 'static>(
    options: impl IntoIterator<Item = (String, T, SharedString)>,
    chosen: &T,
    colour: Hsla,
    cx: &mut Context<MicApp>,
    choose: impl Fn(&mut MicApp, T, &mut Context<MicApp>) + Clone + 'static,
) -> Div {
    let mut row = div()
        .flex()
        .flex_wrap()
        .min_w_0()
        .gap(px(2.))
        .p(px(3.))
        .rounded_lg()
        .bg(theme::well());
    for (selector, value, label) in options {
        let on = value == *chosen;
        let choose = choose.clone();
        row = row.child(
            div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector)
                .role(Role::RadioButton)
                .aria_label(label.clone())
                .aria_toggled(if on { Toggled::True } else { Toggled::False })
                .tab_index(0)
                .px(px(10.))
                .py(px(4.))
                .rounded_md()
                .text_size(px(14.))
                .whitespace_nowrap()
                .cursor_pointer()
                .font_weight(if on { gpui::FontWeight::SEMIBOLD } else { gpui::FontWeight::NORMAL })
                .text_color(if on { theme::ink() } else { theme::text() })
                .bg(if on { colour } else { gpui::transparent_black() })
                .when(!on, |s| s.hover(|s| s.bg(theme::raised())))
                .focus_visible(|s| s.bg(theme::raised()).text_color(theme::text()))
                .on_click(cx.listener(move |app, _, _, cx| choose(app, value.clone(), cx)))
                .child(label),
        );
    }
    // The outer box keeps the row from stretching across a column.
    div().flex().min_w_0().child(row)
}

/// A button that opens a list to pick from.
pub fn menu(
    app: &MicApp,
    id: impl Into<SharedString>,
    shown: impl Into<SharedString>,
    items: Vec<(SharedString, bool)>,
    cx: &mut Context<MicApp>,
    pick: impl Fn(&mut MicApp, usize, &mut Context<MicApp>) + Clone + 'static,
) -> Div {
    menu_and(app, id, shown, items, vec![], cx, move |app, i, _, cx| pick(app, i, cx))
}

/// The same with actions under the choices, counted on from them. What follows a line break in a choice is shown small
/// under its name.
pub fn menu_and(
    app: &MicApp,
    id: impl Into<SharedString>,
    shown: impl Into<SharedString>,
    items: Vec<(SharedString, bool)>,
    actions: Vec<(&'static str, &'static str)>,
    cx: &mut Context<MicApp>,
    pick: impl Fn(&mut MicApp, usize, &mut Window, &mut Context<MicApp>) + Clone + 'static,
) -> Div {
    let id = id.into();
    let open = app.menu.as_ref() == Some(&id);
    let shown = shown.into();
    let (selector, flips) = (id.to_string(), id.clone());
    div()
        .relative()
        .flex_none()
        .child(
            div()
                .id(id.clone())
                .debug_selector(move || selector)
                .role(Role::ComboBox)
                .aria_label(shown.clone())
                .tab_index(0)
                .flex()
                .items_center()
                .justify_between()
                .gap_3()
                .max_w(px(420.))
                .px(px(11.))
                .min_h(px(30.))
                .rounded_md()
                .border_1()
                .border_color(if open { theme::text() } else { theme::line() })
                .bg(theme::well())
                .text_size(px(14.))
                .cursor_pointer()
                .hover(|s| s.border_color(theme::dim()))
                .focus_visible(|s| s.border_color(theme::text()))
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.menu = (app.menu.as_ref() != Some(&flips)).then(|| flips.clone());
                    cx.notify();
                }))
                .when(!shown.is_empty(), |s| s.child(div().min_w_0().truncate().child(shown)))
                .child(icon("chevron-down", 16., theme::dim())),
        )
        .when(open, |s| {
            // What can be done stands under the list and not in it, so that a long list does not push it out of sight.
            let mut done = div().flex().flex_col().flex_none().when(!actions.is_empty() && !items.is_empty(), |s| s.border_t_1().border_color(theme::line()).mt_1().pt_1());
            let mut list = div().id("menu-list").flex().flex_col().flex_shrink_1().min_h_0();
            let sheet = div()
                .occlude()
                .flex()
                .flex_col()
                .max_h(px(460.))
                .min_w(px(220.))
                .max_w(px(420.))
                .p_1()
                .rounded_md()
                .bg(theme::raised())
                .border_1()
                .border_color(theme::line())
                .shadow_lg()
                .on_mouse_down_out(cx.listener(|app, _, _, cx| {
                    app.menu = None;
                    cx.notify();
                }));
            let first = items.len();
            let rows = items
                .into_iter()
                .map(|(label, on)| (label, if on { "check" } else { "" }))
                .chain(actions.into_iter().map(|(glyph, label)| (label.into(), glyph)));
            for (i, (label, glyph)) in rows.enumerate() {
                let pick = pick.clone();
                let selector = format!("{id}-{i}");
                let row =
                    div()
                        .id(SharedString::from(selector.clone()))
                        .debug_selector(move || selector)
                        .tab_index(0)
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap_2()
                        .px_2()
                        .py(px(5.))
                        .rounded_sm()
                        .text_size(px(14.))
                        .cursor_pointer()
                        .hover(|s| s.bg(theme::line()))
                        .focus_visible(|s| s.bg(theme::line()))
                        .on_click(cx.listener(move |app, _, window, cx| {
                            app.menu = None;
                            pick(app, i, window, cx);
                            cx.notify();
                        }))
                        .child(div().w(px(16.)).flex_none().when(!glyph.is_empty(), |s| {
                            s.child(icon(glyph, 15., if i < first { theme::live() } else { theme::amber() }))
                        }))
                        .child(match label.split_once('\n') {
                            None => div().min_w_0().truncate().child(label),
                            Some((name, words)) => div()
                                .min_w_0()
                                .child(div().truncate().child(name.to_owned()))
                                .child(div().truncate().text_size(px(12.5)).line_height(px(15.)).text_color(theme::dim()).child(words.to_owned())),
                        });
                if i < first { list = list.child(row) } else { done = done.child(row) }
            }
            s.child(
                deferred(
                    anchored()
                        .anchor(Anchor::TopLeft)
                        .snap_to_window_with_margin(px(8.))
                        .child(div().pt_1().child(sheet.child(list.scrolls("menu-list")).child(done))),
                )
                .with_priority(1),
            )
        })
}

/// The name of a module or a section.
pub fn title(text: impl Into<SharedString>, points: f32) -> Div {
    div()
        .font_family(theme::LABEL)
        .font_weight(gpui::FontWeight::BOLD)
        .text_size(px(points))
        .line_height(px(points * 1.1))
        .child(text.into())
}

/// A sentence that explains something.
pub fn note(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(14.5))
        .line_height(px(20.))
        .text_color(theme::dim())
        .max_w(px(720.))
        .child(text.into())
}

pub fn panel() -> Div {
    div()
        .flex()
        .flex_col()
        .gap_3()
        .p_4()
        .rounded_lg()
        .bg(theme::panel())
}

/// A painted steel plate.
pub fn plate(colour: Hsla) -> Div {
    div()
        .relative()
        .flex()
        .flex_col()
        .rounded_md()
        .bg(linear_gradient(
            180.,
            linear_color_stop(theme::mix(colour, gpui::white(), 0.1), 0.),
            linear_color_stop(theme::mix(colour, gpui::black(), 0.05), 1.),
        ))
        .text_color(theme::ink())
        .shadow(vec![
            BoxShadow::new(px(0.), px(5.), gpui::black().opacity(0.35)).blur_radius(px(10.)),
            BoxShadow::new(px(0.), px(1.), gpui::white().opacity(0.4)).inset(),
        ])
        .child(
            canvas(|_, _, _| (), |area, (), window, _| {
                material::sheen(area, px(6.), window);
                material::grain(area, window);
            })
            .absolute()
            .inset_0(),
        )
}

/// What a module does, on its plate.
pub fn about(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(14.5))
        .line_height(px(19.))
        .text_color(theme::ink())
        .child(text.into())
}

pub fn duration(secs: f64) -> String {
    let total = secs.max(0.0) as u64;
    let (hours, minutes, seconds) = (total / 3600, total / 60 % 60, total % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_numbers_are_understood() {
        let hertz = Control::Param(xdm100_core::settings::Param::ExciterTune).spec();
        let level = Control::Param(xdm100_core::settings::Param::CompressorThreshold).spec();
        assert_eq!(read(&hertz, "3.5 kHz"), Some(3500.0));
        assert_eq!(read(&hertz, "3,5k"), Some(3500.0));
        assert_eq!(read(&hertz, "900"), Some(900.0));
        assert_eq!(read(&level, " -24.5 dB"), Some(-24.5));
        assert_eq!(read(&level, "loud"), None);
        assert_eq!(read(&level, ""), None);
        // What a dial shows can be read back.
        for spec in [&hertz, &level] {
            assert!((read(spec, &format(spec, spec.default)).unwrap() - spec.default).abs() < 0.06);
        }
    }

    #[test]
    fn unreadable_mic_gain_is_not_off() {
        assert_eq!(dial_text(Control::Gain, None), "Unknown");
        assert_eq!(dial_text(Control::Gain, Some(36.)), "36.0 dB");
        assert_eq!(dial_text(Control::MonitorLevel, None), "off");
    }

    #[test]
    fn values_read_naturally() {
        let fader = Control::Fader(0).spec();
        assert_eq!(format(&fader, FADER.min), "Silent");
        assert_eq!(format(&fader, -0.01), "0.0 dB");
        assert_eq!(format(&Control::Param(Param::ExciterTune).spec(), 3500.0), "3.5 kHz");
        assert_eq!(format(&Control::Param(Param::CompressorAttack).spec(), 0.7), "0.7 ms");
        assert_eq!(duration(3725.9), "1:02:05");
    }

    #[test]
    fn a_dial_turns_from_seven_to_five_o_clock() {
        let centre = point(px(0.), px(0.));
        let (low, high) = (around(centre, 1., angle(0.)), around(centre, 1., angle(1.)));
        assert!(low.x < px(0.) && low.y > px(0.));
        assert!(high.x > px(0.) && high.y > px(0.));
        assert!(around(centre, 1., angle(0.5)).y < px(-0.99));
    }
}
