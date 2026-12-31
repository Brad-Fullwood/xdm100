//! The Calls page: who is talking in the call going on now, what the app does when a call starts, and
//! past calls.
use crate::{
    bar::Scrolls,
    app::{Confirm, InputField, MicApp, Page},
    call_check,
    chart::{Frame, Row},
    controls::{
        Look, button, choices, decibels, duration, icon, lamp, led_row_in, menu, note, on_rack, panel, plate, tip, title,
        toggle,
    },
    editors, followup_view, header, mic_view, other_mic_view,
    page::{self, Width, filled},
    recordings_view, theme, transcript_view, when,
};
use gpui::{
    Bounds, Context, Div, FontWeight, Hsla, KeyDownEvent, Role, SharedString, Stateful, Window, canvas, div, fill,
    point, prelude::*, px, relative, size,
};
use std::{
    collections::BTreeSet,
    time::{SystemTime, UNIX_EPOCH},
};
use xdm100_core::{
    calls::{Call, PastCall, Talk},
    ipc::Request,
    recording::RecordingEntry,
    settings,
};

const WEEK: u64 = 7 * 24 * 3600;
/// The chart of a call begins this wide and fills from the left, then uses the full width.
/// High enough to compare the calls. More height would not say more.
const TREND: f32 = 280.;
const FIRST_SECONDS: f64 = 15.;
/// Past calls shown before "Show all" is pressed: in a column of their own, and in a small window.
const FEW: [usize; 2] = [40, 5];
/// Seconds the button stays lit after a mark.
const MARK_LIT: u64 = 4;

pub fn you() -> Hsla {
    theme::compressor()
}

pub fn them() -> Hsla {
    theme::big_bottom()
}

/// What the middle of the page shows.
enum Shown<'a> {
    Live(&'a Call),
    Past(&'a PastCall),
    Nothing,
}

/// The past call that was picked, or else the call going on now, or else the last one.
fn shown(app: &MicApp) -> Shown<'_> {
    let picked = app.past_calls.iter().find(|c| Some(c.started_unix) == app.selected_call);
    match (picked, &app.call) {
        (Some(call), _) => Shown::Past(call),
        (None, Some(call)) => Shown::Live(call),
        (None, None) => app.past_calls.first().map_or(Shown::Nothing, Shown::Past),
    }
}

impl MicApp {
    pub(crate) fn show_call_settings(&mut self, open: bool, cx: &mut Context<Self>) {
        self.call_settings_open = open;
        self.finding.calls.set_offset(point(px(0.), px(0.)));
        if open {
            self.finding.call_history.set_offset(point(px(0.), px(0.)));
        }
        self.menu = None;
        cx.notify();
    }

    /// Open a past call, or the one going on now, with its notes.
    pub(crate) fn choose_call(&mut self, started: Option<u64>, cx: &mut Context<Self>) {
        self.level_check = None;
        self.selected_call = started;
        self.finding.calls.set_offset(point(px(0.), px(0.)));
        self.call_settings_open = false;
        self.confirm = None;
        self.naming_call = None;
        self.follow_call(cx);
        cx.notify();
    }

    /// A button that goes away when it is pressed, such as "Take notes", takes the keyboard with it, and
    /// so does a text field that is left. M would then reach nobody.
    pub(crate) fn keep_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let left = self.active_input.is_none() && self.input_focus.is_focused(window);
        if self.page == Page::Calls
            && self.call.as_ref().is_some_and(|c| c.notes)
            && (left || window.focused(cx).is_none())
        {
            window.focus(&self.ground, cx);
        }
    }

    /// M marks the moment while the button for it is on screen. True when the key was that.
    pub(crate) fn mark_key(&mut self, event: &KeyDownEvent, window: &Window) -> bool {
        let keys = &event.keystroke;
        let there = matches!(shown(self), Shown::Live(call) if call.notes) && self.confirm != Some(Confirm::DropNotes);
        let marks = keys.key == "m"
            && !(keys.modifiers.modified() || event.is_held)
            // A full text field lets letters through.
            && !self.input_focus.is_focused(window)
            && self.page == Page::Calls
            && self.comparing.is_none()
            && there;
        if marks {
            self.send(Request::CallMark);
        }
        marks
    }

    /// The notes of the call on screen are the recording that plays and is read here.
    pub(crate) fn follow_call(&mut self, cx: &mut Context<Self>) {
        let Shown::Past(call) = shown(self) else { return };
        let Some(dir) = call.recording.clone() else { return };
        if self.page == Page::Calls
            && self.selected_recording.as_ref() != Some(&dir)
            && self.recordings.iter().any(|r| r.dir == dir)
        {
            self.select_recording(Some(dir), cx);
        }
    }
}

pub fn render(app: &MicApp, window: &Window, cx: &mut Context<MicApp>) -> Div {
    let width = Width::of(window);
    let (small, tall) = (width == Width::Small, page::tall(window));
    // Connecting only queues the requests. The two answers can arrive on different frames.
    if app.call.is_none() && (!app.call_known || !app.history_loaded) {
        return page::stack().child(waiting(app, cx));
    }
    let current = shown(app);
    let empty = matches!(current, Shown::Nothing);
    let setup = (empty || app.call_settings_open).then(|| {
        let (options, programs) = (options(app, cx), programs(app, window, cx));
        let line = div().flex_none().bg(theme::line());
        if width == Width::Middle && empty {
            panel().flex_row().gap_5().child(options.flex_1().min_w_0()).child(line.w(px(1.))).child(programs.flex_1().min_w_0())
        } else {
            panel().gap_5().child(options).child(line.h(px(1.))).child(programs).children(clearing(app, cx))
        }
    });
    let mut setup = setup.map(|s| {
        if empty { return s }
        // The button that opened them can be at the other end of the window.
        div().relative().child(s).child(div().absolute().top(px(12.)).right(px(12.)).child(
            button("call-settings-close", Some("x"), "", Look::Quiet, cx, |app, _, cx| {
                app.show_call_settings(false, cx);
            })
            .aria_label("Close call settings")
            .tooltip(tip("Close call settings")),
        ))
    });
    // The column owns scrolling. Keep the card at the height of the visible results.
    let list = history(app, small, window, cx).flex_none();
    let mut main = page::stack().when(!small, |s| s.gap(px(16.)));
    // A low window has this in one line above the list instead.
    if !empty && app.level_check.is_some() {
        main = main.child(call_check::render(app, window, cx));
    } else if app.call.is_none() && !empty && (small || !header::low(window)) {
        main = main.child(ready(app, small, cx));
    }
    match current {
        Shown::Live(call) => {
            main = main.child(live(app, call, window, cx).flex_none());
            if !small && tall {
                // The voice, with the marked moments beside it while notes are taken, and what the last calls left to do.
                let heard = call.other_mic.is_none() && app.state.mic.is_some();
                let marks = call.notes && !call.mark_secs.is_empty();
                if heard || marks {
                    main = main.child(filled(div().flex()).debug_selector(|| "live-voice".into()).min_h(px(400.)).gap(px(16.))
                        .when(heard, |s| s.child(editors::voice(app).flex_1().min_w_0()))
                        // Before the first mark the button in the band says it all.
                        .when(marks, |s| s.child(marked(app, call).map(|m| if heard { m.w(px(400.)).flex_none() } else { m.flex_1() }))));
                }
                let left = followup_view::recent(app, cx);
                let trends = app.past_calls.len() > 1 && followup_view::short(app, width == Width::Large);
                if trends && page::grand(window) && !app.back_hidden && let Some(left) = left {
                    main = main.child(div().flex().flex_none().gap_4()
                        .child(left.flex_1().min_w_0())
                        .child(trend(app, None, true, cx).w(relative(0.35)).min_h(px(360.))));
                } else {
                    main = main.children(left.map(|left| left.flex_none()));
                    if trends {
                        main = main.child(trend(app, None, false, cx).flex_none().h(px(TREND)));
                    }
                }
            } else if !small {
                if call.notes {
                    main = main.children(flags(app, call));
                }
                // The XDM-100's monitor cannot tell you what a call on another microphone hears.
                if call.notes && header::low(window) {
                    // The marks need the room.
                } else if call.other_mic.is_none() && app.state.mic.is_some() {
                    main = main.child(filled(editors::voice(app)).min_h(px(180.)).max_h(px(500.)));
                }
            }
        }
        Shown::Past(call) => {
            let (facts, below) = opened(app, call, width, window, cx);
            main = main.child(facts);
            if let Some(below) = below {
                let after = app.recording().filter(|entry| shows_notes_of(app, entry))
                    .and_then(|entry| followup_view::card(app, entry, window, cx));
                main = main.child(match after {
                    // A few sentences leave most of the column empty: the calls before it stand there.
                    Some((card, true)) if tall => page::beside(below, followup_view::beside_width(window), [card, filled(trend(app, Some(call.started_unix), !header::huge(window), cx)).min_h(px(TREND)).when(!header::huge(window), |s| s.max_h(px(340.)))]),
                    Some((card, _)) => page::beside(below, followup_view::beside_width(window), [card]),
                    None => below,
                });
            }
        }
        // A line of settings that goes across a large window has its button far from its name.
        Shown::Nothing if width == Width::Large => {
            let half = |part: Div| part.flex_1().min_w_0().max_w(px(800.));
            main = main.child(div().flex().items_start().gap(px(16.)).child(half(idle(app, window, cx))).children(setup.take().map(half)));
        }
        Shown::Nothing => main = main.child(idle(app, window, cx)).children(setup.take()),
    }
    if small {
        // Reviewing a preset from the check should show its selector immediately,
        // even when the previous call fills the whole window.
        if !empty && app.call_settings_open && app.level_check.is_some() {
            return page::stack().children(setup).child(main).child(list);
        }
        return page::stack().child(main).when(!empty, |s| s.child(settings_button(app, true, cx))).children(setup).child(list);
    }
    let left = if width == Width::Middle { 300. } else if header::huge(window) { 420. } else { 350. };
    let history = &app.finding.call_history;
    let more = history.max_offset().y + history.offset().y > px(4.);
    let fade = gpui::linear_gradient(180., gpui::linear_color_stop(theme::panel().opacity(0.), 0.), gpui::linear_color_stop(theme::panel(), 1.));
    // The settings stand at the top of the list column, so that the call stays as it was. The list goes on under them
    // where there is room for both.
    let (mut setup, mut list) = (setup, list);
    if !empty && let Some(setup) = setup.take() {
        list = if tall { filled(div().flex().flex_col().gap_4()).child(setup.flex_none()).child(list) } else { setup.flex_none() };
    }
    let list = div().relative().flex_none().w(px(left)).h_full()
        .child(page::column("calls-list", Some(left))
            .child(list).scrolls_with("calls-list", history))
        .when(more, |s| s.child(div().absolute().bottom_0().left_0().right_0().h(px(42.)).bg(fade)));
    let columns = page::columns().child(list);
    let mut body = page::column("calls-main", None);
    if let Some(setup) = setup {
        body = body.child(setup.flex_none());
    }
    columns.child(body.child(filled(main)).scrolls_with("calls-main", &app.finding.calls))
}

fn settings_button(app: &MicApp, small: bool, cx: &mut Context<MicApp>) -> Stateful<Div> {
    let look = if app.call_settings_open { Look::Lit(theme::cream()) } else { Look::Quiet };
    button("call-settings", Some("settings"), if small { "Call settings" } else { "" }, look, cx, |app, _, cx| {
        app.level_check = None;
        app.show_call_settings(!app.call_settings_open, cx);
    })
    .aria_label("Call settings")
    .when(small, |s| s.min_h(px(38.)))
    .when(!small, |s| s.tooltip(tip("Call settings")))
}

/// Whether the page has this recording open as the notes of the past call it shows.
fn shows_notes_of(app: &MicApp, entry: &RecordingEntry) -> bool {
    matches!(shown(app), Shown::Past(call) if call.recording.as_ref() == Some(&entry.dir))
}

/// Which programs start a call, in one sentence.
fn waits(app: &MicApp) -> String {
    let apps = app.calls.apps.iter().map(|a| capital(a)).collect::<Vec<_>>();
    match apps.as_slice() {
        [] => "No program counts as a call yet. Add one.".to_owned(),
        [only] => format!("It starts by itself when {only} uses the mic."),
        _ => "It starts by itself when Teams, Zoom or another call program uses the mic.".to_owned(),
    }
}

fn preset_hint(preset: call_check::CallPreset<'_>, compact: bool) -> Stateful<Div> {
    let label = preset.label();
    div().id("ready-preset").debug_selector(|| "ready-preset".into())
        .role(Role::Label).aria_value(label.clone()).tooltip(tip(label))
        .when(compact, |s| s.w_full().child(title(format!("Call preset   {}", preset.name), 17.).truncate()))
        .when(!compact, |s| s.flex_1().min_w(px(190.))
            .child(div().text_size(px(13.)).text_color(theme::dim()).child("Call preset"))
            .child(title(preset.name.to_owned(), 19.).truncate()))
        .child(div().text_size(px(13.)).text_color(preset.colour).child(preset.effect))
}

/// The strip of the call while there is none: the sound a call gets, whether the mic is right for it, and what happens by
/// itself.
fn ready(app: &MicApp, small: bool, cx: &mut Context<MicApp>) -> Div {
    let (heading, tint) = call_check::status(app);
    // Don't ask for speech while another app may hear it.
    let (words, advice, colour) = match app.level_check_blocker() {
        Some(why) if app.state.mic.is_some() && !app.muted() => ("Check on hold".into(), why, theme::amber()),
        _ => mic_view::verdict(app),
    };
    let mut then: Vec<&str> = vec![];
    if app.calls.pause_music {
        then.push("Music pauses");
    }
    if app.calls.no_pedals {
        then.push("voice effects go off");
    }
    let then = match then.as_slice() {
        [] => "Nothing else changes".to_owned(),
        parts => capital(&parts.join(", ")),
    };
    let fact = |name: &'static str, value: String, more: String, colour: Hsla| {
        div().flex_1().min_w(px(if small { 200. } else { 190. }))
            .child(div().text_size(px(13.)).text_color(theme::dim()).child(name))
            .child(title(value, 19.).text_color(colour).truncate())
            .when(!more.is_empty(), |s| s.child(div().text_size(px(13.)).text_color(theme::dim()).truncate().child(more)))
    };
    panel().debug_selector(|| "call-ready".into()).flex_none().flex_row().flex_wrap().items_start().gap_x_5().gap_y_3().py_3()
        .child(div().flex().flex_none().flex_col().items_start().gap_2().w(px(if small { 226. } else { 250. }))
            .child(title(heading, 21.).id("call-status").role(Role::Status).aria_label(heading).text_color(tint).tooltip(tip(waits(app))))
            .child(call_check::entry(cx)))
        .child(match call_check::call_preset(app) {
            Some(preset) => preset_hint(preset, false).into_any_element(),
            None => fact("Sound", app.sound_name().0, "The one in use now".into(), theme::text()).into_any_element(),
        })
        .child(fact("Mic", words, advice.into(), if colour == theme::red() || colour == theme::amber() || colour == theme::live() { colour } else { theme::text() }))
        .child(fact("When it starts", then, "Take notes is off until you press it".into(), theme::text()))
}

/// The end of the settings: forget every call.
fn clearing(app: &MicApp, cx: &mut Context<MicApp>) -> Option<Div> {
    if app.past_calls.is_empty() {
        return None;
    }
    let row = div().flex().flex_wrap().items_center().gap_2().pt_4().border_t_1().border_color(theme::line());
    Some(if app.confirm == Some(Confirm::ClearCalls) {
        row.child("Forget them all? Recordings stay.")
            .child(button("calls-clear-yes", None, "Forget them", Look::Lit(theme::red()), cx, |app, _, cx| {
                app.confirm = None;
                app.send(Request::ClearCalls);
                cx.notify();
            }))
            .child(button("calls-clear-no", None, "Keep them", Look::Quiet, cx, |app, _, cx| {
                app.confirm = None;
                cx.notify();
            }))
    } else {
        row.child(button("calls-clear", Some("trash-2"), "Forget all past calls", Look::Quiet, cx, |app, _, cx| {
            app.confirm = Some(Confirm::ClearCalls);
            cx.notify();
        }))
    })
}

fn waiting(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    if let Some(why) = &app.history_error {
        return panel().max_w(px(520.)).flex_none().child(title("Couldn’t load past calls", 20.))
            .child(note(why.clone())).child(retry(cx));
    }
    let (head, detail) = if app.connected {
        ("Loading calls", "Checking for a call and loading your history.")
    } else {
        ("Waiting for the service", "Your calls show here when it answers.")
    };
    panel().debug_selector(|| "calls-waiting".into()).flex_none().flex_row().items_center().gap_3().w_full().max_w(px(520.))
        .child(icon("phone", 26., theme::dim()))
        .child(div().flex_1().min_w_0().child(title(head, 22.)).child(note(detail)))
}

fn retry(cx: &mut Context<MicApp>) -> Stateful<Div> {
    button("retry-calls", None, "Try again", Look::Quiet, cx, |app, _, cx| {
        app.history_error = None;
        app.send(Request::ListCalls);
        cx.notify();
    })
}

fn idle(app: &MicApp, window: &Window, cx: &mut Context<MicApp>) -> Div {
    let check = page::stack().flex_none().child(call_check::render(app, window, cx));
    // Keep the preset selector immediately below a check in a short window.
    if app.level_check.is_some() {
        return check;
    }
    let (heading, tint) = call_check::status(app);
    check.child(panel().flex_none()
        .child(title(heading, 21.).id("call-status").role(Role::Status).aria_label(heading).text_color(tint))
        .child(note(waits(app)))
        .child(note("During a call you’ll see who talks and for how long. No call audio is saved unless you choose Take notes.")))
}

/// The same instant in the header and on the call. A turn can include a breath or an interruption.
pub(crate) fn speaking(call: &Call, muted: bool, there: bool) -> (&'static str, &'static str) {
    match (call.you_talking && !muted && there, call.them_talking) {
        (true, true) => ("both talking", "Both talk"),
        (true, false) => ("you are talking", "You talk"),
        (false, true) if there => ("they are talking", "They talk"),
        _ if muted => ("they hear nothing", "Muted"),
        _ if !there => ("they hear nothing", "No mic"),
        _ => ("nobody is talking", "Nobody talks"),
    }
}

pub(crate) fn loudness(words: String, talking: bool) -> String {
    if words == "Say something" {
        "Quiet now".into()
    } else if talking {
        words
    } else {
        format!("Last: {}", words.to_lowercase())
    }
}

fn live(app: &MicApp, call: &Call, window: &Window, cx: &mut Context<MicApp>) -> Div {
    let small = header::narrow(window);
    let low = header::low(window) || small;
    let private = call.other_mic.is_none() && !app.muted() && app.private();
    let muted = private || (app.muted() && call.other_mic.is_none());
    let there = call.other_mic.is_some() || app.state.mic.is_some();
    let turn = capital(speaking(call, muted, there).0);
    let with = if call.other_mic.is_some() { "on another microphone".into() } else { format!("with the sound {}", app.sound_name().0) };
    let side_by_side = div()
        .flex()
        .flex_none()
        .flex_wrap()
        .gap_x_6()
        .gap_y_3()
        .child(side(if private { "You, private" } else if muted { "You, muted" } else { "You" }, call.you_talking && !muted && there, you(), if muted || !there { 0.0 } else { call.you_level })
            // From the last seconds, so that it does not jump with every word.
            .when(!muted && there && call.other_mic.is_none(), |s| {
                let words = loudness(mic_view::verdict(app).0, call.you_talking);
                s.child(div().debug_selector(|| "call-loudness".into()).flex_none().w(px(166.)).whitespace_nowrap()
                    .when(!call.you_talking, |s| s.text_color(theme::ink().opacity(0.68)))
                    .font_weight(FontWeight::SEMIBOLD).child(words))
            }))
        .child(side("Them", call.them_talking, them(), call.them_level));
    plate(if private { theme::cream() } else if muted { theme::red() } else { theme::live() })
        .px_5()
        .py_4()
        .gap_3()
        .children(other_mic_view::band(call, cx))
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap_4()
                .child(icon(if muted { "mic-off" } else { "phone" }, 34., theme::ink()))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(title(if private { "XDM-100 private".into() } else if muted { "You are muted".into() } else { format!("{} call", call.app) }, 30.).truncate())
                        .child(div().child(format!("Since {}, {with}", when::clock(call.started_unix))).truncate()),
                )
                .when(private, |s| {
                    s.child(button("resume-call", Some("mic"), "Resume", Look::InkChosen, cx, |app, _, _| {
                        app.send(Request::Aside(false))
                    }))
                })
                .when(muted && !private, |s| {
                    s.child(button("unmute-call", Some("mic"), "Unmute", Look::InkChosen, cx, |app, _, _| {
                        app.send(Request::Mute(false))
                    }))
                })
                .when(!muted && there && call.other_mic.is_none(), |s| {
                    s.child(button("call-mute", Some("mic-off"), "Mute", Look::Ink, cx, |app, _, _| app.send(Request::Mute(true))))
                })
                // The lamps beside the meters say the same.
                .when(!small, |s| s.child(title(turn, 22.)))
                .child(title(duration(call.secs), 46.)),
        )
        .child(notes(app, call, small, cx).flex_none())
        .child(timeline(&call.talk, call.secs, true, call.notes_from.map(|from| [(from / call.secs.max(0.1)).min(1.) as f32, 1.]), &call.mark_secs)
            .debug_selector(|| "call-timeline".into())
            .flex_none()
            .h(px(if small { 126. } else if low { 150. } else { 170. })))
        .child(side_by_side)
        .child(share(&call.talk))
}


/// One side of the call: lamp, name and meter.
fn side(name: &'static str, talking: bool, colour: Hsla, level: f32) -> Div {
    div()
        .flex_1()
        .min_w(px(260.))
        .flex()
        .items_center()
        .gap_2()
        .child(lamp(talking, colour, 15.))
        .child(title(name, 21.).flex_none().min_w(px(46.)))
        .child(div().flex_1().min_w_0().child(led_row_in(colour, decibels(level))))
}

/// Each moment marked so far, the newest first.
fn flag_rows(call: &Call) -> Vec<Div> {
    let from = call.started_unix;
    call.mark_secs.iter().enumerate().rev().map(|(i, at)| {
        div()
            .debug_selector(move || format!("call-flag-{i}"))
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .px_3()
            .py(px(7.))
            .rounded_md()
            .bg(theme::raised())
            .child(icon("flag", 16., theme::exciter()))
            .child(title(duration(*at), 19.))
            .child(div().text_size(px(14.)).text_color(theme::dim()).child(format!("at {}", when::clock(from + *at as u64))))
    }).collect()
}

fn after_call(app: &MicApp) -> &'static str {
    if app.state.words_settings.transcribe_new {
        "The call is written down when it ends, not while it goes on. Each mark is then named by the words just before it."
    } else {
        "When the call ends you can play it here and get its text. Each mark is then named by the words just before it."
    }
}

/// The marked moments in a column beside the voice.
fn marked(app: &MicApp, call: &Call) -> Div {
    let count = call.mark_secs.len();
    panel()
        .debug_selector(|| "call-marked".into())
        .child(title(format!("Marked moments ({count})"), 21.).flex_none())
        .child(note(after_call(app)).text_size(px(13.5)).line_height(px(18.)).flex_none())
        .child(div().id("call-marked-list").flex().flex_col().flex_1().min_h_0().gap_2().overflow_y_scroll().children(flag_rows(call)))
}

/// The same above the voice, where the window is not tall.
fn flags(app: &MicApp, call: &Call) -> Option<Div> {
    if call.mark_secs.is_empty() {
        return None;
    }
    let (marks, after) = (flag_rows(call), after_call(app));
    Some(panel()
        .flex_none()
        .child(div().flex().items_center().justify_between().gap_4()
            .child(title(format!("Marked moments ({})", call.mark_secs.len()), 21.).flex_none())
            .child(note(after).max_w(px(900.)).min_w_0().text_size(px(13.5)).line_height(px(18.))))
        .child(div().flex().flex_wrap().gap_2().children(marks)))
}

/// The notes button, with what it does said before it is pressed.
fn notes(app: &MicApp, call: &Call, small: bool, cx: &mut Context<MicApp>) -> Div {
    let on = call.notes;
    let sure = app.confirm == Some(Confirm::DropNotes);
    if on && !sure {
        return keeping(call, small, cx);
    }
    let (text, control) = if on {
        (
            "Throw away the sound kept so far? It cannot be brought back.".to_owned(),
            div()
                .flex()
                .gap_2()
                .child(button("notes-drop", None, "Throw it away", Look::InkChosen, cx, |app, _, cx| {
                    app.confirm = None;
                    app.send(Request::CallNotes(false));
                    cx.notify();
                }))
                .child(button("notes-keep", None, "Go on", Look::Ink, cx, |app, _, cx| {
                    app.confirm = None;
                    cx.notify();
                })),
        )
    } else {
        (
            match call.kept_secs {
                Some(secs) => format!(
                    "{} of notes are kept, and open here when the call ends. Notes you take now are a second recording. The \
                     call then opens that one, and the first stays in the Library.",
                    duration(secs)
                ),
                None => "Tell everyone first. This records both sides from now until the call ends, about 20 MB a minute.".into(),
            },
            div().child(button("notes", Some("file-text"), if call.kept_secs.is_some() { "Take notes again" } else { "Take notes" }, Look::InkChosen, cx, |app, _, _| {
                app.send(Request::CallNotes(true))
            }).min_h(px(46.)).px_5().text_size(px(18.))),
        )
    };
    div()
        .flex()
        .items_center()
        .gap_4()
        .pt_2()
        .border_t_1()
        .border_color(theme::ink().opacity(0.28))
        .child(control.flex_none())
        .when(on, |s| s.child(lamp(true, theme::red(), 15.)))
        .child(div().min_w_0().flex_1().max_w(px(760.)).child(text))
}

/// While notes run: mark a moment, see that it is marked, or throw it all away.
fn keeping(call: &Call, small: bool, cx: &mut Context<MicApp>) -> Div {
    let last = call.last_mark_unix;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    // The next picture takes the light away again. One comes at least once a second in a call.
    let fresh = last.is_some_and(|at| now.saturating_sub(at) < MARK_LIT);
    let marks = match last.map(when::clock) {
        None => ("Or press M".to_owned(), 16.),
        Some(at) if call.marks == 1 => (format!("1 mark, at {at}"), 18.),
        Some(at) => (format!("{} marks, the last at {at}", call.marks), 18.),
    };
    let look = if fresh { Look::Lit(theme::cream()) } else { Look::Quiet };
    // A band of its own colour, so that nobody forgets that both sides are kept.
    div()
        .debug_selector(|| "call-recording-band".into())
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x_4()
        .gap_y_2()
        .px_3()
        .py_2()
        .rounded_md()
        .bg(theme::mix(theme::well(), theme::red(), 0.24))
        .border_1()
        .border_color(theme::red())
        .text_color(theme::text())
        .child(
            div()
                .id("notes-kept")
                .flex()
                .flex_none()
                .items_center()
                .gap_2()
                .child(lamp(true, theme::red(), 15.))
                .child(div().min_w_0().child(title(match call.notes_from {
                    Some(from) => format!("Recording both sides {}", duration((call.secs - from).max(0.))),
                    None => "Recording both sides".into(),
                }, 19.)).when(!small, |s| s.child(div().text_size(px(13.)).child("To play and read after the call"))))
                .tooltip(tip("The sound of this call is being kept. When the call ends, you can play and read it here, with you and them as separate files.")),
        )
        .child(
            button("call-mark", Some("flag"), "Mark this moment", look, cx, |app, _, _| app.send(Request::CallMark))
                .flex_none(),
        )
        // Not a tip of the button, where it would cover the count while the mouse is still on it.
        .child(
            title(marks.0, marks.1)
                .id("call-marks")
                .flex_none()
                .tooltip(tip("Each mark is a flag on the notes, named afterwards by the words that were just said.")),
        )
        .child(div().flex_1())
        .child(
            button("notes-finish", Some("square"), "Stop and keep", Look::Lit(theme::red()), cx, |app, _, _| {
                app.send(Request::KeepCallNotes)
            })
            .flex_none()
            .tooltip(tip("The call goes on. The notes so far open here when it ends.")),
        )
        .child(
            button("notes-stop", Some("trash-2"), if small { "" } else { "Discard" }, Look::Quiet, cx, |app, _, cx| {
                app.confirm = Some(Confirm::DropNotes);
                cx.notify();
            })
            .flex_none()
            // Away from the button that keeps it.
            .ml(px(if small { 8. } else { 28. }))
            .aria_label("Discard the recording")
            .tooltip(tip("Stop, and throw away the sound kept so far")),
        )
}

/// Position a recording by its own start time. An imported file or a clock change can put it outside the call.
fn recorded(call: &PastCall, entry: &RecordingEntry) -> Option<[f32; 2]> {
    let start = entry.created_unix.checked_sub(call.started_unix)? as f64;
    if !(call.secs > start && entry.duration_secs > 0.) {
        return None;
    }
    Some([(start / call.secs) as f32, ((start + entry.duration_secs) / call.secs).min(1.) as f32])
}

/// Who talked when, with the times under it.
fn timeline(talk: &Talk, secs: f64, now: bool, recording: Option<[f32; 2]>, marks: &[f64]) -> Div {
    let whole = secs.max(FIRST_SECONDS);
    let fraction = (secs / whole).clamp(0., 1.) as f32;
    // Until the first word of the others the lower half would stand empty without a reason.
    let unheard = now && talk.them_secs <= 0.0;
    let plot = div().absolute().inset_0().child(bars(talk, now, fraction)).when_some(recording, |s, [from, to]| {
        s.child(div().absolute().top_0().bottom_0().left(relative(from * fraction))
            .w(relative((to - from) * fraction)).min_w(px(2.))
            .border_t_4().border_color(theme::red()).bg(theme::red().opacity(0.17)))
    }).children(marks.iter().map(|at| {
        div().absolute().top_0().bottom_0().left(relative((at / whole) as f32)).w(px(2.)).bg(theme::exciter())
            .child(div().absolute().top_0().left_0().w(px(13.)).h(px(10.)).rounded_sm().bg(theme::exciter()))
    })).when(unheard, |s| {
        s.child(
            div()
                .debug_selector(|| "call-unheard".into())
                .absolute()
                .left_0()
                .right_0()
                .top(relative(0.5))
                .bottom_0()
                .flex()
                .items_center()
                .justify_center()
                .text_color(theme::dim())
                .child("Nothing heard from them yet"),
        )
    });
    Frame {
        keys: [(you(), "You".into()), (them(), "Them".into())].into_iter()
            .chain(recording.map(|_| (theme::red(), "Recorded".into()))).collect(),
        corner: Some("A taller bar is more talking".into()),
        rows: vec![Row {
            left: vec![(0.75, "You".into()), (0.25, "Them".into())],
            plot: Some(plot.into_any_element()),
            ..Row::default()
        }],
        below: ticks(whole).into_iter().map(|at| ((at / whole) as f32, duration(at).into())).collect(),
    }
    .build()
}

/// Round times along a call of this length: at most six, the start among them.
fn ticks(whole: f64) -> Vec<f64> {
    const STEPS: [f64; 13] = [5., 10., 15., 30., 60., 120., 300., 600., 900., 1800., 3600., 7200., 14400.];
    let step = STEPS.into_iter().find(|step| whole / step <= 5.0).unwrap_or(28800.);
    (0..=5).map(|i| f64::from(i) * step).filter(|at| *at <= whole).collect()
}

/// The same without a scale, for a list.
fn lane(talk: &Talk, height: f32) -> Div {
    div().w_full().h(px(height)).p(px(2.)).rounded_sm().bg(theme::well()).child(bars(talk, false, 1.))
}

/// You above the middle, they below it.
fn bars(talk: &Talk, now: bool, fraction: f32) -> impl IntoElement {
    let parts = talk.lane.clone();
    // The busiest moment fills its half, so a quiet call is not a row of stubs.
    let most = parts.iter().flatten().copied().max().unwrap_or(0).max(30);
    canvas(|_, _, _| (), move |area, (), window, _| {
        let pitch = area.size.width * fraction / parts.len().max(1) as f32;
        let (middle, half) = (area.center().y, area.size.height / 2. - px(1.));
        let mut bar = |x, top, width, height, colour: Hsla| {
            window.paint_quad(fill(Bounds::new(point(x, top), size(width, height)), colour));
        };
        bar(area.left(), middle - px(0.5), area.size.width, px(1.), theme::line());
        let width = (pitch * 0.8).max(px(1.));
        for (i, [above, below]) in parts.iter().enumerate() {
            let x = area.left() + pitch * i as f32;
            let (up, down) = (half * (f32::from(*above) / f32::from(most)), half * (f32::from(*below) / f32::from(most)));
            bar(x, middle - px(1.) - up, width, up, you());
            bar(x, middle + px(1.), width, down, them());
        }
        if now {
            let x = area.left() + pitch * parts.len() as f32;
            bar(x.min(area.right() - px(2.)), area.top(), px(2.), area.size.height, theme::text());
        }
    })
    .size_full()
}

/// How the talking is divided, as one bar.
fn share(talk: &Talk) -> Div {
    let Some(yours) = talk.your_share() else {
        return div().child("Your share of the talking shows here once a few words are said.");
    };
    let percent = (yours * 100.0).round();
    let part = |width: f64, colour: Hsla| div().h_full().w(relative(width as f32)).bg(colour);
    div()
        .flex()
        .items_center()
        .gap_3()
        .child(title(format!("You {percent:.0}%"), 21.).flex_none())
        .child(
            div()
                .flex_1()
                .h(px(22.))
                .p(px(3.))
                .gap(px(2.))
                .rounded_sm()
                .bg(theme::well())
                .flex()
                .child(part(yours, you()))
                .child(part(1.0 - yours, them())),
        )
        .child(title(format!("Them {:.0}%", 100.0 - percent), 21.).flex_none())
}

fn options(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    let calls = &app.calls;
    let mut sounds: Vec<String> = settings::builtin_presets().map(|(name, _)| name.to_owned()).into();
    sounds.extend(app.presets.keys().filter(|name| !sounds.contains(name)).cloned().collect::<Vec<_>>());
    let gone = calls.preset.as_ref().is_some_and(|name| !sounds.contains(name));
    let shown = calls.preset.clone().unwrap_or_else(|| "Leave it as it is".into());
    let mut items: Vec<(SharedString, bool)> = vec![("Leave it as it is".into(), calls.preset.is_none())];
    items.extend(sounds.iter().map(|name| (name.clone().into(), calls.preset.as_ref() == Some(name))));
    let sound = menu(app, "call-sound", shown, items, cx, move |app, at, cx| {
        let chosen = at.checked_sub(1).map(|i| sounds[i].clone());
        app.edit_calls(cx, |c| c.preset = chosen);
    });
    let nudges = [(None, "Never".into())]
        .into_iter()
        .chain([2, 3, 5].map(|n| (Some(n), format!("{n} min").into())));
    div()
        .flex()
        .flex_col()
        .gap_4()
        .child(title("When a call starts", 22.))
        .child(option(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_2()
                .child("Use the sound")
                .child(sound.min_w_0().max_w_full()),
            "Your own sound comes back when the call ends, unless you change it in the call.",
        ))
        .when(gone, |s| s.child(warning("This preset is missing. Calls will use your current sound until you choose another.".into())))
        .child(option(
            toggle("call-music", "Pause music", calls.pause_music, on_rack(theme::live()), cx, |app, cx| {
                app.edit_calls(cx, |c| c.pause_music = !c.pause_music)
            }),
            "Players that were playing go on when the call ends.",
        ))
        .child(option(
            toggle("call-pedals", "Turn voice effects off", calls.no_pedals, on_rack(theme::live()), cx, |app, cx| {
                app.edit_calls(cx, |c| c.no_pedals = !c.no_pedals)
            }),
            "So nobody hears you as a robot by accident. They come back afterwards.",
        ))
        .child(option(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child("Tell me when I talk without a break for")
                .child(div().flex().child(choices("call-nudge", nudges, &calls.nudge_minutes, theme::cream(), cx, |app, to, cx| {
                    app.edit_calls(cx, |c| c.nudge_minutes = to)
                }))),
            "One silent notification each time. The others do not see it.",
        ))
}

fn option(control: impl IntoElement, why: &'static str) -> Div {
    div().flex().flex_col().gap_1().child(control).child(note(why).text_size(px(13.5)).line_height(px(18.)))
}

pub fn warning(text: String) -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(icon("triangle-alert", 18., theme::amber()))
        .child(div().min_w_0().font_weight(FontWeight::SEMIBOLD).child(text))
}

fn programs(app: &MicApp, window: &Window, cx: &mut Context<MicApp>) -> Div {
    let mut known = div().flex().flex_wrap().gap_2();
    for name in &app.calls.apps {
        let gone = name.clone();
        known = known.child(chip(format!("call-app-{name}"), "x", capital(name), "Stop counting it as a call", cx, move |app, cx| {
            app.edit_calls(cx, |c| {
                c.apps.remove(&gone);
            })
        }));
    }
    // Teams can call its sound "Chromium", and must not be offered again under that name.
    let in_call = app.call.as_ref().and_then(|c| c.listener);
    let heard: BTreeSet<&String> =
        app.state.listeners.iter().filter(|l| Some(l.id) != in_call).map(|l| &l.name).collect();
    let mut offers = div().flex().flex_wrap().gap_2();
    let mut any = false;
    for name in heard.into_iter().filter(|name| !app.calls.is_call_app(name)) {
        any = true;
        let new = name.to_lowercase();
        offers = offers.child(chip(format!("call-add-{name}"), "plus", name.clone(), "Count it as a call", cx, move |app, cx| {
            app.edit_calls(cx, |c| {
                c.apps.insert(new);
            })
        }));
    }
    div()
        .flex()
        .flex_col()
        .gap_3()
        .child(title("Programs that count as a call", 22.))
        .child(if app.calls.apps.is_empty() {
            warning("No programs, so no call is noticed.".into())
        } else {
            known
        })
        .child(note(
            "A call is on while one of these uses the mic. For calls in a web browser, add the browser. Everything in it \
             that uses the mic is then a call.",
        ).text_size(px(13.5)).line_height(px(18.)))
        .when(any, |s| {
            s.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("Uses a mic now"))
                    .child(offers),
            )
        })
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap_2()
                .child(app.text_field(
                    "call-app-name",
                    InputField::CallApp,
                    "Another program",
                    px(200.),
                    window,
                    cx,
                ))
                .child(button("call-app-add", Some("plus"), "Add", Look::Quiet, cx, |app, _, cx| {
                    app.accept(InputField::CallApp, cx)
                })),
        )
}

/// A program, with the one thing to do with it.
fn chip(
    id: String,
    glyph: &'static str,
    name: String,
    what: &'static str,
    cx: &mut Context<MicApp>,
    act: impl FnOnce(&mut MicApp, &mut Context<MicApp>) + Clone + 'static,
) -> Stateful<Div> {
    button(id, Some(glyph), name, Look::Quiet, cx, move |app, _, cx| act.clone()(app, cx)).tooltip(tip(what))
}

/// Programs are kept in lower case.
fn capital(name: &str) -> String {
    let mut chars = name.chars();
    chars.next().map_or_else(String::new, |first| first.to_uppercase().chain(chars).collect())
}

/// The call going on now, then past ones by day.
fn history(app: &MicApp, small: bool, window: &Window, cx: &mut Context<MicApp>) -> Div {
    let compact = header::low(window);
    let open = match shown(app) {
        Shown::Past(call) => Some(call.started_unix),
        _ => None,
    };
    let now = app.call.as_ref().filter(|_| !small || open.is_some()).map(|call| {
        // On another microphone the call hears you whatever the XDM-100's mute says.
        let muted = app.muted() && call.other_mic.is_none();
        let private = !muted && app.private() && call.other_mic.is_none();
        let colour = if muted { theme::red() } else if private { theme::cream() } else { theme::live() };
        let label = if open.is_some() { "Back to the live call" } else if muted { "You are muted" } else if private { "XDM-100 private" } else { "Going on now" };
        div()
            .id("call-now")
            .debug_selector(|| "call-now".into())
            .role(Role::Button)
            .tab_index(0)
            .flex()
            .flex_none()
            .items_center()
            .gap_3()
            .px_3()
            .py_2()
            .rounded_md()
            .border_2()
            .border_color(colour)
            .when(open.is_none(), |s| s.bg(theme::raised()))
            .cursor_pointer()
            .hover(|s| s.bg(theme::raised()))
            .focus_visible(|s| s.border_color(theme::text()))
            .on_click(cx.listener(|app, _, _, cx| app.choose_call(None, cx)))
            .child(lamp(true, colour, 14.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(title(format!("{} call", call.app), 18.))
                    .child(div().text_size(px(13.)).text_color(theme::dim()).child(label)
                        .when(muted, |s| s.debug_selector(|| "call-now-muted".into()))
                        .when(private, |s| s.debug_selector(|| "call-now-private".into()))),
            )
            .child(title(duration(call.secs), 21.))
    });
    // Without a call the page shows the last one, so a window without room for the strip over it says here that none is on.
    let none = (app.call.is_none() && app.level_check.is_none() && !small && compact && !app.past_calls.is_empty()).then(|| {
        let (heading, tint) = call_check::status(app);
        div()
            .debug_selector(|| "call-none".into())
            .flex()
            .flex_none()
            .flex_col()
            .items_start()
            .gap_2()
            .px_3()
            .py_2()
            .rounded_md()
            .border_1()
            .border_color(theme::line())
            .child(title(heading, 18.).id("call-status").role(Role::Status).aria_label(heading).text_color(tint).tooltip(tip(waits(app))))
            .child(call_check::entry(cx))
            .when_some(call_check::call_preset(app), |s, preset| s.child(preset_hint(preset, true)))
    });
    let page = panel().debug_selector(|| "past-calls-panel".into()).children(now).children(none);
    if let Some(why) = &app.history_error {
        return page.child(title("Couldn’t load past calls", 18.)).child(note(why.clone())).child(retry(cx));
    }
    if !app.history_loaded {
        return page.child(note("Loading past calls…"));
    }
    let head = div()
        .flex()
        .flex_col()
        .flex_none()
        .gap_1()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(title(format!("Past calls ({})", app.past_calls.len()), 22.).flex_1().min_w_0())
                .when(!small && !matches!(shown(app), Shown::Nothing), |s| s.child(settings_button(app, false, cx))),
        )
        .children(week(&app.past_calls).map(|text| note(text).text_size(px(13.5)).line_height(px(18.))));
    if app.past_calls.is_empty() {
        return page.child(head).child(note(
            "None yet. A call that lasts a minute or more is listed here, with who talked and for how long.",
        ));
    }
    let wanted = app.call_search.trim().to_lowercase();
    let find = (app.past_calls.len() > FEW[1]).then(|| {
        div().flex().flex_none().items_center().gap_2().child(icon("search", 16., theme::dim()))
            .child(app.text_field("call-search", InputField::Calls, "Find a call", px(if small { 300. } else { 220. }), window, cx))
    });
    let fits = |call: &PastCall| {
        let first = call.recording.as_ref().and_then(|dir| app.openings.get(dir)).map_or("", String::as_str);
        wanted.is_empty() || [name_of(app, call), &call.app, first, &when::date(call.started_unix)].iter().any(|text| text.to_lowercase().contains(&wanted))
    };
    let found: Vec<(usize, &PastCall)> = app.past_calls.iter().enumerate().filter(|(_, call)| fits(call)).collect();
    let few = if app.all_calls || !wanted.is_empty() { usize::MAX } else { FEW[usize::from(small)] };
    let mut list = div().flex().flex_col().gap_1();
    let mut day = String::new();
    for &(i, call) in found.iter().take(few) {
        let this = when::week(call.started_unix);
        if this != day {
            list = list.child(
                div().px_2().pt_2().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).text_color(theme::dim()).child(this.clone()),
            );
            day = this;
        }
        list = list.child(row(app, i, call, open == Some(call.started_unix), compact, cx));
    }
    page.child(head)
        .children(find)
        .when(found.is_empty(), |s| s.child(note("No call has that in its name, its date or its first words. The Library searches in everything said.")))
        .child(list)
        .when(app.past_calls.len() > few, |s| {
            let all = format!("Show all {}", app.past_calls.len());
            s.child(div().flex().child(button("calls-all", None, all, Look::Quiet, cx, |app, _, cx| {
                app.all_calls = true;
                cx.notify();
            })))
        })
}

/// What the lists call it: the name of its recording, or its own, or that of its program.
pub fn name_of<'a>(app: &'a MicApp, call: &'a PastCall) -> &'a str {
    let recording = call.recording.as_ref().and_then(|dir| app.recordings.iter().find(|r| &r.dir == dir));
    recording.map_or_else(|| if call.name.is_empty() { short_name(&call.app) } else { &call.name }, |r| undated(&r.name, call.started_unix))
}

/// Everybody here runs Linux, so a program's name does not need to say so.
fn short_name(app: &str) -> &str {
    app.strip_suffix(" for Linux").unwrap_or(app)
}

/// A recording is named after its call and when it was, and the row says when by itself.
fn undated(name: &str, at: u64) -> &str {
    let when = format!(", {} {}", when::day_month(at), when::clock(at));
    name.strip_suffix(when.as_str()).filter(|n| !n.is_empty()).unwrap_or(name)
}

/// The last seven days in one sentence.
fn week(calls: &[PastCall]) -> Option<String> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let recent = || calls.iter().filter(|c| c.started_unix.saturating_add(WEEK) > now);
    let (count, secs) = (recent().count(), recent().map(|c| c.secs).sum::<f64>());
    let talk = Talk {
        you_secs: recent().map(|c| c.talk.you_secs).sum(),
        them_secs: recent().map(|c| c.talk.them_secs).sum(),
        ..Talk::default()
    };
    let share = talk
        .your_share()
        .map_or(String::new(), |s| format!(" You did {:.0}% of the talking.", s * 100.0));
    let calls = if count == 1 { "1 call".into() } else { format!("{count} calls") };
    (count > 0).then(|| format!("Last 7 days: {calls}, {}.{share}", spoken(secs)))
}

/// "2 hours 5 minutes".
fn spoken(secs: f64) -> String {
    let minutes = (secs / 60.0).round() as u64;
    let unit = |n: u64, name: &str| match n {
        0 => None,
        1 => Some(format!("1 {name}")),
        n => Some(format!("{n} {name}s")),
    };
    let parts: Vec<String> = [unit(minutes / 60, "hour"), unit(minutes % 60, "minute")].into_iter().flatten().collect();
    if parts.is_empty() { "less than a minute".into() } else { parts.join(" ") }
}

fn row(app: &MicApp, i: usize, call: &PastCall, open: bool, compact: bool, cx: &mut Context<MicApp>) -> Stateful<Div> {
    let name = name_of(app, call);
    let recording = call.recording.as_ref().filter(|dir| app.recordings.iter().any(|r| r.dir == **dir));
    let words = recording.filter(|_| !compact).and_then(|dir| app.openings.get(dir));
    let lane_height = (!compact && words.is_none()).then_some(24.);
    let id = call.started_unix;
    let share = call.talk.your_share().map(|s| format!("You {:.0}%", s * 100.0)).unwrap_or_default();
    let small = || div().text_size(px(13.)).text_color(if open { theme::ink() } else { theme::dim() });
    div()
        .id(("call", i))
        .debug_selector(move || format!("call-{i}"))
        .role(Role::ListItem)
        .tab_index(0)
        .flex()
        .flex_col()
        .flex_none()
        .gap_1()
        .px_2()
        .py(px(6.))
        .rounded_md()
        .cursor_pointer()
        .when(open, |s| s.bg(theme::cream()).text_color(theme::ink()))
        .when(!open, |s| s.hover(|s| s.bg(theme::raised())))
        .focus_visible(|s| s.border_2().border_color(theme::text()))
        .on_click(cx.listener(move |app, _, _, cx| app.choose_call(Some(id), cx)))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).child(name.to_owned()))
                .when(recording.is_some(), |s| {
                    s.child(icon("file-text", 15., if open { theme::ink() } else { theme::dim() }))
                })
                .child(small().flex_none().child(match when::short_date(id) {
                    today if today == "Today" => when::clock(id),
                    day => format!("{day}, {}", when::clock(id)),
                })),
        )
        .children(words.map(|words| small().w_full().truncate().child(words.clone())))
        .map(|s| if let Some(height) = lane_height { s.child(lane(&call.talk, height)) } else {
            let mine = call.talk.your_share().unwrap_or(0.);
            s.child(div().flex().h(px(5.)).rounded_sm().overflow_hidden().bg(theme::well())
                .when(call.talk.your_share().is_some(), |s| s
                    .child(div().h_full().w(relative(mine as f32)).bg(you()))
                    .child(div().h_full().flex_1().bg(them()))))
        })
        .child(div().flex().justify_between().child(small().child(spoken(call.secs))).child(small().child(share)))
}

/// How the last calls compare: a column for each, as high as the call was long, split by who talked.
fn trend(app: &MicApp, open: Option<u64>, narrow: bool, cx: &mut Context<MicApp>) -> Div {
    // In a side column, as many as have room for their day and length.
    let most = if narrow { 6 } else { 24 };
    panel().debug_selector(|| "last-calls".into())
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_between()
                .child(title("Your last calls", 21.))
                .when(!narrow, |s| s.child(note("A higher column is a longer call. Click one to open it.").text_size(px(13.5)))),
        )
        .child(call_columns(app, most, true, open, cx))
}

/// The columns. With `scale` they stand over the whole width before lines that say how long a call was.
fn call_columns(app: &MicApp, most: usize, scale: bool, open: Option<u64>, cx: &mut Context<MicApp>) -> Div {
    // Under the columns: the day in two lines.
    const FEET: f32 = 40.0;
    let calls = &app.past_calls[..app.past_calls.len().min(most)];
    let longest = calls.iter().map(|c| c.secs).fold(60.0, f64::max);
    let mut row = div().absolute().inset_0().flex().map(|s| if scale { s.pl(px(64.)).gap_2() } else { s.gap(px(3.)) });
    for (i, call) in calls.iter().enumerate().rev() {
        let id = call.started_unix;
        let mine = call.talk.your_share();
        let part = |share: f64, colour: Hsla| div().w_full().h(relative(share as f32)).bg(colour);
        let share = mine.map_or(String::new(), |s| format!(". You did {:.0}% of the talking", s * 100.0));
        let mut feet = if scale { [when::short_day(id), duration(call.secs)] } else { when::day_in_two(id) };
        // Many columns are narrower than these words, so every second one has them, over the width of two.
        let shared = scale && calls.len() > 14;
        if shared && i % 2 == 1 {
            feet = Default::default();
        }
        row = row.child(
            div()
                .id(("call-column", i))
                .debug_selector(move || format!("call-column-{i}"))
                .role(Role::Button)
                .tab_index(0)
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .rounded_md()
                .cursor_pointer()
                .when(Some(id) == open, |s| s.bg(if scale { theme::text().opacity(0.08) } else { theme::raised() }))
                .hover(|s| s.bg(theme::text().opacity(0.08)))
                .border_1()
                .border_color(gpui::transparent_black())
                .focus_visible(|s| s.border_color(theme::text()))
                .tooltip(tip(format!("{}, {}, {}{share}.", call.app, when::day(id), spoken(call.secs))))
                .on_click(cx.listener(move |app, _, _, cx| app.choose_call(Some(id), cx)))
                .child(
                    div().flex_1().min_h_0().flex().flex_col().justify_end().items_center().px(px(4.)).child(
                        div()
                            .w_full()
                            .max_w(px(120.))
                            .h(relative((call.secs / longest).max(0.03) as f32))
                            .rounded_sm()
                            .overflow_hidden()
                            .bg(theme::raised())
                            .children(mine.map(|s| part(s, you())))
                            .children(mine.map(|s| part(1.0 - s, them()))),
                    ),
                )
                .child(
                    div()
                        .flex_none()
                        .h(px(FEET))
                        .pt_1()
                        .text_center()
                        .text_size(px(13.))
                        .line_height(px(16.))
                        .text_color(if Some(id) == open { theme::text() } else { theme::dim() })
                        .children(feet.map(|words| div().when(!shared, |s| s.truncate()).when(shared, |s| s.whitespace_nowrap().mx(px(-20.))).child(words))),
                ),
        );
    }
    let lines = scale.then(|| {
        div().absolute().top(px(1.)).bottom(px(FEET + 1.)).left_0().right_0().children(marks(longest).into_iter().map(|(at, name)| {
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom(relative(at))
                .h(px(0.))
                .child(div().absolute().left(px(64.)).right_0().h(px(1.)).bg(theme::line()))
                .child(div().absolute().left_0().top(px(-8.)).text_size(px(13.)).line_height(px(16.)).text_color(theme::dim()).child(name))
        }))
    });
    div().relative().flex_1().min_h_0().children(lines).child(row)
}

/// Where the lines of the scale stand, up to `longest`, and what they say.
fn marks(longest: f64) -> Vec<(f32, String)> {
    let steps = [15.0, 60.0, 300.0, 600.0, 900.0, 1800.0, 3600.0, 7200.0];
    let step = steps.into_iter().find(|s| longest / s < 5.0).unwrap_or(14400.0);
    let name = |secs: f64| match secs as u64 {
        s if s < 60 => format!("{s} s"),
        s if s % 3600 == 0 => format!("{} h", s / 3600),
        s if s > 3600 => format!("{} h {}", s / 3600, s / 60 % 60),
        s if s % 60 == 0 => format!("{} min", s / 60),
        s => format!("{}:{:02}", s / 60, s % 60),
    };
    (1..).map(|i| f64::from(i) * step).take_while(|at| *at <= longest).map(|at| ((at / longest) as f32, name(at))).collect()
}

/// The call picked from the list, and its notes or the calls around it.
fn opened(app: &MicApp, call: &PastCall, width: Width, window: &Window, cx: &mut Context<MicApp>) -> (Div, Option<Div>) {
    let fact = |name: &'static str, value: f64| {
        div().flex().flex_none().items_center().gap_2().child(div().text_size(px(14.)).child(name)).child(title(duration(value), 21.))
    };
    let (talk, id) = (&call.talk, call.started_unix);
    // The Library list is authoritative. A folder alone does not mean its notes are readable.
    let entry = call.recording.as_ref().and_then(|dir| app.recordings.iter().find(|r| &r.dir == dir));
    let there = entry.map(|r| r.dir.clone());
    let sure = app.confirm == Some(Confirm::ForgetCall(id));
    let actions = if sure {
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(if there.is_some() { "Forget this call? Its recording stays." } else { "Forget this call?" })
            .child(button("call-forget-yes", None, "Forget it", Look::InkChosen, cx, move |app, _, cx| {
                app.selected_call = None;
                app.confirm = None;
                app.send(Request::ForgetCall(id));
                cx.notify();
            }))
            .child(button("call-forget-no", None, "Keep it", Look::Ink, cx, |app, _, cx| {
                app.confirm = None;
                cx.notify();
            }))
    } else {
        div()
            .flex()
            .items_center()
            .gap_2()
            .flex_wrap()
            .when(app.call.is_some(), |s| {
                s.child(button("back-to-live", Some("phone"), "Back to live call", Look::InkChosen, cx, |app, _, cx| {
                    app.choose_call(None, cx);
                }))
            })
            .children(there.clone().map(|dir| {
                button("call-recording", Some("audio-lines"), "Open in the Library", Look::Ink, cx, move |app, _, cx| {
                    app.select_recording(Some(dir.clone()), cx);
                    app.open_page(Page::Recordings, cx);
                })
            }))
            .child(
                button("call-forget", Some("trash-2"), "", Look::Ink, cx, move |app, _, cx| {
                    app.confirm = Some(Confirm::ForgetCall(id));
                    cx.notify();
                })
                .tooltip(tip("Forget this call")),
            )
    };
    let end = id.saturating_add(call.secs as u64);
    let recording = entry.and_then(|entry| recorded(call, entry));
    let name = entry.map_or_else(
        || if call.name.is_empty() { format!("{} call", short_name(&call.app)) } else { call.name.clone() },
        |entry| entry.name.clone(),
    );
    let heading = if app.naming_call.as_ref().is_some_and(|(of, _)| *of == id) {
        div().flex().items_center().gap_2()
            .child(app.text_field("call-name", InputField::CallName, "Name", px(280.), window, cx))
            .child(button("call-name-save", Some("check"), "Save", Look::InkChosen, cx, |app, _, cx| app.accept(InputField::CallName, cx)))
    } else {
        let now = name.clone();
        div().flex().items_center().gap_1().min_w_0().child(title(name, 28.).min_w_0().truncate()).child(
            button("call-name-edit", Some("pencil"), "", Look::Ink, cx, move |app, window, cx| {
                app.naming_call = Some((id, now.clone()));
                app.type_over(InputField::CallName, window, cx);
            })
            .border_color(gpui::transparent_black())
            .tooltip(tip("Name this call")),
        )
    };
    let read = entry.is_some_and(|entry| app.selected_recording.as_ref() == Some(&entry.dir));
    // Below the height of a large monitor the text needs the room more than the chart, which is then a strip beside the notes.
    let folded = read && !page::tall(window) && width != Width::Small;
    let low = header::low(window) && width != Width::Small;
    // Without room for the strip, the line under the name says what the notes cover.
    let said = (folded && width == Width::Middle).then(|| entry.map(|entry| {
        format!(". {} of {} recorded", duration(entry.duration_secs), duration(call.secs))
    })).flatten();
    let facts = plate(theme::cream())
        .px_5()
        .py_3()
        .gap_2()
        .child(
            div()
                .flex()
                .flex_none()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_3()
                .child(div().min_w_0().max_w_full().child(heading).child(div().child(format!(
                    "{}, {} to {}, {}{}",
                    when::day(id),
                    when::clock(id),
                    when::clock(end),
                    spoken(call.secs),
                    said.clone().unwrap_or_default()
                ))))
                .child(actions),
        )
        .when(!folded, |s| s.child(timeline(talk, call.secs, false, recording, &[]).flex_none().h(px(140.))))
        .child(
            div()
                .flex()
                .flex_none()
                .flex_wrap()
                .items_center()
                .gap_x_6()
                .gap_y_1()
                .child(share(talk).flex_1().min_w(px(if low { 200. } else { 300. })))
                .child(fact("You talked", talk.you_secs))
                .child(fact("They talked", talk.them_secs))
                .child(fact("Both at once", talk.both_secs))
                .child(fact(if low { "Longest turn" } else { "Your longest turn" }, talk.longest_you_secs)
                    .id("longest-turn")
                    .tooltip(tip("A turn includes short pauses. It ends after 3 seconds without your voice or 1.5 seconds of the other side speaking alone."))),
        );
    let notes = match entry {
        Some(entry) if app.selected_recording.as_ref() == Some(&entry.dir) => {
            let player = panel().debug_selector(|| "call-player".into())
            .when(said.is_none() || recording.is_some(), |s| s.child(div().flex().items_center().gap_2()
                .when(said.is_none(), |s| s
                .child(icon("file-text", 17., theme::live()))
                .child(title(format!("{} of {} recorded", duration(entry.duration_secs), duration(call.secs)), 19.))
                .when(recording.is_some(), |s| s.child(note(format!("From {}", when::clock(entry.created_unix))))))
                .children(recording.filter(|_| folded).map(|[from, to]| {
                    div().debug_selector(|| "recorded-span".into()).flex_1().min_w_0().relative().child(lane(talk, 26.)).child(div().absolute().inset_0().child(
                        div().absolute().top_0().bottom_0().left(relative(from)).w(relative(to - from)).min_w(px(3.))
                            .border_2().border_color(theme::red()).bg(theme::red().opacity(0.17)),
                    ))
                }))))
            .child(recordings_view::listen(app, entry, if header::low(window) { 60. } else { 84. }, false, cx));
            let text = transcript_view::render(app, entry, window, cx);
            if header::huge(window) {
                let top = page::stack().flex_none().gap_4().child(facts.flex_none()).child(player.flex_none());
                return (top, Some(filled(panel().child(text))));
            }
            player.child(text)
        }
        Some(_) => panel().child(note("Another recording is open.")).child(div().flex().child(button(
            "call-notes",
            Some("file-text"),
            "Show the notes of this call",
            Look::Quiet,
            cx,
            move |app, _, cx| app.choose_call(Some(id), cx),
        ))),
        None if call.recording.is_some() && (app.recordings_loaded || app.recordings_error.is_some()) => {
            panel().child(title("Notes unavailable", 21.))
                .child(note("The recording is missing from the Library. If you restore it from the Trash, refresh to open it here."))
                .child(div().flex().child(button("call-refresh-notes", Some("refresh-cw"), "Refresh", Look::Quiet, cx, |app, _, cx| app.refresh_library(cx))))
        }
        None if call.recording.is_some() => panel().child(title("Notes", 21.)).child(note("Looking for the recording")),
        None => panel().child(title("No notes of this call", 21.)).child(note(
            "Press Take notes while a call goes on. Afterwards you can play the call here and read what was said.",
        )),
    };
    if width == Width::Small {
        return (facts, Some(notes));
    }
    if read {
        // The text is what the page is for.
        return (facts.flex_none(), Some(filled(notes)));
    }
    let trend = trend(app, Some(id), false, cx).flex_none().h(px(TREND));
    (facts.flex_none(), Some(filled(page::stack().gap(px(16.))).child(notes.flex_none()).child(trend)))
}

#[cfg(test)]
mod tests {
    use super::*;


    #[test]
    fn who_speaks_now_is_independent_of_how_long_a_turn_lasts() {
        let mut call = Call { you_talking: true, them_talking: true, your_turn_secs: 42., ..Call::default() };
        assert_eq!(speaking(&call, false, true).0, "both talking");
        assert_eq!(speaking(&call, true, true).0, "they are talking");
        call.you_talking = false;
        assert_eq!(speaking(&call, false, true).0, "they are talking");
        call.them_talking = false;
        assert_eq!(speaking(&call, false, true).0, "nobody is talking");
    }

    #[test]
    fn the_times_under_a_call_are_round() {
        assert_eq!(ticks(60.0), [0., 15., 30., 45., 60.]);
        assert_eq!(ticks(84.0), [0., 30., 60.]);
        assert_eq!(ticks(63.0 * 60.0), [0., 900., 1800., 2700., 3600.]);
        assert_eq!(ticks(0.0), [0.]);
        assert!(ticks(1e9).len() <= 6);
    }

    #[test]
    fn the_week_is_told_in_one_sentence() {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
        let call = |ago: u64, secs: f64, you_secs: f64| PastCall {
            started_unix: now - ago,
            secs,
            talk: Talk { you_secs, them_secs: 600.0, ..Talk::default() },
            ..PastCall::default()
        };
        assert_eq!(week(&[call(WEEK + 10, 900.0, 10.0)]), None);
        assert_eq!(week(&[call(60, 90.0, 200.0), call(WEEK + 10, 900.0, 10.0)]).unwrap(),
            "Last 7 days: 1 call, 2 minutes. You did 25% of the talking.");
        assert_eq!(week(&[call(60, 3660.0, 600.0), call(90, 3600.0, 600.0)]).unwrap(),
            "Last 7 days: 2 calls, 2 hours 1 minute. You did 50% of the talking.");
    }

    #[test]
    fn the_scale_of_the_calls_has_a_few_round_lengths() {
        let names = |longest: f64| marks(longest).into_iter().map(|(_, name)| name).collect::<Vec<_>>();
        assert_eq!(names(5400.0), ["30 min", "1 h", "1 h 30"]);
        assert_eq!(names(3370.0), ["15 min", "30 min", "45 min"]);
        assert_eq!(names(60.0), ["15 s", "30 s", "45 s", "1 min"]);
        assert!(marks(30.0 * 3600.0).iter().all(|(at, _)| (0.0..=1.0).contains(at)));
    }
}
