//! The open step on the Sound page: a live picture that can be dragged, its dials, and settings to
//! start from.
use crate::{
    app::MicApp,
    controls::{
        Control, Look, about, button, dial, format, lamp, needle, note, on_plate, plate, swing, tip, title, toggle,
    },
    history::{self, FLOOR, View, level_height},
    light, mic_view,
    sound_view::Step,
    studio_view::{self, Module},
    theme,
};
use gpui::{
    Bounds, Context, Div, DragMoveEvent, Empty, Hsla, MouseButton, Pixels, Point, Role, SharedString, Stateful,
    Window, canvas, div, fill, point, prelude::*, px, relative, size,
};
use xdm100_core::{
    mixer::Source,
    settings::Param::{self, *},
    studio::EQ_FREQ,
};

/// Settings to start from: a name, when to pick it, and the dials.
type Start = (&'static str, &'static str, &'static [(Param, f64)]);

struct Face {
    about: &'static str,
    dials: &'static [Param],
    starts: &'static [Start],
}

fn face_of(step: Step) -> Face {
    match step {
        Step::Gate => Face {
            about: "Turns the mic down while you are not talking, so keyboards and fans stay out.",
            dials: &[GateThreshold, GateRange, GateAttack, GateHold, GateRelease, GateHysteresis],
            starts: &[
                ("Gentle", "Only softens the room between words. Hard to notice.", &[
                    (GateThreshold, -46.0), (GateRange, 9.0), (GateAttack, 5.0), (GateHold, 200.0), (GateRelease, 350.0), (GateHysteresis, 30.0),
                ]),
                ("Keyboard", "For a loud keyboard beside the mic.", &[
                    (GateThreshold, -36.0), (GateRange, 22.0), (GateAttack, 2.0), (GateHold, 150.0), (GateRelease, 200.0), (GateHysteresis, 35.0),
                ]),
                ("Silence", "Nothing at all between words.", &[
                    (GateThreshold, -38.0), (GateRange, 60.0), (GateAttack, 2.0), (GateHold, 250.0), (GateRelease, 300.0), (GateHysteresis, 40.0),
                ]),
            ],
        },
        Step::Compressor => Face {
            about: "Evens out your voice: quiet words come up, loud ones come down.",
            dials: &[CompressorThreshold, CompressorRatio, CompressorAttack, CompressorRelease, CompressorGain],
            starts: &[
                ("Gentle", "Only catches the loudest words.", &[
                    (CompressorThreshold, -18.0), (CompressorRatio, 2.0), (CompressorAttack, 5.0), (CompressorRelease, 120.0), (CompressorGain, 1.0),
                ]),
                ("Calls", "Every word easy to follow, still natural.", &[
                    (CompressorThreshold, -22.0), (CompressorRatio, 3.0), (CompressorAttack, 5.0), (CompressorRelease, 120.0), (CompressorGain, 2.0),
                ]),
                ("Radio", "Close and dense, like a presenter.", &[
                    (CompressorThreshold, -30.0), (CompressorRatio, 4.0), (CompressorAttack, 2.0), (CompressorRelease, 80.0), (CompressorGain, 5.0),
                ]),
            ],
        },
        Step::Exciter => Face {
            about: "Adds new high tones made from your own voice, so words are crisp and easy to follow.",
            dials: &[ExciterMix, ExciterTune],
            starts: &[
                ("A touch", "You notice it only when it is gone.", &[(ExciterMix, 25.0), (ExciterTune, 3500.0)]),
                ("Crisp", "Clear edges on every word.", &[(ExciterMix, 50.0), (ExciterTune, 3000.0)]),
                ("Airy", "Only the very top, like a studio mic.", &[(ExciterMix, 60.0), (ExciterTune, 5000.0)]),
            ],
        },
        Step::BigBottom => Face {
            about: "Adds weight under your voice, like a radio presenter close to the mic.",
            dials: &[BigBottomDrive, BigBottomTune],
            starts: &[
                ("A touch", "A little fuller, safe on every call.", &[(BigBottomDrive, 25.0), (BigBottomTune, 90.0)]),
                ("Warm", "For a thin or bright voice.", &[(BigBottomDrive, 45.0), (BigBottomTune, 140.0)]),
                ("Radio", "Deep and heavy. Small speakers do not play it.", &[(BigBottomDrive, 80.0), (BigBottomTune, 80.0)]),
            ],
        },
        _ => Face { about: "", dials: &[], starts: &[] },
    }
}

pub fn render(app: &MicApp, window: &Window, cx: &mut Context<MicApp>) -> Div {
    let xdm = app.sound_of == Source::Xdm100;
    let step = if xdm || app.step.effect().is_some() { app.step } else { Step::Compressor };
    match step {
        Step::Gate | Step::Compressor | Step::Exciter | Step::BigBottom => inside(app, step, window, cx),
        Step::Clean => one_dial(app, step, Module::Clean, cx),
        Step::Deess => one_dial(app, step, Module::Deess, cx),
        Step::Steady => one_dial(app, step, Module::Steady, cx),
        Step::Equaliser => {
            sheet(app, step, "Shapes the tone. Drag a point up for more of it, down for less.", None, cx)
                .child(studio_view::equaliser(app, cx).flex_1().min_h_0())
        }
        Step::Effects => mic_view::pedals(app, cx),
        Step::Out => out(app, cx),
    }
}

/// The painted plate every editor sits on, with its name, what it does and its switch.
fn sheet(app: &MicApp, step: Step, words: &'static str, meter: Option<Div>, cx: &mut Context<MicApp>) -> Div {
    let on = step.is_on(app);
    let colour = if on { step.colour() } else { theme::faded(step.colour()) };
    let id: SharedString = format!("{}-here", step.id()).into();
    plate(colour).px(px(22.)).pt(px(14.)).pb(px(14.)).gap_3().child(
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_4()
            .min_h(px(50.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(title(step.name(), 28.))
                    .child(about(words)),
            )
            .children(meter.map(|m| div().id("meter").flex_none().tooltip(tip("How many dB it changes your level now.")).child(m)))
            .child(
                toggle(id, if on { "On" } else { "Off" }, on, on_plate(), cx, move |app, cx| step.flip(app, cx)),
            ),
    )
}

fn inside(app: &MicApp, step: Step, window: &Window, cx: &mut Context<MicApp>) -> Div {
    let face = face_of(step);
    let on = step.is_on(app);
    let in_mic = app.sound_of == Source::Xdm100;
    let effect = step.effect().expect("a step inside the mic");
    let old = in_mic && app.firmware().is_some_and(|f| !f.can_set(effect));
    let levels = matches!(step, Step::Gate | Step::Compressor);
    let taken = match step {
        Step::Gate => app.needles.gate,
        _ => app.needles.compressor,
    };
    let meter = (levels && in_mic).then(|| needle(on.then_some(taken)));
    let wide = f32::from(window.viewport_size().width) > 1300.0;
    let picture = if levels {
        div()
            .flex()
            .flex_1()
            .min_h(px(150.))
            .gap_3()
            .child(levels_plot(app, step, cx).flex_1().min_w_0())
            .when(wide, |s| s.child(rule_plot(app, step).w(px(250.)).flex_none()))
            .into_any_element()
    } else {
        tone_plot(app, step, cx).flex_1().min_h(px(150.)).into_any_element()
    };
    let sound = app.sound();
    let mut dials = div().flex().flex_wrap().items_center().gap_x_2();
    let diameter = if face.dials.len() < 3 || f32::from(window.viewport_size().width) > 1700.0 { 84. } else { 68. };
    for &param in face.dials {
        dials = dials.child(dial(Control::Param(param), Some(sound.get(param)), diameter, on_plate().lit(on), cx));
    }
    sheet(app, step, face.about, meter, cx)
        .child(picture)
        .child(
            div()
                .flex()
                .flex_none()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_3()
                .child(dials)
                .child(starts(app, step, face.starts, cx)),
        )
        .when(old, |s| {
            s.child(about("These dials reach other apps after the firmware update. Until then they work in the mixer and in recordings."))
        })
}

fn starts(app: &MicApp, step: Step, starts: &'static [Start], cx: &mut Context<MicApp>) -> Div {
    let sound = app.sound();
    let effect = step.effect();
    let buttons: Vec<_> = starts
        .iter()
        .map(|(name, words, dials)| {
            let same = dials.iter().all(|(param, value)| (sound.get(*param) - value).abs() < 0.01);
            let id = format!("start-{}", name.to_lowercase().replace(' ', "-"));
            button(id, None, *name, if same { Look::InkChosen } else { Look::Ink }, cx, move |app, _, cx| {
                app.edit_sound(cx, |s| {
                    for (param, value) in *dials {
                        s.set(*param, *value);
                    }
                    s.enabled.extend(effect);
                })
            })
            .tooltip(tip(*words))
        })
        .collect();
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(about("Start from"))
        .child(div().flex().flex_wrap().gap_2().children(buttons))
}

fn one_dial(app: &MicApp, step: Step, module: Module, cx: &mut Context<MicApp>) -> Div {
    let on = step.is_on(app);
    let amount = module.read(&app.studio).amount;
    let (words, meter, parts): (_, _, [(&str, &str, f64); 3]) = match module {
        Module::Clean => (
            "Takes out fans, keyboards and traffic, also while you talk.",
            needle(on.then_some(app.needles.clean)),
            [("A little", "For a quiet room.", 35.0), ("Normal", "For an office or a fan.", 60.0), ("All of it", "For a very noisy place. Your voice can get thinner.", 100.0)],
        ),
        Module::Deess => (
            "Softens sharp S and T sounds. The red shows each one it catches.",
            needle(on.then_some(app.needles.deess)),
            [("A little", "Only the sharpest.", 35.0), ("Normal", "For most voices.", 60.0), ("Strong", "For a very sharp S.", 90.0)],
        ),
        Module::Steady => (
            "Keeps you at one loudness when you lean back or turn away.",
            swing(on.then_some(app.needles.steady)),
            [("A little", "Keeps most of your own ups and downs.", 40.0), ("Normal", "Even, still lively.", 70.0), ("Strong", "The same loudness all the time.", 100.0)],
        ),
    };
    let choices: Vec<_> = parts
        .into_iter()
        .map(|(name, words, to)| {
            let id = format!("start-{}", name.to_lowercase().replace(' ', "-"));
            let look = if (amount - to).abs() < 0.5 { Look::InkChosen } else { Look::Ink };
            button(id, None, name, look, cx, move |app, _, cx| {
                app.edit_studio(cx, |s| {
                    studio_view::switch(s, |s| module.of(s).on = true);
                    module.of(s).amount = to;
                })
            })
            .tooltip(tip(words))
        })
        .collect();
    let gate_too = module == Module::Clean && on && Step::Gate.is_on(app);
    let voice = app.studio_meters.voice > 0.5;
    sheet(app, step, words, Some(meter), cx)
        .child(levels_plot(app, step, cx).flex_1().min_h(px(150.)))
        .child(
            div()
                .flex()
                .flex_none()
                .flex_wrap()
                .items_center()
                .gap_5()
                .child(dial(Control::Studio(module), Some(amount), 92., on_plate().lit(on), cx))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(about("Start from"))
                        .child(div().flex().flex_wrap().gap_2().children(choices)),
                )
                .when(module == Module::Clean && on, |s| {
                    s.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(lamp(voice, theme::live(), 13.))
                            .child(about(if voice { "Hears a voice" } else { "Hears no voice" })),
                    )
                }),
        )
        .when(gate_too, |s| {
            s.child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(about("The noise gate is on too. You need only one of the two."))
                    .child(button("gate-off", None, "Turn off the gate", Look::Ink, cx, |app, _, cx| Step::Gate.flip(app, cx))),
            )
        })
}

/// A dark screen set into a plate.
fn screen() -> Div {
    div().relative().rounded_md().overflow_hidden().bg(theme::well()).border_2().border_color(theme::ink())
}

fn mark(text: impl Into<SharedString>) -> Div {
    div().absolute().text_size(px(12.)).line_height(px(14.)).text_color(theme::dim()).child(text.into())
}

fn key(colour: Hsla, words: &'static str) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .child(div().w(px(14.)).h(px(7.)).rounded_sm().bg(colour))
        .child(div().text_size(px(12.5)).line_height(px(14.)).text_color(theme::text()).child(words))
}

/// The names of the colours, over the bottom of a screen.
fn keys<const N: usize>(keys: [(Hsla, &'static str); N]) -> Div {
    div()
        .absolute()
        .left(px(44.))
        .bottom(px(6.))
        .px_2()
        .py(px(3.))
        .rounded_sm()
        .bg(theme::well().opacity(0.75))
        .flex()
        .flex_wrap()
        .gap_x_4()
        .children(keys.map(|(colour, words)| key(colour, words)))
}

/// A threshold being dragged over the levels.
struct Line(Param);

/// The last seconds, scrolling by, and what this step takes off.
fn levels_plot(app: &MicApp, step: Step, cx: &mut Context<MicApp>) -> Stateful<Div> {
    let colour = step.colour();
    let view = |levels, change| View { levels, change, colour, both_ways: step == Step::Steady };
    let view = match step {
        Step::Gate => view(|r| r.gate.unwrap_or([r.input; 2]), |r| r.gate.map_or(0.0, |[a, b]| if a < FLOOR { 0.0 } else { (b - a).min(0.0) })),
        Step::Compressor => view(
            |r| r.compressor.unwrap_or([r.input; 2]),
            |r| r.compressor.map_or(0.0, |[a, b]| if a < FLOOR { 0.0 } else { (b - a).min(0.0) }),
        ),
        Step::Clean => view(|r| r.studio, |r| -r.clean),
        Step::Deess => view(|r| r.studio, |r| -r.deess),
        _ => view(|r| r.studio, |r| r.steady),
    };
    let threshold = match step {
        Step::Gate => Some((GateThreshold, "Closes below")),
        Step::Compressor => Some((CompressorThreshold, "Turns down above")),
        _ => None,
    };
    let change = match step {
        Step::Steady => "Turned up or down",
        Step::Clean => "Noise taken out",
        _ => "Turned down",
    };
    // The computer measures the voice before and after its four steps together.
    let after = if step.effect().is_some() { "After this step" } else { "After all steps" };
    let history = app.history.clone();
    screen()
        .id("levels")
        .debug_selector(|| "levels".into())
        .role(Role::Image)
        .aria_label("How loud you were over the last 8 seconds, before and after this step")
        .on_drag_move(cx.listener(|app, event: &DragMoveEvent<Line>, _, cx| {
            let param = event.drag(cx).0;
            let up = (event.bounds.bottom() - event.event.position.y) / event.bounds.size.height;
            let spec = param.spec();
            let to = f64::from(FLOOR * (1.0 - up)).clamp(spec.min, spec.max);
            app.turn_to(Control::Param(param), spec.position(to) as f32, cx);
        }))
        .child(
            canvas(|_, _, _| (), move |area, (), window, _| history::paint(area, &history.borrow(), &view, window))
                .absolute()
                .inset_0(),
        )
        .children([-12.0, -24.0, -36.0, -48.0, -60.0].map(|db| {
            mark(format!("{db:.0}")).left(px(6.)).top(relative(1.0 - level_height(db))).mt(px(1.))
        }))
        .child(mark("0 dB").left(px(6.)).top(px(2.)))
        .child(mark("now").right(px(6.)).bottom(px(6.)))
        .child(keys([(theme::text().opacity(0.45), "Your voice"), (colour, after), (theme::red(), change)]))
        .children(threshold.map(|(param, words)| {
            let value = app.sound().get(param);
            div()
                .id("threshold")
                .debug_selector(|| "threshold".into())
                .absolute()
                .left_0()
                .right_0()
                .top(relative(1.0 - level_height(value as f32)))
                .mt(px(-9.))
                .h(px(18.))
                .flex()
                .items_center()
                .cursor_ns_resize()
                .on_mouse_down(MouseButton::Left, |_, _, _| {})
                .on_drag(Line(param), |_, _, _, cx| cx.new(|_| Empty))
                .tooltip(tip("Drag this line up or down"))
                .child(div().flex_1().h(px(2.)).bg(theme::glow()))
                .child(
                    div()
                        .px_2()
                        .rounded_sm()
                        .bg(theme::glow())
                        .text_color(theme::ink())
                        .text_size(px(12.5))
                        .line_height(px(17.))
                        .child(format!("{words} {}", format(&param.spec(), value))),
                )
                .child(div().w(px(40.)).h(px(2.)).bg(theme::glow()))
        }))
}

/// The rule that a gate or a compressor follows, with the voice as a ball on it.
fn rule_plot(app: &MicApp, step: Step) -> Stateful<Div> {
    let sound = app.sound();
    let get = |p: Param| sound.get(p) as f32;
    let (threshold, ratio, gain, range) =
        (if step == Step::Gate { get(GateThreshold) } else { get(CompressorThreshold) }, get(CompressorRatio), get(CompressorGain), get(GateRange));
    let gate = step == Step::Gate;
    let out = move |db: f32| match db {
        _ if gate && db < threshold => db - range,
        _ if gate => db,
        _ if db > threshold => threshold + (db - threshold) / ratio + gain,
        _ => db + gain,
    };
    let now = if gate { &app.gate } else { &app.compressor };
    let (now, colour) = (Some([now[0].level, now[1].level]), step.colour());
    screen()
        .id("rule")
        .tooltip(tip("Along: how loud you are. Up: how loud it leaves this step. The thin line is no change."))
        .child(
            canvas(|_, _, _| (), move |area, (), window, _| history::paint_rule(area, out, now, colour, window))
                .absolute()
                .inset_0(),
        )
        .child(mark("Out").left(px(6.)).top(px(4.)))
        .child(mark("In").right(px(6.)).bottom(px(4.)))

}

struct Tone;

/// The live spectrum, with the part that the step adds to. The point sets how much and from where.
fn tone_plot(app: &MicApp, step: Step, cx: &mut Context<MicApp>) -> Stateful<Div> {
    let (amount, tune) =
        if step == Step::Exciter { (ExciterMix, ExciterTune) } else { (BigBottomDrive, BigBottomTune) };
    let sound = app.sound();
    let (part, freq) = (sound.get(amount) as f32 / 100.0, sound.get(tune));
    let at = EQ_FREQ.position(freq) as f32;
    let (levels, tube, colour) = (app.studio_meters.before.clone(), app.tube.clone(), step.colour());
    let high = step == Step::Exciter;
    screen()
        .id("tone")
        .debug_selector(|| "tone".into())
        .on_drag_move(cx.listener(move |app, event: &DragMoveEvent<Tone>, _, cx| {
            let (at, area) = (event.event.position, event.bounds);
            let across = ((at.x - area.left()) / area.size.width).clamp(0.0, 1.0);
            let up = ((area.bottom() - at.y) / area.size.height).clamp(0.0, 1.0);
            app.edit_sound(cx, |s| {
                s.set(tune, EQ_FREQ.value_at(f64::from(across)));
                s.set(amount, f64::from(up) * 100.0);
            });
        }))
        .child(
            canvas(|_, _, _| (), move |area, (), window, _| {
                studio_view::paint_spectra(area, &levels, &levels, &tube, window);
                paint_added(area, at, part, high, colour, window);
            })
            .absolute()
            .inset_0(),
        )
        .children([50., 100., 200., 500., 1000., 2000., 5000., 10_000.].map(|freq: f64| {
            let name = if freq < 1000. { format!("{freq:.0} Hz") } else { format!("{:.0} kHz", freq / 1000.) };
            mark(name).left(relative(EQ_FREQ.position(freq) as f32)).bottom(px(4.)).ml(px(3.))
        }))
        .child(
            div()
                .id("tone-point")
                .debug_selector(|| "tone-point".into())
                .role(Role::Slider)
                .aria_label(if high { "Sparkle" } else { "Weight" })
                .aria_value(format!("{:.0}% from {freq:.0} Hz", part * 100.0))
                .absolute()
                .left(relative(at))
                .top(relative(1.0 - part))
                .ml(px(-13.))
                .mt(px(-13.))
                .size(px(26.))
                .rounded_full()
                .bg(colour)
                .border_2()
                .border_color(theme::text())
                .cursor_grab()
                .on_mouse_down(MouseButton::Left, |_, _, _| {})
                .on_drag(Tone, |_, _, _, cx| cx.new(|_| Empty))
                .tooltip(tip("Drag up for more of it, and sideways for where it starts")),
        )
        .child(
            div()
                .absolute()
                .top(px(8.))
                .map(|s| if high { s.left(px(10.)) } else { s.right(px(10.)) })
                .px_2()
                .py(px(3.))
                .rounded_sm()
                .bg(theme::well().opacity(0.75))
                .flex()
                .gap_4()
                .child(key(theme::live(), "Your voice now"))
                .child(key(colour, if high { "Where sparkle is added" } else { "Where weight is added" })),
        )
}

fn paint_added(area: Bounds<Pixels>, at: f32, part: f32, high: bool, colour: Hsla, window: &mut Window) {
    const COUNT: usize = 96;
    // Full on the far side of the point, and gone about an octave before it.
    let shape = |x: f32| {
        let away = if high { x - at } else { at - x };
        light::smooth(-0.13, 0.05, away) * part
    };
    let place = |i: usize| -> Point<Pixels> {
        let x = i as f32 / COUNT as f32;
        point(area.left() + area.size.width * x, area.bottom() - area.size.height * shape(x))
    };
    let line: Vec<_> = (0..=COUNT).map(place).collect();
    let mut path = gpui::PathBuilder::fill();
    path.move_to(point(area.left(), area.bottom()));
    line.iter().for_each(|p| path.line_to(*p));
    path.line_to(point(area.right(), area.bottom()));
    path.close();
    if let Ok(path) = path.build() {
        window.paint_path(path, colour.opacity(0.30));
    }
    history::stroke(&line, 6.0, colour.opacity(0.2), window);
    history::stroke(&line, 2.4, colour, window);
    let x = area.left() + area.size.width * at;
    window.paint_quad(fill(Bounds::new(point(x, area.top()), size(px(1.), area.size.height)), colour.opacity(0.5)));
}

/// The voice as every program gets it, as a landscape that grows while you talk.
pub fn voice(app: &MicApp) -> Div {
    let (land, clock, ground) = (app.live_land.clone(), app.clock(), [0.070, 0.063, 0.058]);
    div()
        .relative()
        .rounded_lg()
        .overflow_hidden()
        .bg(theme::well())
        .child(
            canvas(|_, _, _| (), move |area, (), window, _| land.borrow_mut().paint(area, clock, ground, window))
                .absolute()
                .inset_0(),
        )
        .child(
            div()
                .absolute()
                .top(px(14.))
                .left(px(18.))
                .child(title("Your voice, as every app gets it", 21.))
                .child(note("Newest on the right. Low notes at the back, S sounds in front, loud is high.")),
        )
}

fn out(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    let to = |page| move |app: &mut MicApp, _: &mut Window, cx: &mut Context<MicApp>| app.open_page(page, cx);
    let peak = app.trail.borrow().now();
    div()
        .flex()
        .flex_col()
        .rounded_lg()
        .overflow_hidden()
        .bg(theme::panel())
        .child(voice(app).flex_1().min_h(px(240.)).rounded_none())
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_between()
                .gap_3()
                .p_4()
                .child(div().flex().items_center().gap_3().child(lamp(peak > 0.12, theme::live(), 14.)).child(note(match app.state.listeners.len() {
                    0 => "No app listens now. This is what one would hear.",
                    _ => "What each app gets is on the right.",
                })))
                .child(
                    button("record-sample", Some("audio-waveform"), "Study your voice", Look::Quiet, cx, to(crate::app::Page::Voice))
                        .tooltip(tip("Opens a recording as a landscape, with what it says about your voice, and other sounds to try on it.")),
                ),
        )
}
