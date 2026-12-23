//! The top of the Mic page: the microphone lit by the voice, the voice as light on its way to the
//! apps, the mic check, and a stop for each thing that changes the sound.
use crate::{
    app::{MicApp, Stage},
    controls::{Look, blocked, button, lamp, on_rack, tip, title, toggle},
    light::{self, Screen, Way, picture},
    mic_view::{RACK, name_of},
    recordings_view::muted_warning,
    studio_view, theme, tune_view,
    voice::Pedal,
};
use gpui::{
    Context, Div, Hsla, ObjectFit, RenderImage, Role, SharedString, Toggled, Window, canvas, div,
    img, prelude::*, px,
};
use image::{RgbaImage, imageops};
use std::{cell::RefCell, collections::HashMap, rc::Rc, sync::Arc};
use xdm100_core::{
    ipc::{CheckPhase, Request},
    studio::Tune,
};

const TALL: f32 = 304.0;
/// Where the middle of the mic's body is, as a part of the height.
const MIDDLE: f32 = 0.415;
const EDGE: f32 = 14.0;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Layer {
    Body,
    /// Light from inside the grille.
    Voice,
    /// The ring at the back.
    Ring,
}

/// A layer of the picture that `examples/bake_mic.rs` renders, at the size it is shown.
fn layer(kind: Layer, colour: Hsla, width: u32) -> Arc<RenderImage> {
    type Kept = HashMap<(Layer, u32, u32), Arc<RenderImage>>;
    thread_local!(static KEPT: RefCell<Kept> = RefCell::default());
    let [r, g, b] = light::rgb(colour).map(|v| (v * 255.0) as u8);
    let key = u32::from_be_bytes([0, r, g, b]);
    KEPT.with_borrow_mut(|kept| {
        kept.entry((kind, key, width))
            .or_insert_with(|| {
                let bytes: &[u8] = match kind {
                    Layer::Body => include_bytes!("../assets/mic/body.png"),
                    Layer::Voice => include_bytes!("../assets/mic/voice.png"),
                    Layer::Ring => include_bytes!("../assets/mic/ring.png"),
                };
                let full = image::load_from_memory(bytes).expect("a built-in picture").into_rgba8();
                let height = width * full.height() / full.width();
                let mut small: RgbaImage = imageops::resize(&full, width, height, imageops::FilterType::Triangle);
                for point in small.pixels_mut() {
                    let [pr, pg, pb, a] = point.0;
                    point.0 = if kind == Layer::Body { [pb, pg, pr, a] } else { [b, g, r, a] };
                }
                picture(width, height, small.into_raw())
            })
            .clone()
    })
}

/// The microphone by itself, for other pages.
pub fn portrait(width: f32, ring: Option<Hsla>, window: &Window) -> Div {
    let fine = (width * window.scale_factor()).round() as u32;
    let shown = |layer| img(layer).absolute().inset_0().size_full().object_fit(ObjectFit::Fill);
    div()
        .relative()
        .flex_none()
        .w(px(width))
        .h(px(width * 533.0 / 640.0))
        .child(shown(layer(Layer::Body, theme::text(), fine)))
        .children(ring.map(|colour| shown(layer(Layer::Ring, colour, fine))))
}

struct Stop {
    stage: Stage,
    name: &'static str,
    colour: Hsla,
    on: bool,
    detail: String,
}

/// What each stop does to the voice now.
fn stops(app: &MicApp) -> [Stop; 4] {
    let list = |names: Vec<&'static str>, none: &'static str| {
        (!names.is_empty(), if names.is_empty() { none.to_owned() } else { names.join(", ") })
    };
    let sound = &app.settings.sound;
    let inside = RACK.into_iter().filter(|e| sound.enabled.contains(e)).map(name_of).collect();
    let effects = Pedal::ALL
        .into_iter()
        .filter(|p| p.is_on(&app.mixer.voice))
        .map(Pedal::label)
        .collect();
    let mut apps: Vec<_> = app.state.listeners.iter().map(|l| l.name.clone()).collect();
    apps.dedup();
    let stop = |stage, name, colour, (on, detail)| Stop { stage, name, colour, on, detail };
    [
        stop(Stage::Mic, "Inside the mic", theme::cream(), list(inside, "Plain")),
        stop(Stage::Studio, "Studio sound", theme::paint(7), list(studio_view::running(&app.studio), "Off")),
        stop(Stage::Effects, "Voice effects", theme::phones(), list(effects, "None")),
        stop(
            Stage::Apps,
            "Apps",
            theme::live(),
            (!apps.is_empty(), if apps.is_empty() { "None is listening".into() } else { apps.join(", ") }),
        ),
    ]
}

pub fn render(app: &MicApp, window: &Window, cx: &mut Context<MicApp>) -> Div {
    let width = f32::from(window.viewport_size().width);
    // In a narrow window the mic stands half outside, to make room for the stops.
    let mic = 366.0;
    let narrow = width < 1000.;
    let aside = if narrow { 176.0 } else { 8.0 };
    let left = mic - aside - 6.0;
    let there = app.state.mic.is_some();
    let muted = app.state.mic.as_ref().is_some_and(|m| m.muted);
    let listens = matches!(app.state.tune, Some(Tune::Quiet { .. } | Tune::Speak { .. }));
    let stops = stops(app);
    let mut colours = stops.each_ref().map(|s| s.on.then(|| light::rgb(s.colour)));
    colours[0] = Some(light::rgb(theme::glow()));
    let (effects, apps) = (stops[2].on, app.state.listeners.len());
    let (trail, screen, clock) = (app.trail.clone(), app.way.clone(), app.clock());
    let loud = if there && !muted { app.trail.borrow().now() } else { 0.0 };
    let shown = |layer: Arc<RenderImage>, strength: f32| {
        img(layer).absolute().inset_0().size_full().object_fit(ObjectFit::Fill).opacity(strength)
    };
    let fine = (mic * window.scale_factor()).round() as u32;
    let ring = if muted { theme::red() } else { theme::live() };
    let mic_height = mic * 533.0 / 640.0;
    div()
        .relative()
        .h(px(TALL))
        .rounded_lg()
        .overflow_hidden()
        .bg(theme::well())
        .child(
            canvas(|_, _, _| (), move |area, (), window, _| {
                let wide = f32::from(area.size.width);
                let step = (wide - EDGE - left) / 4.0;
                let way = Way {
                    start: (mic * 0.915 - aside) / wide,
                    gates: [1.0, 2.0, 3.0].map(|i| (left + step * i - 5.0) / wide),
                    colours,
                    effects,
                    apps,
                    live: there && !muted,
                    swing: 0.265,
                    ground: [0.070, 0.063, 0.058],
                };
                light::paint_way(area, MIDDLE, &way, &trail.borrow(), clock, &screen, window);
            })
            .absolute()
            .inset_0(),
        )
        .child(
            div()
                .absolute()
                .left(px(-aside))
                .top(px(TALL * MIDDLE - mic_height * 0.412))
                .w(px(mic))
                .h(px(mic_height))
                .when(!there, |s| s.opacity(0.4))
                .child(shown(layer(Layer::Body, theme::text(), fine), 1.0))
                .child(shown(layer(Layer::Voice, theme::glow(), fine), (loud * 1.15).min(1.0)))
                .when(there, |s| s.child(shown(layer(Layer::Ring, ring, fine), 0.75 + 0.25 * loud))),
        )
        .child(
            div()
                .absolute()
                .left(px(left))
                .right(px(EDGE))
                .top(px(12.))
                .when(!listens, |s| s.child(mic_check(app, cx))),
        )
        .child(
            div()
                .absolute()
                .left(px(left))
                .right(px(EDGE - 10.))
                .bottom(px(EDGE))
                .flex()
                .children(stops.into_iter().enumerate().map(|(i, s)| tab(app, i, s, narrow, cx))),
        )
}

fn tab(app: &MicApp, i: usize, stop: Stop, narrow: bool, cx: &mut Context<MicApp>) -> Div {
    let Stop { stage, name, colour, on, detail } = stop;
    let open = app.stage == stage;
    let id = format!("stage-{i}");
    div().flex_1().min_w_0().pr(px(10.)).child(
        div()
            .id(SharedString::from(id.clone()))
            .debug_selector(move || id)
            .role(Role::Tab)
            .aria_label(name)
            .aria_toggled(if open { Toggled::True } else { Toggled::False })
            .tab_index(0)
            .flex()
            .items_center()
            .map(|s| if narrow { s.gap_2().px_2() } else { s.gap_3().px_3() })
            .h(px(56.))
            .rounded_md()
            .cursor_pointer()
            .border_1()
            .border_color(if open { colour } else { theme::text().opacity(0.14) })
            .bg(if open { colour } else { theme::panel().opacity(0.82) })
            .text_color(if open { theme::ink() } else { theme::text() })
            .when(!open, |s| s.hover(|s| s.bg(theme::raised()).border_color(colour)))
            .focus_visible(|s| s.border_2().border_color(theme::text()))
            .on_click(cx.listener(move |app, _, _, cx| {
                app.stage = stage;
                cx.notify();
            }))
            .child(lamp(on, theme::red(), if narrow { 9. } else { 13. }))
            .child(
                div()
                    .min_w_0()
                    .child(title(name, if narrow { 17. } else { 20. }).truncate())
                    .child(
                        div()
                            .text_size(px(13.5))
                            .line_height(px(17.))
                            .truncate()
                            .when(!open, |s| s.text_color(theme::dim()))
                            .child(detail),
                    ),
            ),
    )
}

/// Plays back what was said, again and again, while the dials are being turned.
fn mic_check(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    let row = div().flex().flex_wrap().items_center().gap_4();
    let small = |text: String| {
        div().text_size(px(14.)).line_height(px(18.)).text_color(theme::text().opacity(0.86)).child(text)
    };
    let Some(check) = &app.state.check else {
        let there = app.connected && app.state.mic.is_some();
        return row
            .child(if there {
                button("mic-check", Some("mic"), "Start mic check", Look::Lit(theme::amber()), cx, |app, _, _| {
                    app.send(Request::MicCheck(true))
                })
            } else {
                blocked("mic-check", "Start mic check", "The mic is not connected")
            })
            .when(there, |s| {
                s.child(
                    button("tune", Some("wand"), "Set up my voice", Look::Quiet, cx, tune_view::start).tooltip(tip(
                        "Read a few lines aloud. It listens to your room and your voice, and sets the gain, \
                         the equaliser and the rest to match. You can go back.",
                    )),
                )
            })
            .child(small(if there {
                "Hear yourself while you change the sound, or let it find your sound in half a minute.".into()
            } else {
                "Plug the mic in to hear yourself.".into()
            }));
    };
    let muted = app.state.mic.as_ref().is_some_and(|m| m.muted);
    let (words, colour) = match (check.phase, check.level_db) {
        _ if muted => ("Unmute to go on", theme::red()),
        (CheckPhase::Waiting, None) => ("Say something", theme::live()),
        (CheckPhase::Waiting, _) => ("Change a dial, or talk again", theme::live()),
        (CheckPhase::Speaking, _) => ("Stop talking to hear it back", theme::red()),
        (CheckPhase::Playing, _) => ("This is what you sounded like", theme::amber()),
    };
    let level = check.level_db.zip(check.raised_db).map(|(level, raised)| {
        let words = match level {
            l if l < -45 => "very quiet, so turn up the gain",
            l if l < -32 => "a little quiet",
            l if l < -14 => "a good level",
            _ => "loud, so turn down the gain",
        };
        let played = match raised {
            0 => String::new(),
            r if r > 0 => format!(" Played {r} dB louder than it was, to make it easy to judge."),
            r => format!(" Played {} dB quieter than it was.", -r),
        };
        format!("Your voice was {words} ({level} dB on average).{played}")
    });
    let studio = toggle(
        "check-studio",
        "Studio sound",
        app.studio.on,
        on_rack(theme::live()),
        cx,
        studio_view::flip_all,
    )
    .tooltip(tip("Flip this while it plays to compare with the plain mic."));
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            row.child(button("mic-check", Some("square"), "Stop", Look::Lit(theme::red()), cx, |app, _, _| {
                app.send(Request::MicCheck(false))
            }))
            .child(lamp(true, colour, 14.))
            .child(title(words, 24.).flex_1().min_w(px(200.)))
            .child(studio)
            .child(
                toggle("check-call", "Like a call", check.as_call, on_rack(theme::live()), cx, |app, cx| {
                    let Some(check) = &mut app.state.check else { return };
                    check.as_call = !check.as_call;
                    let on = check.as_call;
                    app.send(Request::MicCheckAsCall(on));
                    cx.notify();
                })
                .tooltip(tip(
                    "Plays your voice the way a call sends it: squeezed to 32 kbit/s with Opus, where calls \
                     in a browser start. What survives this is what people hear. Teams also cleans the \
                     sound in its own way, and that is not copied here.",
                )),
            )
            .when(check.level_db.is_some(), |s| {
                s.child(
                    button("mic-check-again", Some("play"), "Play it again", Look::Quiet, cx, |app, _, _| {
                        app.send(Request::MicCheckReplay)
                    })
                    .tooltip(tip(
                        "Changes to studio sound and voice effects are heard at once, while it plays. \
                         The modules inside the mic need you to talk again.",
                    )),
                )
            }),
        )
        .child(if muted {
            muted_warning("Your mic is muted, so nothing is heard.", cx)
        } else {
            div().child(small(level.unwrap_or_else(|| {
                "It plays about a second after you stop. One go can be up to 20 seconds.".into()
            })))
        })
}

pub type Shared<T> = Rc<RefCell<T>>;

pub fn screen() -> Shared<Screen> {
    Rc::default()
}
