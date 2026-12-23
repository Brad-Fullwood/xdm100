//! Studio sound: the switches of its modules, and the equaliser drawn over the live spectrum.
use crate::{
    app::MicApp,
    controls::{
        Control, Look, about, button, dial, format, lamp, on_plate, tip, title,
    },
    hero::Shared,
    light::{self, Screen},
    theme,
};
use gpui::{
    Bounds, Context, Div, DragMoveEvent, Empty, FontWeight, Hsla, KeyDownEvent, MouseButton,
    MouseDownEvent, PathBuilder, Pixels, Point, Role, ScrollEvent, SharedString, Stateful, Window,
    canvas, div, fill, point, prelude::*, px, relative, size,
};
use xdm100_core::{
    studio::{Amount, BANDS, Band, EQ_FREQ, EQ_GAIN, EQ_Q, Eq, SPECTRUM, Studio, spectrum_freq},
};

/// The modules with one dial.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Module {
    Clean,
    Deess,
    Steady,
}

impl Module {
    pub fn of(self, studio: &mut Studio) -> &mut Amount {
        match self {
            Self::Clean => &mut studio.clean,
            Self::Deess => &mut studio.deess,
            Self::Steady => &mut studio.steady,
        }
    }

    pub fn read(self, studio: &Studio) -> Amount {
        match self {
            Self::Clean => studio.clean,
            Self::Deess => studio.deess,
            Self::Steady => studio.steady,
        }
    }
}

/// Equaliser settings to start from, as the gain of each point in dB.
const CURVES: [(&str, &str, [f64; 5]); 4] = [
    ("Flat", "Changes nothing.", [0.0; 5]),
    (
        "Clear on calls",
        "Less boom and mud, more of the edges of words. Easy to follow on small speakers.",
        [-3.0, -3.0, -1.0, 3.0, 1.0],
    ),
    ("Warm", "Fuller and closer, for a thin voice.", [3.0, -2.0, 0.0, 1.0, -1.0]),
    ("Bright", "Crisp and airy, for a dull voice.", [-1.0, -2.0, 0.0, 2.0, 4.0]),
];

fn curve(gains: [f64; 5]) -> [Band; 5] {
    let mut bands = Eq::default().bands;
    for (band, gain) in bands.iter_mut().zip(gains) {
        band.gain = gain;
    }
    bands
}

pub fn flip_all(app: &mut MicApp, cx: &mut Context<MicApp>) {
    app.edit_studio(cx, |s| {
        s.on = !s.on;
        // With every module off the switch would do nothing.
        if s.on && !s.is_active() {
            s.clean.on = true;
        }
    });
}

const RATE: f64 = 48_000.0;

/// Levels shown from the bottom of the screen to its top, in dB.
const FLOOR: f32 = -86.0;
const CEILING: f32 = -6.0;

struct Point5(usize);

fn band_colour(band: usize) -> Hsla {
    theme::paint([6, 2, 5, 8, 1][band])
}

/// The screen, the dials of the chosen point, and curves to start from.
pub fn equaliser(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    let eq = &app.studio.eq;
    let on = eq.on && app.studio.on;
    let mut starts = div().flex().flex_wrap().gap_2();
    for (name, words, gains) in CURVES {
        let bands = curve(gains);
        let look = if eq.bands == bands { Look::InkChosen } else { Look::Ink };
        starts = starts.child(
            button(format!("curve-{name}"), None, name, look, cx, move |app, _, cx| {
                app.edit_studio(cx, |s| {
                    s.eq.bands = bands;
                    switch(s, |s| s.eq.on = true);
                })
            })
            .tooltip(tip(words)),
        );
    }
    let band = app.band;
    let (name, words) = BANDS[band];
    let mut dials = div().flex().gap_1();
    for (control, value) in [
        (Control::BandGain(band), eq.bands[band].gain),
        (Control::BandFreq(band), eq.bands[band].freq),
        (Control::BandWidth(band), eq.bands[band].q),
    ] {
        dials = dials.child(dial(control, Some(value), 66., on_plate().lit(on), cx));
    }
    div()
        .flex()
        .flex_col()
        .gap_3()
        .child(screen(app, on, cx).flex_1().min_h(px(170.)))
        .child(
            div()
                .flex()
                .flex_none()
                .flex_wrap()
                .items_center()
                .gap_x_4()
                .gap_y_2()
                .child(dials)
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_w(px(210.))
                        .items_center()
                        .gap_3()
                        .child(lamp(true, band_colour(band), 18.))
                        .child(div().min_w_0().child(title(name, 22.)).child(about(words))),
                )
                .child(div().flex().flex_col().gap_1().child(about("Start from")).child(starts)),
        )
}

/// Change which modules run. When studio sound as a whole was off, only the changed one comes on, so
/// what is heard is what was asked for.
pub fn switch(studio: &mut Studio, change: impl FnOnce(&mut Studio)) {
    if !studio.on {
        for module in [Module::Clean, Module::Deess, Module::Steady] {
            module.of(studio).on = false;
        }
        studio.eq.on = false;
        studio.on = true;
    }
    change(studio);
}

fn screen(app: &MicApp, on: bool, cx: &mut Context<MicApp>) -> Div {
    let bands = app.studio.eq.bands;
    let (before, after) = (app.studio_meters.before.clone(), app.studio_meters.after.clone());
    let (selected, tube) = (app.band, app.tube.clone());
    let mut plot = div()
        .id("equaliser-plot")
        .debug_selector(|| "equaliser-plot".into())
        .relative()
        .size_full()
        .on_drag_move(cx.listener(|app, event: &DragMoveEvent<Point5>, _, cx| {
            let band = event.drag(cx).0;
            let (at, area) = (event.event.position, event.bounds);
            let across = ((at.x - area.left()) / area.size.width).clamp(0.0, 1.0);
            let up = ((area.bottom() - at.y) / area.size.height).clamp(0.0, 1.0);
            app.edit_band(band, cx, |b| {
                b.freq = EQ_FREQ.value_at(f64::from(across));
                b.gain = snapped(EQ_GAIN.value_at(f64::from(up)));
            });
        }))
        .child(
            canvas(|_, _, _| (), move |area, (), window, _| {
                paint_spectra(area, &before, &after, &tube, window);
                paint_curves(area, &bands, on, selected, window)
            })
            .absolute()
            .inset_0(),
        );
    for freq in [50., 100., 200., 500., 1000., 2000., 5000., 10_000.] {
        let label = if freq < 1000. { format!("{freq:.0}") } else { format!("{:.0}k", freq / 1000.) };
        plot = plot.child(
            scale_label(label)
                .left(relative(EQ_FREQ.position(freq) as f32))
                .bottom(px(-17.))
                .ml(px(-8.)),
        );
    }
    for gain in [12.0, 6.0, 0.0, -6.0, -12.0] {
        plot = plot.child(
            scale_label(format!("{gain:+.0}").replace("+0", "0 dB"))
                .top(relative(1.0 - EQ_GAIN.position(gain) as f32))
                .left(px(-34.))
                .mt(px(-7.)),
        );
    }
    for (i, band) in bands.iter().enumerate() {
        plot = plot.child(handle(i, band, i == selected, on, cx));
    }
    let key = |colour: Hsla, words: &'static str| {
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(div().w(px(14.)).h(px(7.)).rounded_sm().bg(colour))
            .child(div().text_size(px(12.5)).line_height(px(14.)).text_color(theme::text()).child(words))
    };
    div()
        .relative()
        // The scale stands beside the picture, not on it.
        .pl(px(40.))
        .pr(px(12.))
        .pt(px(12.))
        .pb(px(20.))
        .rounded_md()
        .bg(theme::well())
        .border_2()
        .border_color(theme::ink())
        .child(plot)
        .child(
            div()
                .absolute()
                .top(px(8.))
                .right(px(12.))
                .px_2()
                .py(px(3.))
                .rounded_sm()
                .bg(theme::well().opacity(0.75))
                .flex()
                .gap_4()
                .child(key(theme::exciter(), "Taken out"))
                .child(key(theme::live(), if app.studio.on { "What apps hear" } else { "The plain mic: studio sound is off" })),
        )
}

fn scale_label(text: impl Into<SharedString>) -> Div {
    div()
        .absolute()
        .text_size(px(12.))
        .line_height(px(14.))
        .text_color(theme::dim())
        .child(text.into())
}

/// No change is where most points belong, so it is easy to land on.
fn snapped(gain: f64) -> f64 {
    if gain.abs() < 0.4 { 0.0 } else { gain }
}

const GRIP: f32 = 24.0;

fn handle(i: usize, band: &Band, selected: bool, on: bool, cx: &mut Context<MicApp>) -> Stateful<Div> {
    let colour = band_colour(i);
    let (freq, gain) = (EQ_FREQ.position(band.freq), EQ_GAIN.position(band.gain));
    let width = Control::BandWidth(i);
    let q = EQ_Q.position(band.q) as f32;
    let id = format!("band-{i}");
    let words = format!(
        "{}: {} at {}",
        BANDS[i].0,
        format(&EQ_GAIN, band.gain),
        format(&EQ_FREQ, band.freq)
    );
    div()
        .id(SharedString::from(id.clone()))
        .debug_selector(move || id)
        .role(Role::Slider)
        .aria_label(BANDS[i].0)
        .aria_value(words)
        .tab_index(0)
        .absolute()
        .left(relative(freq as f32))
        .top(relative(1.0 - gain as f32))
        .ml(px(-GRIP / 2.))
        .mt(px(-GRIP / 2.))
        .size(px(GRIP))
        .rounded_full()
        .bg(if on { colour } else { theme::faded(colour) })
        .border_2()
        .border_color(if selected { theme::text() } else { theme::ink() })
        .cursor_grab()
        .hover(|s| s.border_color(theme::cream()))
        .focus_visible(|s| s.border_4().border_color(theme::text()))
        .tooltip(tip(format!(
            "{} Drag it, or turn the wheel to make it wider or narrower. Double-click to reset.",
            BANDS[i].1
        )))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |app, event: &MouseDownEvent, _, cx| {
                app.band = i;
                app.wheel = Some(width);
                if event.click_count == 2 {
                    app.edit_band(i, cx, |b| *b = Eq::default().bands[i]);
                }
                cx.notify();
            }),
        )
        .on_drag(Point5(i), |_, _, _, cx| cx.new(|_| Empty))
        .on_hover(cx.listener(move |app, inside: &bool, _, _| {
            if !inside && app.wheel == Some(width) {
                app.wheel = None;
            }
        }))
        .on_scroll(cx.listener(move |app, event: &ScrollEvent, _, cx| {
            if app.wheel == Some(width) {
                let up = f32::from(event.delta.pixel_delta(px(20.)).y);
                app.turn_to(width, q + up / 800.0, cx);
                cx.stop_propagation();
            }
        }))
        .on_key_down(cx.listener(move |app, event: &KeyDownEvent, _, cx| {
            let (across, up) = match event.keystroke.key.as_str() {
                "left" => (-0.01, 0.0),
                "right" => (0.01, 0.0),
                "up" => (0.0, 0.5),
                "down" => (0.0, -0.5),
                _ => return,
            };
            cx.stop_propagation();
            app.band = i;
            app.edit_band(i, cx, |b| {
                b.freq = EQ_FREQ.value_at(freq + across);
                b.gain = (b.gain + up).clamp(EQ_GAIN.min, EQ_GAIN.max);
            });
        }))
        .child(
            // The name keeps to the inside of the screen.
            div()
                .absolute()
                .left(px(GRIP / 2. - 42.))
                .w(px(80.))
                .map(|s| if band.gain > 8.0 { s.top(px(GRIP)) } else { s.top(px(-21.)) })
                .text_center()
                .font_family(theme::LABEL)
                .font_weight(FontWeight::SEMIBOLD)
                .text_size(px(15.))
                .line_height(px(17.))
                .text_color(if selected { theme::text() } else { theme::dim() })
                .child(BANDS[i].0),
        )
}

/// A line through evenly spaced heights, from 0 at the bottom to 1.
fn trace(area: Bounds<Pixels>, heights: &[f32], path: &mut PathBuilder, start: bool) {
    let last = (heights.len() - 1) as f32;
    for (i, height) in heights.iter().enumerate() {
        let at: Point<Pixels> = point(
            area.left() + area.size.width * (i as f32 / last),
            area.bottom() - area.size.height * height.clamp(0.0, 1.0),
        );
        if i == 0 && start {
            path.move_to(at);
        } else {
            path.line_to(at);
        }
    }
}

fn paint_area(area: Bounds<Pixels>, heights: &[f32], base: f32, colour: Hsla, window: &mut Window) {
    let y = area.bottom() - area.size.height * base;
    let mut path = PathBuilder::fill();
    path.move_to(point(area.left(), y));
    trace(area, heights, &mut path, false);
    path.line_to(point(area.right(), y));
    path.close();
    if let Ok(path) = path.build() {
        window.paint_path(path, colour);
    }
}

fn paint_line(area: Bounds<Pixels>, heights: &[f32], width: f32, colour: Hsla, window: &mut Window) {
    let mut path = PathBuilder::stroke(px(width));
    trace(area, heights, &mut path, true);
    if let Ok(path) = path.build() {
        window.paint_path(path, colour);
    }
}

/// Levels as light, behind everything else on the screen.
pub fn paint_spectra(area: Bounds<Pixels>, before: &[f32], after: &[f32], tube: &Shared<Screen>, window: &mut Window) {
    // The tube reaches to the edge of the screen, the scale does not.
    let height = |db: &f32| (db - FLOOR) / (CEILING - FLOOR);
    let heights = |levels: &[f32]| levels.iter().map(height).collect::<Vec<_>>();
    let colours = [theme::exciter(), theme::live(), theme::paint(7)].map(light::rgb);
    light::paint_tube(area, &heights(before), &heights(after), colours, tube, window);
}

fn paint_curves(area: Bounds<Pixels>, bands: &[Band; 5], on: bool, selected: usize, window: &mut Window) {
    for freq in [50., 100., 200., 500., 1000., 2000., 5000., 10_000.] {
        let x = area.left() + area.size.width * EQ_FREQ.position(freq) as f32;
        window.paint_quad(fill(
            Bounds::new(point(x, area.top()), size(px(1.), area.size.height)),
            theme::line().opacity(0.45),
        ));
    }
    for gain in [-6.0, 0.0, 6.0] {
        let y = area.bottom() - area.size.height * EQ_GAIN.position(gain) as f32;
        let strength = if gain == 0.0 { 1.0 } else { 0.45 };
        window.paint_quad(fill(
            Bounds::new(point(area.left(), y), size(area.size.width, px(1.))),
            theme::line().opacity(strength),
        ));
    }
    let gains = |bands: &[Band]| -> Vec<f32> {
        (0..SPECTRUM * 2 - 1)
            .map(|half| {
                let (low, high) = (spectrum_freq(half / 2), spectrum_freq(half.div_ceil(2)));
                let freq = (low * high).sqrt();
                let sum: f64 = bands.iter().map(|b| b.gain_at(freq, RATE)).sum();
                EQ_GAIN.position(sum) as f32
            })
            .collect()
    };
    let strength = if on { 1.0 } else { 0.45 };
    paint_area(area, &gains(&bands[selected..=selected]), 0.5, band_colour(selected).opacity(0.28 * strength), window);
    let whole = gains(bands);
    paint_line(area, &whole, 9.0, theme::cream().opacity(0.10 * strength), window);
    paint_line(area, &whole, 5.0, theme::cream().opacity(0.16 * strength), window);
    paint_line(area, &whole, 2.4, theme::cream().opacity(strength), window);
}
