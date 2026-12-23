//! The microphone, lit by the voice, and the mic check.
use crate::{
    app::MicApp,
    controls::{Look, button, lamp, on_rack, panel, tip, title, toggle},
    light::{self, Screen, picture},
    recordings_view::muted_warning,
    studio_view, theme,
};
use gpui::{Context, Div, Hsla, Img, ObjectFit, RenderImage, Window, div, img, prelude::*, px};
use image::{RgbaImage, imageops};
use std::{cell::RefCell, collections::HashMap, rc::Rc, sync::Arc};
use xdm100_core::ipc::{CheckPhase, Request};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Layer {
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

/// One layer, `width` wide, laid over the others.
pub fn shown(kind: Layer, colour: Hsla, width: f32, window: &Window) -> Img {
    let fine = (width * window.scale_factor()).round() as u32;
    img(layer(kind, colour, fine)).absolute().inset_0().size_full().object_fit(ObjectFit::Fill)
}

/// Plays back what was said, again and again, while the dials are being turned.
pub fn mic_check(app: &MicApp, cx: &mut Context<MicApp>) -> Option<Div> {
    let check = app.state.check.as_ref()?;
    let row = div().flex().flex_wrap().items_center().gap_4();
    let small = |text: String| {
        div().text_size(px(14.)).line_height(px(18.)).text_color(theme::text().opacity(0.86)).child(text)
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
    let bar = panel()
        .flex_none()
        .gap_1()
        .py_2()
        .bg(theme::panel().opacity(0.92))
        .border_1()
        .border_color(colour)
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
        });
    Some(bar)
}

pub type Shared<T> = Rc<RefCell<T>>;

pub fn screen() -> Shared<Screen> {
    Rc::default()
}
