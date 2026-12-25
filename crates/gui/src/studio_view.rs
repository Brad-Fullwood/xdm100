//! Studio sound: the switches of its modules, and the equaliser drawn over the live spectrum.
use crate::{
    app::MicApp,
    chart::{Frame, PITCHES, Row, pitches},
    controls::{choices, 
        Control, Look, about, blocked, button, dial, format, on_plate, tip, title, toggle,
    },
    editors::Choice,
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
    ipc::Request,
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
        "Calls",
        "Less boom, and every word easy to follow.",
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
/// A small change of the tone is clear to the ear, so the picture shows this much up and down in dB.
const NEAR: f64 = 6.0;

/// Levels shown from the bottom of the screen to its top, in dB.
const FLOOR: f32 = -86.0;
const CEILING: f32 = -6.0;

struct Point5(usize);

pub fn band_colour(band: usize) -> Hsla {
    theme::paint([6, 2, 5, 8, 1][band])
}

/// The curves to start from.
pub fn curves(app: &MicApp) -> Vec<Choice> {
    CURVES
        .into_iter()
        .map(|(name, words, gains)| {
            let bands = curve(gains);
            Choice {
                id: format!("curve-{name}"),
                name,
                words,
                chosen: app.studio.eq.bands == bands,
                pick: Box::new(move |app, cx| {
                    app.edit_studio(cx, |s| {
                        s.eq.bands = bands;
                        switch(s, |s| s.eq.on = true);
                    })
                }),
            }
        })
        .collect()
}

/// The picture and the dials of the chosen point, with the curves to start from beside them. In a small window the
/// dials come first.
pub fn equaliser(app: &MicApp, starts: Option<Div>, window: &Window, small: bool, cx: &mut Context<MicApp>) -> Div {
    let wide = crate::editors::wide(window);
    let eq = &app.studio.eq;
    let on = eq.on && app.studio.on;
    let i = app.band;
    let band = eq.bands[i];
    let words = BANDS[i].1;
    let mut dials = div().flex().flex_none().gap_1();
    for (control, value) in [(Control::BandGain(i), band.gain), (Control::BandFreq(i), band.freq), (Control::BandWidth(i), band.q)] {
        dials = dials.child(dial(control, Some(value), crate::editors::dial_size(small, window), on_plate().lit(on && band.on), cx));
    }
    let name = BANDS[i].0;
    let here = toggle("band-here", if band.on { format!("{name} on") } else { format!("{name} off") }, band.on, on_plate(), cx, move |app, cx| {
        app.edit_studio(cx, |s| s.eq.bands[i].on = !s.eq.bands[i].on)
    })
    // Its width stays when the name in it changes.
    .w(px(118.))
    .whitespace_nowrap()
    .tooltip(tip("Turns only this point on or off, so you can hear what it does."));
    let tools = div()
        .flex()
        .flex_none()
        .flex_col()
        .gap(px(6.))
        .child(listen(app, cx))
        .child(if eq.bands.iter().any(|b| b.gain.abs() > NEAR) {
            blocked("eq-reach", "Scale: 12 dB", "A point is further than 6 dB, so the picture shows all")
        } else {
            choices("eq-reach", [(false, "6 dB".into()), (true, "12 dB".into())], &app.eq_far, theme::cream(), cx, |app, far, cx| {
                app.eq_far = far;
                cx.notify();
            })
            .id("eq-reach")
            .tooltip(tip("How much the picture shows up and down: 6 dB to set small changes with care, or all 12."))
        });
    let row = || div().flex().flex_none().items_center().gap_5();
    let page = div().flex().flex_col().gap(px(if small { 6. } else { 12. }));
    let screen = screen(app, on, small, !wide, cx);
    let names = points(app, here, cx);
    if !wide {
        // Without the width for one row the names have one of their own.
        let names = row().child(names.flex_none()).when(!crate::header::tight(window), |s| s.child(about(words).flex_1().min_w_0()));
        let turns = row().child(dials).child(div().flex_1()).child(tools);
        if small && !crate::editors::picture_first(window) {
            return page.child(names).child(turns).child(screen.flex_none().h(px(crate::editors::narrow_picture(window))));
        }
        let screen = if small { screen.flex_none().h(px(140.)) } else { screen.flex_1().min_h(px(crate::editors::lowest(window))) };
        return page.child(screen).child(names).child(turns).children(starts.map(|s| s.flex_none()));
    }
    let chosen = div().flex_none().w(px(570.)).child(names).child(about(words).mt(px(4.)));
    let row = row().child(chosen).child(dials).child(tools);
    let page = page.child(screen.flex_1().min_h(px(crate::editors::lowest(window))));
    if crate::header::huge(window) {
        page.child(row.children(starts.map(|s| s.flex_1().min_w_0())))
    } else {
        page.child(row).children(starts.map(|s| s.flex_none()))
    }
}

/// Change which modules run. When studio sound as a whole was off, only the changed one comes on, so
/// what is heard is what was asked for.
/// The five points by name, in their colours in the picture, and the switch of the chosen one, whose dials follow.
/// Each says what it does.
fn points(app: &MicApp, here: Stateful<Div>, cx: &mut Context<MicApp>) -> Div {
    let all = BANDS.iter().enumerate().map(|(i, (name, words))| {
        let on = i == app.band;
        let id = format!("pick-band-{i}");
        div()
            .id(SharedString::from(id.clone()))
            .debug_selector(move || id)
            .role(Role::RadioButton)
            .aria_label(*name)
            .aria_toggled(if on { gpui::Toggled::True } else { gpui::Toggled::False })
            .tab_index(0)
            .cursor_pointer()
            .rounded_full()
            .border_2()
            .border_color(theme::ink().opacity(if on { 1.0 } else { 0.35 }))
            .bg(band_colour(i).opacity(if on { 1.0 } else { 0.45 }))
            .hover(|s| s.border_color(theme::ink()))
            .focus_visible(|s| s.border_color(theme::text()))
            .tooltip(tip(format!("{name}: {words}")))
            .on_click(cx.listener(move |app, _, _, cx| {
                app.band = i;
                cx.notify();
            }))
            .px(px(9.))
            .py(px(1.))
            .child(title(
                match &app.studio.eq.bands[i] {
                    band if band.on && band.gain.abs() >= 0.5 => format!("{name} {:+.0}", band.gain),
                    _ => (*name).to_owned(),
                },
                17.,
            ))
    });
    div().flex().items_center().gap(px(5.)).children(all).child(here)
}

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

/// How many dB the picture shows up and down. A point further out shows all.
fn reach(app: &MicApp) -> f64 {
    let far = app.eq_far || app.studio.eq.bands.iter().any(|b| b.gain.abs() > NEAR);
    if far { EQ_GAIN.max } else { NEAR }
}

/// The part of the pitches that a point works on, from one to another in Hz.
pub fn reach_of(band: &Band, i: usize) -> [f64; 2] {
    let wide = 2f64.powf((0.5 / band.q.max(0.3)).max(0.35));
    [if i == 0 { 20.0 } else { band.freq / wide }, if i == BANDS.len() - 1 { 20_000.0 } else { band.freq * wide }]
}

/// Plays only what the chosen point works on, during the mic check.
fn listen(app: &MicApp, cx: &mut Context<MicApp>) -> Stateful<Div> {
    let words = "Plays back only the part of your voice that this point works on.";
    if app.muted() || app.state.mic.is_none() {
        return blocked("band-listen", "Hear it alone", "You are not heard now, so there is nothing to play");
    }
    let look = if app.solo { Look::InkChosen } else { Look::Ink };
    button("band-listen", Some("headphones"), "Hear it alone", look, cx, |app, _, cx| {
        app.solo ^= true;
        if app.solo && app.state.check.is_none() {
            app.send(Request::MicCheck(true));
            app.solo_waits = true;
        }
        cx.notify();
    })
    .tooltip(tip(if app.state.check.is_some() { words.to_owned() } else { format!("{words} It starts \"Hear yourself back\": say something first.") }))
}

fn screen(app: &MicApp, on: bool, small: bool, tight: bool, cx: &mut Context<MicApp>) -> Div {
    let bands = app.studio.eq.bands;
    let (before, after) = (app.studio_meters.before.clone(), app.studio_meters.after.clone());
    let (selected, tube, reach) = (app.band, app.tube.clone(), reach(app));
    let usual: Vec<f32> = app.usual.iter().map(|db| spectrum_height(*db).clamp(0.0, 1.0)).collect();
    let known = !usual.is_empty() && !small;
    let mut plot = div()
        .id("equaliser-plot")
        .debug_selector(|| "equaliser-plot".into())
        .size_full()
        .on_drag_move(cx.listener(move |app, event: &DragMoveEvent<Point5>, _, cx| {
            let band = event.drag(cx).0;
            let (at, area) = (event.event.position, event.bounds);
            let across = ((at.x - area.left()) / area.size.width).clamp(0.0, 1.0);
            let up = ((area.bottom() - at.y) / area.size.height).clamp(0.0, 1.0);
            app.edit_band(band, cx, |b| {
                b.freq = EQ_FREQ.value_at(f64::from(across));
                b.gain = snapped((f64::from(up) * 2.0 - 1.0) * reach);
            });
        }))
        .child(
            canvas(|_, _, _| (), move |area, (), window, _| {
                paint_spectra(area, &before, &after, &tube, window);
                if known {
                    paint_line(area, &usual, 1.6, theme::live().opacity(0.55), window);
                }
                paint_curves(area, &bands, on, selected, reach, window)
            })
            .absolute()
            .inset_0(),
        );
    plot = plot.children(crate::editors::rumble(app, tight));
    for (i, band) in bands.iter().enumerate() {
        plot = plot.child(handle(i, band, i == selected, on, tight, reach, cx));
    }
    // Something is only taken out while one of these works.
    let takes = app.studio.on
        && (app.studio.clean.on || app.studio.deess.on || (on && bands.iter().any(|b| b.on && b.gain < 0.0)));
    let gains: &[f64] = if small { &[1.0, 0.0, -1.0] } else { &[1.0, 0.5, 0.0, -0.5, -1.0] };
    Frame {
        keys: match (small, app.studio.on) {
            (true, _) => vec![],
            (_, true) => std::iter::once((theme::live(), if tight { "What apps hear" } else { "What apps hear now, in the green numbers" }.into()))
                .chain(known.then(|| (theme::live().opacity(0.55), if tight { "Usually" } else { "Usually, while you talk" }.into())))
                .chain(on.then(|| (theme::cream(), if tight { "Equaliser" } else { "What the equaliser adds or takes away" }.into())))
                .chain(takes.then(|| (gone(), if tight { "Taken out" } else { "Taken out on this computer" }.into())))
                .collect(),
            _ => vec![(theme::live(), "The plain mic".into())],
        },
        corner: match (small, on) {
            (false, false) => Some("Off: the tone stays as it is".into()),
            _ => None,
        },
        rows: vec![Row {
            left: gains.iter().map(|g| (height(g * reach, reach), format!("{:+.0}", g * reach).replace("+0", "0 dB").into())).collect(),
            right: if small { vec![] } else { level_scale() },
            tints: [Some(theme::cream()), Some(theme::live())],
            height: None,
            plot: Some(plot.into_any_element()),
        }],
        below: pitches(),
    }
    .build()
}

/// Where a gain stands in a picture that shows this much up and down.
fn height(gain: f64, reach: f64) -> f32 {
    (0.5 + gain / (2.0 * reach)) as f32
}

/// No change is where most points belong, so it is easy to land on.
fn snapped(gain: f64) -> f64 {
    if gain.abs() < 0.4 { 0.0 } else { gain }
}

const GRIP: f32 = 24.0;

fn handle(i: usize, band: &Band, selected: bool, on: bool, tight: bool, reach: f64, cx: &mut Context<MicApp>) -> Stateful<Div> {
    let colour = band_colour(i);
    let (freq, gain) = (EQ_FREQ.position(band.freq), height(band.gain, reach));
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
        .top(relative(1.0 - gain))
        .ml(px(-GRIP / 2.))
        .mt(px(-GRIP / 2.))
        .size(px(GRIP))
        .rounded_full()
        .bg(if on && band.on { colour } else { theme::faded(colour) })
        .when(!band.on, |s| s.opacity(0.6))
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
            // Under the point when there is no room over it. In a tight window a long one would cover the next.
            div()
                .absolute()
                .left(px(GRIP / 2. - 72.))
                .w(px(140.))
                .map(|s| if band.gain > reach / 2.0 { s.top(px(GRIP)) } else { s.bottom(px(GRIP)) })
                .flex()
                .justify_center()
                .child(
                    div()
                        .px(px(6.))
                        .py(px(1.))
                        .rounded_sm()
                        .bg(theme::well().opacity(0.82))
                        .whitespace_nowrap()
                        .text_center()
                        .font_family(theme::LABEL)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(px(15.))
                        .line_height(px(18.))
                        .text_color(if selected { theme::text() } else { theme::dim() })
                        .child(if selected && !tight {
                            let what = if band.on { format(&EQ_GAIN, band.gain) } else { "off".into() };
                            format!("{} {what}, {}", BANDS[i].0, format(&EQ_FREQ, band.freq))
                        } else if tight && !selected {
                            BANDS[i].0.to_owned()
                        } else {
                            format!("{} {}", BANDS[i].0, if band.on { format(&EQ_GAIN, band.gain) } else { "off".into() })
                        }),
                ),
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

/// What a step took out of the voice: a cold grey, unlike the points and the line of the equaliser.
fn gone() -> Hsla {
    gpui::rgb(0x7d8894).into()
}

/// How loud a height of the spectrum is.
pub fn level_scale() -> crate::chart::Marks {
    [-20.0, -40.0, -60.0].map(|db: f32| (spectrum_height(db), SharedString::from(format!("{db:.0} dB")))).into()
}

pub fn band_name(i: usize) -> &'static str {
    BANDS[i].0
}

/// The tone from before and the one now, without a scale.
pub fn small_curve(old: Option<[Band; 5]>, new: [Band; 5]) -> Div {
    let line = |bands: Option<[Band; 5]>| bands.map_or_else(|| vec![0.5; 2], |bands| gains(&bands, NEAR));
    let (old, new) = (line(old), line(Some(new)));
    div().child(
        canvas(|_, _, _| (), move |area, (), window, _| {
            paint_line(area, &old, 1.6, theme::text().opacity(0.45), window);
            paint_line(area, &new, 2.4, theme::live(), window);
        })
        .size_full(),
    )
}

/// The same with its scale on it.
pub fn marked_curve(bands: [Band; 5]) -> Div {
    let words = |text: String| div().absolute().text_size(px(12.)).line_height(px(14.)).text_color(theme::dim()).child(text);
    let plot = small_curve(None, bands)
        .relative()
        .flex_1()
        .min_h_0()
        .child(div().absolute().left_0().right_0().top(relative(0.5)).h(px(1.)).bg(theme::line()))
        .child(words(format!("+{NEAR:.0} dB")).left_0().top_0())
        .child(words(format!("-{NEAR:.0} dB")).left_0().bottom_0());
    let below = [(100.0, "100 Hz"), (1000.0, "1 kHz"), (8000.0, "8 kHz")]
        .map(|(freq, name)| words(name.into()).left(relative(EQ_FREQ.position(freq) as f32)).ml(px(-16.)));
    div().flex().flex_col().gap_1().child(plot).child(div().relative().flex_none().h(px(14.)).children(below))
}

/// What a whole sound does to every pitch of a take, in dB, as [`xdm100_core::compare::Heard::tone`] has it.
pub fn tone_curve(tone: &[f32]) -> Div {
    let heights: Vec<f32> = tone.iter().map(|db| height(f64::from(*db), EQ_GAIN.max).clamp(0.02, 0.98)).collect();
    let level = vec![0.5; 2];
    div().child(
        canvas(|_, _, _| (), move |area, (), window, _| {
            paint_line(area, &level, 1.6, theme::text().opacity(0.45), window);
            paint_line(area, &heights, 2.4, theme::live(), window);
        })
        .size_full(),
    )
}

/// The curve of all points as heights, for a small mark.
pub fn curve_of(bands: &[Band; 5]) -> Vec<f32> {
    gains(bands, EQ_GAIN.max).into_iter().step_by(4).collect()
}

/// What points do to every pitch, as heights in the picture.
fn gains(bands: &[Band], reach: f64) -> Vec<f32> {
    (0..SPECTRUM * 2 - 1)
        .map(|half| {
            let (low, high) = (spectrum_freq(half / 2), spectrum_freq(half.div_ceil(2)));
            let freq = (low * high).sqrt();
            let sum: f64 = bands.iter().map(|b| b.gain_at(freq, RATE)).sum();
            height(sum, reach).clamp(0.0, 1.0)
        })
        .collect()
}

/// Levels as light, behind everything else on the screen.
pub fn paint_spectra(area: Bounds<Pixels>, before: &[f32], after: &[f32], tube: &Shared<Screen>, window: &mut Window) {
    // The tube reaches to the edge of the screen, the scale does not.
    let heights = |levels: &[f32]| levels.iter().map(|db| spectrum_height(*db)).collect::<Vec<_>>();
    let colours = [gone(), theme::live(), theme::paint(7)].map(light::rgb);
    light::paint_tube(area, &heights(before), &heights(after), colours, tube, window);
}

/// Where a level in dB stands on the screen, from 0 to 1.
pub fn spectrum_height(db: f32) -> f32 {
    (db - FLOOR) / (CEILING - FLOOR)
}

pub fn paint_pitches(area: Bounds<Pixels>, window: &mut Window) {
    for freq in PITCHES {
        let x = area.left() + area.size.width * EQ_FREQ.position(freq) as f32;
        window.paint_quad(fill(
            Bounds::new(point(x, area.top()), size(px(1.), area.size.height)),
            theme::line().opacity(0.45),
        ));
    }
}

fn paint_curves(area: Bounds<Pixels>, bands: &[Band; 5], on: bool, selected: usize, reach: f64, window: &mut Window) {
    paint_pitches(area, window);
    for gain in [-0.5, 0.0, 0.5] {
        let y = area.bottom() - area.size.height * height(gain * reach, reach);
        let strength = if gain == 0.0 { 1.0 } else { 0.45 };
        window.paint_quad(fill(
            Bounds::new(point(area.left(), y), size(area.size.width, px(1.))),
            theme::line().opacity(strength),
        ));
    }
    let strength = if on { 1.0 } else { 0.45 };
    paint_area(area, &gains(&bands[selected..=selected], reach), 0.5, band_colour(selected).opacity(0.42 * strength), window);
    // What the chosen point does by itself, and a stem from every point to the line they make together.
    paint_line(area, &gains(&bands[selected..=selected], reach), 2.4, band_colour(selected).opacity(0.9 * strength), window);
    for (i, band) in bands.iter().enumerate().filter(|(_, b)| b.on) {
        let sum = bands.iter().map(|b| b.gain_at(band.freq, RATE)).sum();
        let [own, all] = [band.gain, sum].map(|gain| area.bottom() - area.size.height * height(gain, reach).clamp(0.0, 1.0));
        let x = area.left() + area.size.width * EQ_FREQ.position(band.freq) as f32;
        window.paint_quad(fill(Bounds::new(point(x - px(0.75), own.min(all)), size(px(1.5), (own - all).abs())), band_colour(i).opacity(0.8 * strength)));
    }
    let whole = gains(bands, reach);
    paint_line(area, &whole, 9.0, theme::cream().opacity(0.10 * strength), window);
    paint_line(area, &whole, 5.0, theme::cream().opacity(0.16 * strength), window);
    paint_line(area, &whole, 2.4, theme::cream().opacity(strength), window);
}
