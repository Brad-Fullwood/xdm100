//! The microphone, lit by the voice, and the mic check.
use crate::{
    app::MicApp,
    controls::{Look, button, choices, lamp, panel, tip, title},
    light::{self, Screen, picture},
    recordings_view::{muted_warning, waveform},
    theme,
};
use gpui::{Context, Div, Hsla, Img, ObjectFit, RenderImage, Role, Window, div, img, prelude::*, px};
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

/// The height of the picture for a width of 1, and where in it the tail is. `art/mic.py` holds the same.
pub const TALL: f32 = 0.9375;
pub const TAIL: (f32, f32) = (0.80, 0.366);
/// Where the middle of the round end is that takes the voice, and half its height for a width of 1.
pub const HEAD: (f32, f32, f32) = (0.085, 0.32, 0.125);

/// A layer of the picture that `art/mic.py` renders, at the size it is shown.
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
        .h(px(width * TALL))
        .child(shown(layer(Layer::Body, theme::text(), fine)))
        .children(ring.map(|colour| shown(layer(Layer::Ring, colour, fine))))
}

/// One layer, `width` wide, laid over the others.
pub fn shown(kind: Layer, colour: Hsla, width: f32, window: &Window) -> Img {
    let fine = (width * window.scale_factor()).round() as u32;
    img(layer(kind, colour, fine)).absolute().inset_0().size_full().object_fit(ObjectFit::Fill)
}

/// Plays back what was said, again and again, while the dials are being turned.
/// What the mic check plays.
#[derive(Clone, Copy, PartialEq)]
enum Heard {
    Yours,
    Call,
    Other,
}

/// `tight` leaves the words off the button beside the wave.
pub fn mic_check(app: &MicApp, small: bool, tight: bool, cx: &mut Context<MicApp>) -> Option<Div> {
    let check = app.state.check.as_ref()?;
    let muted = app.muted();
    let (words, colour) = match (check.phase, check.level_db) {
        _ if muted => ("Unmute to go on", theme::red()),
        (CheckPhase::Waiting, None) => ("Say something", theme::live()),
        (CheckPhase::Waiting, _) => ("Turn a dial, or talk again", theme::live()),
        (CheckPhase::Speaking, _) => ("Recording: pause to hear it", theme::red()),
        (CheckPhase::Playing, _) => ("This is what you sounded like", theme::amber()),
    };
    let level = crate::mic_view::checked(app).map_or("It plays a second after you stop.".to_owned(), |(words, advice, _)| {
        format!("{words}. {advice}").trim_end().to_owned()
    });
    let hearing = app.hearing();
    let others = match hearing.as_slice() {
        [] => String::new(),
        [one] => format!(" {one} hears you talk, not the playback."),
        more => format!(" {} apps hear you talk, not the playback.", more.len()),
    };
    let heard = check.level_db.is_some();
    let peaks: Vec<f32> = check.peaks.iter().map(|p| f32::from(*p) / 255.0).collect();
    let wave = div()
        .id("check-wave")
        .debug_selector(|| "check-wave".into())
        .role(Role::Button)
        .aria_label("Play it again")
        .flex_1()
        .min_w(px(110.))
        .h(px(44.))
        .px_2()
        .py_1()
        .rounded_md()
        .bg(theme::well())
        .when(heard, |s| {
            s.cursor_pointer()
                .tooltip(tip(
                    "Click to hear it again. Changes to the steps on this computer and to effects are heard at \
                     once. The steps inside the mic need you to talk again.",
                ))
                .on_click(cx.listener(|app, _, _, _| app.send(Request::MicCheckReplay)))
        })
        .child(if heard && !peaks.is_empty() {
            waveform(peaks, app.check_played, colour, vec![], vec![]).into_any_element()
        } else {
            // What is being said, as it comes in.
            let talking = check.phase == CheckPhase::Speaking;
            let levels: Vec<f32> = app.history.borrow().latest(90).into_iter().map(|v| if talking { v } else { v * 0.35 }).collect();
            waveform(levels, None, colour.opacity(if talking { 1.0 } else { 0.5 }), vec![], vec![]).into_any_element()
        });
    // One choice of what is played, so that nothing else has to be compared while it runs.
    let ways = [
        (Heard::Yours, "Your sound".into()),
        (Heard::Call, if small || tight { "As a call" } else { "As a call sends it" }.into()),
        (Heard::Other, "Plain mic".into()),
    ];
    let way = match (app.kept.is_some(), check.as_call) {
        (true, _) => Heard::Other,
        (_, true) => Heard::Call,
        _ => Heard::Yours,
    };
    let row = div()
        .flex()
        .items_center()
        .gap_3()
        .child(
            button("mic-check", Some("x"), "End check", Look::Quiet, cx, |app, _, _| {
                app.send(Request::MicCheck(false))
            })
            .flex_none(),
        )
        .child(
            div()
                .flex_none()
                .max_w(px(if tight { 280. } else { 330. }))
                .child(div().flex().items_center().gap_2().child(lamp(true, colour, 12.)).child(title(words, 19.)))
                .child(
                    div()
                        .text_size(px(13.))
                        .line_height(px(17.))
                        .text_color(theme::text().opacity(0.86))
                        .child(format!("{level}{others}")),
                ),
        );
    let more = div()
        .flex()
        .items_center()
        .gap_3()
        .flex_1()
        .min_w_0()
        .child(wave)
        .when(heard, |s| {
            s.child(
                button("mic-check-again", Some("repeat"), if tight { "" } else { "Again" }, Look::Quiet, cx, |app, _, _| app.send(Request::MicCheckReplay))
                    .tooltip(tip("Play it again")),
            )
        })
        .child(
            choices("check-call", ways, &way, theme::cream(), cx, |app, to, cx| {
                app.hear_plain(to == Heard::Other, cx);
                let Some(check) = &mut app.state.check else { return };
                let as_call = to == Heard::Call;
                if check.as_call != as_call {
                    check.as_call = as_call;
                    app.send(Request::MicCheckAsCall(as_call));
                }
                cx.notify();
            })
            .flex_none()
            .id("check-as")
            .tooltip(tip(
                "Your sound is what leaves this computer. A call squeezes that to 32 kbit/s with Opus, where calls in \
                 a browser start. Teams also cleans the sound in its own way, and that is not copied here. The steps \
                 inside the mic change when you talk again.",
            )),
        );
    let bar = panel()
        .flex_none()
        .gap_2()
        .px_3()
        .py_2()
        .bg(theme::panel().opacity(0.94))
        .border_1()
        .border_color(colour);
    Some(if muted {
        bar.child(row.child(muted_warning("Your mic is muted, so nothing is heard.", cx)))
    } else if small {
        bar.child(row).child(more)
    } else {
        bar.child(row.child(more))
    })
}

pub type Shared<T> = Rc<RefCell<T>>;

pub fn screen() -> Shared<Screen> {
    Rc::default()
}
