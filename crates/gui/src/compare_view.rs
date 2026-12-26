//! Comparing sounds: talk once, and hear the same words through every sound. A click or a number key switches while
//! it plays, in the middle of a word.
use crate::{
    aside_view,
    app::{Confirm, MicApp, Whole},
    controls::{Look, blocked, button, choices, icon, lamp, note, on_rack, panel, tip, title, toggle},
    header,
    recordings_view::waveform,
    sound_view, theme,
};
use gpui::{
    Bounds, Context, Div, FontWeight, Hsla, KeyDownEvent, Pixels, Role, SharedString, Stateful, Toggled, Window, canvas,
    div, point, prelude::*, px,
};
use std::{
    cell::Cell,
    hash::{BuildHasher, RandomState},
    rc::Rc,
};
use xdm100_core::{
    compare::{Comparing, Contender, Heard, LONGEST},
    ipc::Request,
    study::Through,
};

/// Loud and soft words, sharp S sounds, and a moment for the keys.
const SAY: &str = "Good morning, everyone. Six slow ships sailed past the old stone bridge. Please look at the budget \
before Thursday, and call me if anything changes.";

/// The settings as they are, when no saved sound has them.
pub const UNSAVED: &str = "Not saved yet";

/// More of the words than this lost is heard as a voice that drops out.
const CUTS: f32 = 0.04;

pub struct Comparison {
    /// The sounds as they were when this was opened, so that using one does not move the others.
    sounds: Vec<(String, Whole)>,
    now: String,
    playing: bool,
    equal: bool,
    through: Through,
    /// The next take plays as soon as it is there.
    waits: bool,
    /// Without names: the order that the sounds stand in.
    hidden: Option<Vec<usize>>,
}

impl Comparison {
    fn wanted(&self) -> Comparing {
        let sounds = self.sounds.iter().map(|(name, whole)| Contender {
            name: name.clone(),
            sound: whole.sound.clone(),
            studio: whole.studio.clone(),
        });
        Comparing {
            sounds: sounds.collect(),
            now: self.now.clone(),
            playing: self.playing,
            equal: self.equal,
            through: self.through,
        }
    }

    /// The sounds in the order that they are shown.
    fn order(&self) -> Vec<usize> {
        self.hidden.clone().unwrap_or_else(|| (0..self.sounds.len()).collect())
    }

    /// Where the sound that plays is shown.
    fn place(&self) -> usize {
        self.order().iter().position(|i| self.sounds[*i].0 == self.now).unwrap_or_default()
    }
}

impl MicApp {
    pub(crate) fn open_compare(&mut self, cx: &mut Context<Self>) {
        self.hear_plain(false, cx);
        self.send(Request::MicCheck(false));
        let (base, changed) = self.sound_name();
        let now = self.whole();
        let mut sounds: Vec<_> =
            self.sound_names().into_iter().filter_map(|name| Some((name.clone(), self.saved(&name)?))).collect();
        let unsaved = changed || !sounds.iter().any(|(name, _)| *name == base);
        if unsaved {
            sounds.insert(0, (UNSAVED.into(), now));
        }
        self.comparing = Some(Comparison {
            sounds,
            now: if unsaved { UNSAVED.into() } else { base },
            playing: false,
            // The louder of two sounds seems the better one.
            equal: true,
            through: Through::Plain,
            waits: false,
            hidden: None,
        });
        self.menu = None;
        self.confirm = None;
        self.tell_compare(cx);
    }

    pub(crate) fn close_compare(&mut self, cx: &mut Context<Self>) {
        if self.comparing.take().is_none() {
            return;
        }
        if self.state.compare.recording.is_some() {
            self.send(Request::Take(false));
        }
        self.send(Request::Compare(None));
        if self.confirm == Some(Confirm::TakeInCall) {
            self.confirm = None;
        }
        cx.notify();
    }

    fn tell_compare(&mut self, cx: &mut Context<Self>) {
        if let Some(compare) = &self.comparing {
            self.send(Request::Compare(Some(compare.wanted())));
        }
        cx.notify();
    }

    fn change_compare(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Comparison)) {
        if let Some(compare) = &mut self.comparing {
            change(compare);
            self.tell_compare(cx);
        }
    }

    /// Hear the sound that is shown in this place.
    fn hear_place(&mut self, place: usize, cx: &mut Context<Self>) {
        let there = self.state.compare.take.is_some();
        self.change_compare(cx, |c| {
            if let Some(i) = c.order().get(place) {
                c.now = c.sounds[*i].0.clone();
                c.playing |= there;
            }
        });
    }

    /// The names are out of sight and the sounds in another order, all equally loud. Again: show them.
    fn hide_names(&mut self, cx: &mut Context<Self>) {
        self.change_compare(cx, |c| {
            if c.hidden.take().is_some() {
                return;
            }
            let mut order: Vec<usize> = (0..c.sounds.len()).collect();
            // The standard library has no random numbers. The keys of a new hash table are random.
            order.sort_by_cached_key(|i| RandomState::new().hash_one(i));
            c.now = c.sounds[order[0]].0.clone();
            // The louder one of two wins, whatever else it does.
            c.equal = true;
            c.hidden = Some(order);
        });
    }

    fn use_compared(&mut self, name: &str, cx: &mut Context<Self>) {
        let Some((_, whole)) = self.comparing.as_ref().and_then(|c| c.sounds.iter().find(|(n, _)| n == name)) else {
            return;
        };
        let whole = whole.clone();
        self.use_whole(whole, (name != UNSAVED).then(|| name.to_owned()), cx);
        if let Some(compare) = &mut self.comparing {
            compare.hidden = None;
        }
    }

    /// Whoever is in a call hears the take, so with an app listening it asks first.
    fn ask_take(&mut self, cx: &mut Context<Self>) {
        self.awaiting_private = None;
        if self.safe_to_practise() {
            self.begin_take(cx);
        } else {
            self.confirm = Some(Confirm::TakeInCall);
            cx.notify();
        }
    }

    pub(crate) fn begin_take(&mut self, cx: &mut Context<Self>) {
        self.confirm = None;
        self.change_compare(cx, |c| (c.playing, c.waits) = (false, true));
        self.send(Request::Take(true));
    }

    /// A new take plays at once.
    pub(crate) fn follow_compare(&mut self, cx: &mut Context<Self>) {
        let state = &self.state.compare;
        let (over, there) = (state.recording.is_none(), state.take.is_some() && state.failed.is_none());
        if self.comparing.as_ref().is_some_and(|c| c.waits) && over {
            self.change_compare(cx, |c| (c.playing, c.waits) = (there, false));
        }
    }

    /// Space, Escape, the arrows and the numbers. True when the key was one of these.
    pub(crate) fn compare_key(&mut self, event: &KeyDownEvent, window: &Window, cx: &mut Context<Self>) -> bool {
        let Some(compare) = &self.comparing else { return false };
        let keys = &event.keystroke;
        if event.is_held || keys.modifiers.modified() {
            return false;
        }
        let (place, count) = (compare.place(), compare.sounds.len());
        let recording = self.state.compare.recording.is_some();
        match keys.key.as_str() {
            // A button that has the keyboard is pressed by the space bar itself.
            "space" if !self.ground.is_focused(window) => return false,
            "space" if recording => self.send(Request::Take(false)),
            "space" if self.state.compare.take.is_some() => self.change_compare(cx, |c| c.playing ^= true),
            "escape" => self.close_compare(cx),
            _ if recording => return false,
            "left" | "up" => self.hear_place((place + count - 1) % count, cx),
            "right" | "down" => self.hear_place((place + 1) % count, cx),
            key => match key.parse::<usize>() {
                Ok(n) if (1..=count).contains(&n) => self.hear_place(n - 1, cx),
                _ => return false,
            },
        }
        true
    }
}

/// The colour of a sound in its card and in the large picture.
fn colour(i: usize) -> Hsla {
    theme::paint([6, 7, 2, 9, 8, 4, 5, 1, 3][i % 9])
}

fn letter(i: usize) -> String {
    char::from(b'A' + (i % 26) as u8).to_string()
}

pub fn render(app: &MicApp, compare: &Comparison, window: &Window, cx: &mut Context<MicApp>) -> Div {
    let small = header::narrow(window);
    let size = window.viewport_size();
    let height = f32::from(size.height) - if small { 78.0 } else { 94.0 };
    let across = if small { 2 } else if header::huge(window) { 4 } else { 3 };
    let order = compare.order();
    let rows = order.len().div_ceil(across);
    let there = app.state.compare.take.is_some();
    // Before there is a take, the cards say what each sound is set to.
    let card_height = if !there {
        if small { 42.0 } else { ((height - 420.0) / rows as f32).clamp(96.0, 168.0) }
    } else if small { 128.0 } else { (height * 0.46 / rows as f32).clamp(150.0, 250.0) };
    let mut cards = div().flex().flex_col().flex_none().gap(px(if small { 8. } else { 12. }));
    for (row, part) in order.chunks(across).enumerate() {
        let mut line = div().flex().gap(px(if small { 8. } else { 12. })).h(px(card_height));
        for (at, i) in part.iter().enumerate() {
            line = line.child(card(app, compare, row * across + at, *i, small, window, cx));
        }
        // An empty place keeps the others as wide as those over them.
        line = line.children((part.len()..across).map(|_| div().flex_1().p(px(if small { 8. } else { 11. }))));
        cards = cards.child(line);
    }
    let hidden = compare.hidden.is_some();
    let words = if hidden {
        "The names are hidden and all are equally loud. Pick the one you like best."
    } else {
        "Talk once. Then switch between your sounds while the same words play."
    };
    let head = div()
        .flex()
        .flex_none()
        .items_center()
        .gap_3()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(title("Compare sounds", if small { 24. } else { 32. }))
                .child(note(words)),
        )
        .when(there && app.state.compare.recording.is_none(), |s| {
            s.child(
                button("compare-blind", None, if hidden { "Show the names" } else { "Hide the names" }, Look::Quiet, cx, |app, window, cx| {
                    window.focus(&app.ground, cx);
                    app.hide_names(cx)
                })
                .tooltip(tip(if hidden { "Tells you which sound is which." } else { "Mixes the sounds up without their names, so that only your ears choose." })),
            )
        })
        .child(button("compare-close", Some("check"), "Done", Look::Lit(theme::cream()), cx, |app, window, cx| {
            window.focus(&app.ground, cx);
            app.close_compare(cx)
        }));
    panel()
        .map(|s| if small { s.p_3().gap_3() } else { s.p_5().gap_4().h(px(height)) })
        .min_h(px(if small { 0. } else { 560. }))
        .child(head)
        .child(stage(app, compare, small, cx).when(!small, |s| s.flex_1().min_h(px(170.))))
        .when(there, |s| s.child(options(app, compare, small, cx)))
        .child(cards)
}

/// Where the take is made, and where it plays.
fn stage(app: &MicApp, compare: &Comparison, small: bool, cx: &mut Context<MicApp>) -> Div {
    let state = &app.state.compare;
    let bed = div()
        .flex()
        .flex_col()
        .rounded_md()
        .bg(theme::well())
        // As thick as when it has a colour, so that the words to read stay where they are.
        .border_2()
        .border_color(theme::well())
        .map(|s| if small { s.p_3().gap_2() } else { s.p_4().gap_3() });
    if let Some(secs) = state.recording {
        let levels = app.history.borrow().latest(160);
        return bed
            .border_color(theme::red())
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_3()
                    .child(
                        button("take-stop", Some("square"), "Stop, and hear it", Look::Lit(theme::red()), cx, |app, window, cx| {
                            window.focus(&app.ground, cx);
                            app.send(Request::Take(false))
                        })
                        .min_h(px(44.))
                        .px_5()
                        .text_size(px(17.)),
                    )
                    .child(lamp(true, theme::red(), 13.))
                    .child(title("Talk now", 24.))
                    .child(div().flex_1())
                    .child(title(format!("{secs:.0} of {LONGEST:.0} seconds"), 19.)),
            )
            .child(prompt(small))
            .child(div().flex_1().min_h(px(44.)).child(waveform(levels, None, theme::red(), vec![], vec![])));
    }
    // Over the words to read, which stay where they are.
    let asks = (app.confirm == Some(Confirm::TakeInCall)).then(|| {
        let names = app.hearing().join(" and ");
        let other = app.other_mic_in_use();
        let who = if other { "Another microphone is in use".to_owned() }
            else if names.is_empty() { "Other apps may hear you".to_owned() }
            else { format!("{names} will hear you say this") };
        div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap_3()
            .px_3()
            .py_2()
            .rounded_md()
            .border_2()
            .border_color(theme::amber())
            .bg(theme::panel())
            .child(icon("triangle-alert", 24., theme::amber()))
            .child(
                div()
                    .flex_1()
                    .min_w(px(200.))
                    .child(title(who, if small { 18. } else { 22. }))
                    .child(note(if other { "Mute it in the other app first. Private only covers the XDM-100." }
                        else { "Private keeps the XDM-100 out of other apps." })),
            )
            .when(!other, |s| s.child(aside_view::keep_out("take-private", "Start in private", Look::Lit(theme::amber()), app, cx)))
            .child(button("take-yes", None, "Let them hear it", Look::Quiet, cx, |app, window, cx| {
                window.focus(&app.ground, cx);
                app.begin_take(cx)
            }))
            .child(button("take-no", None, "Not now", Look::Quiet, cx, |app, window, cx| {
                window.focus(&app.ground, cx);
                app.confirm = None;
                cx.notify();
            }))
    });
    let failed = state.failed.clone().map(|why| {
        div().flex().flex_none().items_center().gap_2().child(icon("triangle-alert", 18., theme::amber())).child(div().min_w_0().child(why))
    });
    let why_not = if app.state.mic.is_none() {
        Some("The mic is not connected")
    } else {
        app.muted().then_some("You are muted")
    };
    let Some(take) = &state.take else {
        let record = match why_not {
            Some(why) => blocked("take", "Start talking", why).into_any_element(),
            None => button("take", Some("mic"), "Start talking", Look::Lit(theme::amber()), cx, |app, window, cx| {
                window.focus(&app.ground, cx);
                app.ask_take(cx)
            })
            .min_h(px(44.))
            .px_5()
            .text_size(px(17.))
            .into_any_element(),
        };
        return bed
            .child(asks.unwrap_or_else(|| div().flex().flex_none().items_center().gap_4().child(record).child(div().min_w_0().child(why_not.unwrap_or("Ten seconds is enough. Say anything, or this:")))))
            .child(prompt(small))
            .children(failed)
            .when(!small && why_not.is_none(), |s| {
                let levels = app.history.borrow().latest(160);
                s.child(div().flex_none().text_size(px(14.)).text_color(theme::dim()).child("The mic hears you now. Nothing is recorded yet."))
                    .child(div().flex_1().min_h(px(44.)).opacity(0.45).child(waveform(levels, None, theme::cream(), vec![], vec![])))
            });
    };
    let ready = state.ready.get(&compare.now);
    let place = compare.place();
    let played = app.compare_played.map(|at| (at / take.secs.max(0.1)).clamp(0.0, 1.0));
    let seen = Rc::new(Cell::new(Bounds::<Pixels>::default()));
    let (area, secs) = (seen.clone(), take.secs);
    let picture = div()
        .id("compare-wave")
        .debug_selector(|| "compare-wave".into())
        .relative()
        .flex_1()
        .min_w_0()
        .min_h(px(if small { 84. } else { 100. }))
        .cursor_pointer()
        .tooltip(tip("Click to hear it from there."))
        .on_click(cx.listener(move |app, event: &gpui::ClickEvent, _, cx| {
            let part = (event.position().x - area.get().left()) / area.get().size.width.max(px(1.));
            app.send(Request::SeekCompare(f64::from(part.clamp(0.0, 1.0) * secs)));
            app.change_compare(cx, |c| c.playing = true);
        }))
        .child(canvas(move |bounds, _, _| seen.set(bounds), |_, (), _, _| {}).absolute().inset_0())
        .child(shape(Some(take.heard.shape.clone()), ready.map(|h| h.shape.clone()), colour(place), ready.map(|h| h.cuts.clone()).unwrap_or_default(), played, 4.0));
    let on = compare.playing;
    let side = if small { 48. } else { 64. };
    let play = div()
        .id("compare-play")
        .debug_selector(|| "compare-play".into())
        .role(Role::Button)
        .aria_label(if on { "Pause" } else { "Play" })
        .tab_index(0)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(side))
        .rounded_full()
        .cursor_pointer()
        .bg(theme::amber())
        .when(ready.is_none(), |s| s.opacity(0.45))
        .hover(|s| s.opacity(0.88))
        .focus_visible(|s| s.border_2().border_color(theme::text()))
        .tooltip(tip(match on {
            _ if ready.is_none() => "This sound is still being worked out. It plays when it is ready.",
            true => "Pause (Space)",
            false => "Play (Space)",
        }))
        .on_click(cx.listener(|app, _, window, cx| {
            window.focus(&app.ground, cx);
            app.change_compare(cx, |c| c.playing ^= true)
        }))
        .child(icon(if on { "pause" } else { "play" }, side * 0.42, theme::ink()));
    let name = if compare.hidden.is_some() { format!("Sound {}", letter(place)) } else { compare.now.clone() };
    let again = match why_not {
        Some(why) => blocked("take", "Talk again", why),
        None => button("take", Some("mic"), "Talk again", Look::Quiet, cx, |app, window, cx| {
            window.focus(&app.ground, cx);
            app.ask_take(cx)
        })
        .tooltip(tip("Makes a new take in place of this one.")),
    };
    let key = |colour: Hsla, words: &'static str| {
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .whitespace_nowrap()
            .text_size(px(13.))
            .child(div().w(px(13.)).h(px(8.)).rounded_sm().bg(colour))
            .child(words)
    };
    let clock = |secs: f32| crate::controls::duration(f64::from(secs));
    let at = played.map_or(clock(take.secs), |at| format!("{} of {}", clock(at * take.secs), clock(take.secs)));
    bed.children(asks).child(
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_4()
            .child(title(name, if small { 20. } else { 26. }).min_w_0().truncate())
            .child(div().flex_1().whitespace_nowrap().text_color(theme::dim()).child(at))
            .when(!small, |s| s.child(key(theme::text().opacity(0.46), "What you said")).child(key(colour(place), "What comes out")))
            .when(!small && ready.is_some_and(|h| !h.cuts.is_empty()), |s| s.child(key(theme::amber(), "Words cut away")))
            .child(again),
    )
    .child(div().flex().flex_1().min_h(px(if small { 84. } else { 100. })).items_center().gap_4().child(play).child(picture.h_full()))
    .children(failed)
}

/// The words to read, large enough from a chair.
fn prompt(small: bool) -> Div {
    div()
        .flex_none()
        .max_w(px(1100.))
        .child(div().text_size(px(if small { 17. } else { 22. })).line_height(px(if small { 24. } else { 32. })).child(SAY))
        .child(note("Then type on your keyboard for a moment, to hear which sound hides the keys.").mt_1())
}

fn options(app: &MicApp, compare: &Comparison, small: bool, cx: &mut Context<MicApp>) -> Div {
    let through = [
        (Through::Plain, "As it is".into()),
        (Through::Call, "A call".into()),
        (Through::Laptop, "A colleague's laptop".into()),
        (Through::Phone, "A phone".into()),
    ];
    let there = app.state.compare.take.is_some();
    div()
        .flex()
        .flex_none()
        .flex_wrap()
        .items_center()
        .gap_3()
        .when(!there, |s| s.opacity(0.5))
        .when(!small, |s| s.child(div().child("Heard as")))
        .child(
            choices("compare-through", through, &compare.through, theme::cream(), cx, |app, to, cx| {
                app.change_compare(cx, |c| c.through = to)
            })
            .id("compare-through")
            .tooltip(tip(
                "A call squeezes the sound to 32 kbit/s, where calls in a browser start. A laptop also has no low \
                 notes, and a phone only the middle ones.",
            )),
        )
        .child(
            toggle("compare-equal", "Same loudness", compare.equal, on_rack(theme::live()), cx, |app, cx| {
                app.change_compare(cx, |c| c.equal ^= true)
            })
            .tooltip(tip("The louder of two sounds seems the better one. On: all play equally loud. Off: as loud as callers get them. \
             The numbers on the cards are how loud callers get them, in both cases.")),
        )
        .child(div().flex_1())
        .when(!small && there, |s| {
            let last = compare.sounds.len().min(9);
            s.child(div().text_size(px(13.)).text_color(theme::dim()).child(format!("Keys: 1 to {last} switch, Space plays")))
                .child(
                    div()
                        .id("compare-copy")
                        .child(icon("info", 16., theme::dim()))
                        .tooltip(tip(
                            "The gate, compressor, Exciter and Big Bottom work inside the mic. Here a close copy of them plays, \
                             so small differences from the real mic are possible.",
                        )),
                )
        })
}

fn card(app: &MicApp, compare: &Comparison, place: usize, i: usize, small: bool, window: &Window, cx: &mut Context<MicApp>) -> Stateful<Div> {
    let (name, whole) = &compare.sounds[i];
    let hidden = compare.hidden.is_some();
    let state = &app.state.compare;
    let heard = state.ready.get(name);
    let chosen = *name == compare.now && state.take.is_some();
    let in_use = app.whole() == *whole;
    let there = state.take.is_some();
    let ink = if chosen { theme::ink() } else { theme::text() };
    let id = format!("hear-{}", place + 1);
    let shown = if hidden { format!("Sound {}", letter(place)) } else { name.clone() };
    let what = if name == UNSAVED { "Your settings as they are now".into() } else { sound_view::purpose(app, name) };
    let number = div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(24.))
        .rounded_md()
        .bg(colour(place))
        .text_color(theme::ink())
        .font_weight(FontWeight::SEMIBOLD)
        .child((place + 1).to_string());
    let head = div()
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .child(number)
        .child(title(shown.clone(), if small { 18. } else { 21. }).flex_1().min_w_0().truncate())
        .children(heard.filter(|_| !hidden).and_then(|h| badge(h, quietest(app, compare) == Some(name.as_str()), small)))
        .when(in_use && !there, |s| s.child(icon("check", 15., ink)).child("In use"))
        .when(!hidden && !small, |s| s.child(sound_view::steps_of(whole, ink)));
    let picture = div()
        .flex_1()
        .min_h(px(30.))
        .rounded_sm()
        .bg(theme::well())
        .p(px(5.))
        .child(match (&state.take, heard) {
            (Some(take), Some(heard)) => {
                shape(Some(take.heard.shape.clone()), Some(heard.shape.clone()), colour(place), heard.cuts.clone(), None, 3.0).into_any_element()
            }
            // The words are known, only not yet how they come out.
            (Some(take), None) => div()
                .size_full()
                .relative()
                .child(shape(Some(take.heard.shape.clone()), None, colour(place), vec![], None, 3.0))
                .child(
                    div().absolute().inset_0().flex().items_center().justify_center().child(
                        div().px(px(8.)).rounded_sm().bg(theme::well()).text_color(theme::text()).text_size(px(13.)).child("Working it out"),
                    ),
                )
                .into_any_element(),
            _ => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .into_any_element(),
        });
    let foot = div().flex().flex_none().items_center().gap_3().h(px(30.)).child(
        div().flex().flex_1().min_w_0().items_center().gap_3().text_size(px(13.)).children(heard.filter(|_| !hidden).map(|h| {
            let used = app.state.compare.ready.get(&app.sound_name().0).map(|h| h.lufs);
            facts(h, small, used.filter(|_| !in_use), compare.equal)
        })),
    );
    let pick = name.clone();
    let foot = if in_use && !hidden {
        foot.child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(5.))
                .text_size(px(14.))
                .font_weight(FontWeight::MEDIUM)
                .child(icon("check", 15., ink))
                .child("In use"),
        )
    } else if there && heard.is_none() {
        foot.child(blocked("use-later", if hidden { "This one" } else { "Use this" }, "Wait until you can hear it"))
    } else {
        let words = if hidden { "This one" } else { "Use this" };
        let (id, look) = if chosen { ("use-compared".into(), Look::InkChosen) } else { (format!("use-{}", place + 1), Look::Quiet) };
        foot.child(
            button(id, None, words, look, cx, move |app, window, cx| {
                cx.stop_propagation();
                window.focus(&app.ground, cx);
                app.use_compared(&pick, cx)
            })
            .tooltip(tip("From now on apps hear you with this sound.")),
        )
    };
    let selector = id.clone();
    div()
        .id(SharedString::from(id))
        .debug_selector(move || selector)
        .role(Role::RadioButton)
        .aria_label(shown)
        .aria_toggled(if chosen { Toggled::True } else { Toggled::False })
        .tab_index(0)
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .gap(px(if small { 5. } else { 7. }))
        .p(px(if small { 8. } else { 11. }))
        .rounded_md()
        .cursor_pointer()
        .text_color(ink)
        .bg(if chosen { theme::cream() } else { theme::raised().opacity(0.6) })
        .when(!chosen, |s| s.hover(|s| s.bg(theme::raised())))
        .focus_visible(|s| s.border_2().border_color(theme::amber()))
        .on_click(cx.listener(move |app, _, window, cx| {
            window.focus(&app.ground, cx);
            app.hear_place(place, cx)
        }))
        .child(head)
        .when(!small && !hidden, |s| s.child(div().flex_none().text_size(px(14.)).line_height(px(18.)).truncate().opacity(0.88).child(what)))
        .when(there, |s| {
            // Empty until it is worked out, like the picture beside it.
            let tone = (crate::editors::wide(window) && !hidden).then(|| {
                // A service from before this was measured sends none, and then it is what the equaliser is set to.
                let measured = heard.map(|h| h.tone.as_slice()).filter(|t| t.len() > 1);
                let curve = match measured {
                    Some(tone) => crate::studio_view::tone_curve(tone),
                    None => {
                        let eq = &whole.studio.eq;
                        let bands = if whole.studio.on && eq.on { eq.bands } else { xdm100_core::studio::Eq::default().bands };
                        crate::studio_view::small_curve(None, bands)
                    }
                };
                div()
                    .id("tone")
                    .flex_none()
                    // How the tone differs is what the eye finds here. How loud the words were looks much the same on all.
                    .w(gpui::relative(0.63))
                    .max_w(px(620.))
                    .flex()
                    .flex_col()
                    .rounded_sm()
                    .bg(theme::well())
                    .p(px(5.))
                    .tooltip(tip(if measured.is_some() {
                        "What all its steps did to the tone of these words, from low notes on the left to high ones on the right."
                    } else {
                        "What its equaliser does to the tone, from low notes on the left to high ones on the right."
                    }))
                    .when(heard.is_some(), |s| {
                        s.child(curve.w_full().flex_1().min_h_0().relative().child(
                            div().absolute().left_0().top_0().text_size(px(11.5)).line_height(px(13.)).text_color(theme::dim()).child(format!("\u{b1}{:.0} dB", xdm100_core::studio::EQ_GAIN.max)),
                        )).child(
                            div().flex().flex_none().justify_between().text_size(px(11.5)).line_height(px(13.)).text_color(theme::dim()).children(["Low", "High"]),
                        )
                    })
            });
            s.child(div().flex().flex_1().min_h(px(30.)).gap(px(6.)).child(picture.min_w_0()).children(tone)).child(foot)
        })
        .when(!there && !small, |s| s.child(settings(whole, window)))
}

/// The steps that are on and what each is set to, for before there is something to hear.
fn settings(whole: &Whole, window: &Window) -> Div {
    let tight = header::tight(window);
    let on: Vec<_> = sound_view::Step::ALL[..8].iter().filter_map(|step| Some((*step, step.set_to(whole)?))).collect();
    let row = |(step, set): &(sound_view::Step, String)| {
        let name = if tight { sound_view::briefly(*step, "").0 } else { step.name() };
        div()
            .flex()
            .items_center()
            .gap_2()
            .text_size(px(14.))
            .line_height(px(20.))
            .child(div().flex_none().w(px(7.)).h(px(13.)).rounded(px(2.)).bg(step.colour()))
            .child(div().flex_none().w(px(if tight { 58. } else { 84. })).child(name))
            .child(div().flex_1().min_w_0().truncate().child(set.clone()))
    };
    let list = div().flex().flex_1().min_h_0().overflow_hidden().gap_4().pt(px(4.));
    if on.is_empty() {
        return list.child(note("Nothing is switched on, so this is the plain mic."));
    }
    // Two columns even for a few, so that every card reads the same way.
    let half = on.len().div_ceil(2);
    list.children([&on[..half], &on[half..]].map(|half| div().flex().flex_col().flex_1().min_w_0().children(half.iter().map(row))))
}

/// The sound with the most between the voice and the room, when one is clearly ahead of the plain mic.
fn quietest<'a>(app: &MicApp, compare: &'a Comparison) -> Option<&'a str> {
    let mut all = Vec::new();
    for (name, _) in &compare.sounds {
        let h = app.state.compare.ready.get(name)?;
        if h.lost <= CUTS {
            all.push((h.lufs - h.room, name.as_str()));
        }
    }
    all.sort_by(|a, b| b.0.total_cmp(&a.0));
    let (best, last) = (all.first()?, all.last()?);
    (best.0 - last.0 > 3.0).then_some(best.1)
}

/// The same two numbers in the same places on every card, so that they are read down and across. `used` is how loud the
/// sound in use is, for all others.
fn facts(heard: &Heard, small: bool, used: Option<f32>, equal: bool) -> Stateful<Div> {
    let under = heard.lufs - heard.room;
    let louder = match used.map(|used| (heard.lufs.round() - used.round()) as i32) {
        None => String::new(),
        Some(0) => " As loud as the sound in use.".into(),
        Some(more) => format!(" {} dB {} than the sound in use.", more.abs(), if more > 0 { "louder" } else { "quieter" }),
    };
    let matched = if equal { " \"Same loudness\" plays all of them equally loud." } else { "" };
    let words = format!("How loud callers get your voice.{louder}{matched}\nThe room is how far the noise and the keys between your words are under it. More is quieter.");
    let figure = |wide: f32, words: String| div().flex_none().when(!small, |s| s.w(px(wide))).whitespace_nowrap().child(words);
    div()
        .id("facts")
        .flex()
        .items_center()
        .gap_3()
        .min_w_0()
        .tooltip(tip(words))
        .child(figure(192., format!("Voice {:.0} dB{}", heard.lufs, if equal && !small { " before matching" } else { "" })))
        .child(figure(130., format!("Room {under:.0} dB under")))
}

/// What sets a sound apart from the others: it cuts words, or it has the quietest room.
fn badge(heard: &Heard, best: bool, small: bool) -> Option<Stateful<Div>> {
    let (glyph, words, colour, why) = if heard.lost > CUTS {
        ("triangle-alert", "Cuts words", theme::amber(), format!("{:.0}% of your words are turned down so far that they drop out.", heard.lost * 100.0))
    } else if best && !small {
        ("check", "Quietest room", theme::live(), "Of all these, the noise between your words is lowest here.".into())
    } else {
        return None;
    };
    Some(
        div()
            .id("badge").debug_selector(move || words.into())
            .flex()
            .flex_none()
            .items_center()
            .gap(px(5.))
            .px(px(6.))
            .rounded_sm()
            .bg(theme::well())
            .text_color(colour)
            .text_size(px(13.))
            .whitespace_nowrap()
            .tooltip(tip(why))
            .child(icon(glyph, 13., colour))
            .child(words),
    )
}

/// The take in grey, what comes out of it in colour, and a yellow mark over the words that are cut away, both from [`xdm100_core::compare::BOTTOM`] to 0 dB.
fn shape(said: Option<Vec<u8>>, out: Option<Vec<u8>>, colour: Hsla, cuts: Vec<[f32; 2]>, played: Option<f32>, step: f32) -> impl IntoElement {
    canvas(|_, _, _| (), move |area, (), window, _| {
        let count = (f32::from(area.size.width) / step) as usize;
        let mut bars = |levels: &[u8], colour: Hsla, dim: f32| {
            for i in 0..count {
                let from = i * levels.len() / count;
                let to = ((i + 1) * levels.len() / count).max(from + 1).min(levels.len());
                let level = levels.get(from..to).and_then(|part| part.iter().max()).map_or(0.0, |top| f32::from(*top) / 255.0);
                let height = (area.size.height * level).max(px(1.5));
                let past = played.is_none_or(|p| (i as f32) < p * count as f32);
                let bar = Bounds::new(
                    point(area.left() + px(i as f32 * step), area.center().y - height / 2.),
                    gpui::size(px(step * 0.66), height),
                );
                window.paint_quad(gpui::fill(bar, if past { colour } else { colour.opacity(dim) }).corner_radii(px(step * 0.3)));
            }
        };
        if let Some(said) = &said {
            bars(said, theme::text().opacity(0.42), 1.0);
        }
        if let Some(out) = &out {
            bars(out, colour, 0.55);
        }
        for [from, to] in cuts {
            let wide = (area.size.width * (to - from)).max(px(3.));
            let part = Bounds::new(point(area.left() + area.size.width * from, area.top()), gpui::size(wide, area.size.height));
            window.paint_quad(gpui::fill(part, theme::amber().opacity(0.16)));
            window.paint_quad(gpui::fill(Bounds::new(part.origin, gpui::size(wide, px(3.))), theme::amber()));
        }
        if let Some(played) = played {
            let head = Bounds::new(point(area.left() + area.size.width * played, area.top()), gpui::size(px(2.), area.size.height));
            window.paint_quad(gpui::fill(head, theme::text()));
        }
    })
    .size_full()
}
