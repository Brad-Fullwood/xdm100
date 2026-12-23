//! The Calls page: who is talking in the call going on now, what the app does when a call starts, and
//! past calls.
use crate::{
    app::{Confirm, InputField, MicApp, Page},
    controls::{
        Look, button, choices, decibels, duration, icon, lamp, led_row, menu, note, on_plate, panel,
        plate, tip, title, toggle,
    },
    recordings_view::age,
    theme,
};
use gpui::{
    Bounds, Context, Div, FontWeight, Hsla, Role, SharedString, Stateful, Window, canvas, div, fill,
    point, prelude::*, px, relative, size,
};
use std::{
    collections::BTreeSet,
    time::{SystemTime, UNIX_EPOCH},
};
use xdm100_core::{
    calls::{Call, PastCall, Talk},
    ipc::Request,
    settings,
};

const WEEK: u64 = 7 * 24 * 3600;
/// A lane shorter than this leaves room on its right, so that a new call grows into it.
const SHORTEST_LANE: usize = 60;
/// Past calls shown before "Show all" is pressed.
const FEW: usize = 7;

fn you() -> Hsla {
    theme::compressor()
}

fn them() -> Hsla {
    theme::big_bottom()
}

pub fn render(app: &MicApp, window: &Window, cx: &mut Context<MicApp>) -> Div {
    let page = div().flex().flex_col().gap_5().child(match &app.call {
        Some(call) => live(app, call, cx),
        None => idle(app),
    });
    let setup = div()
        .flex()
        .flex_wrap()
        .gap_3()
        .child(options(app, cx).flex_1().min_w(px(420.)))
        .child(programs(app, window, cx).flex_1().min_w(px(420.)));
    let history = history(app, cx);
    // Before the first call there is only the setup to look at.
    if app.past_calls.is_empty() { page.child(setup).child(history) } else { page.child(history).child(setup) }
}

fn idle(app: &MicApp) -> Div {
    let apps = app.calls.apps.iter().map(|a| capital(a)).collect::<Vec<_>>();
    let waits = match apps.as_slice() {
        [] => "No program counts as a call yet. Add one below.".to_owned(),
        [only] => format!("It starts by itself when {only} uses the mic."),
        _ => "It starts by itself when one of the programs below uses the mic.".to_owned(),
    };
    panel()
        .flex_row()
        .items_center()
        .gap_5()
        .p_5()
        .child(
            div()
                .flex_none()
                .size(px(76.))
                .rounded_full()
                .bg(theme::well())
                .border_4()
                .border_color(theme::raised())
                .flex()
                .items_center()
                .justify_center()
                .child(icon("phone", 32., theme::dim())),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap_1()
                .child(title("No call now", 26.))
                .child(note(format!(
                    "{waits} During a call you see here who talks and for how long, and afterwards \
                     it is in the list of past calls."
                )))
                .child(note(
                    "Only how loud each side is gets measured. No sound is kept unless you press \
                     Take notes in a call.",
                )),
        )
}

fn live(app: &MicApp, call: &Call, cx: &mut Context<MicApp>) -> Div {
    let muted = app.state.mic.as_ref().is_some_and(|m| m.muted);
    let turn = match call.your_turn_secs {
        _ if muted => "You are muted".into(),
        secs if secs >= 5.0 => format!("Your turn for {}", duration(secs)),
        _ if call.you_talking && call.them_talking => "Both talking".into(),
        _ if call.you_talking => "You are talking".into(),
        _ if call.them_talking => "They are talking".into(),
        _ => "Nobody is talking".into(),
    };
    plate(theme::live())
        .px_6()
        .py_5()
        .gap_4()
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_end()
                .justify_between()
                .gap_4()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(icon("phone", 30., theme::ink()))
                        .child(title(format!("In a {} call", call.app), 32.)),
                )
                .child(title(turn, 24.))
                .child(title(duration(call.secs), 46.)),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(lane(&call.talk, 132., true))
                .child(scale(&call.talk, call.secs).text_color(theme::ink())),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap_5()
                .child(side("You", call.you_talking, you(), call.talk.you_secs, call.you_level))
                .child(side("Them", call.them_talking, them(), call.talk.them_secs, call.them_level)),
        )
        .child(share(&call.talk))
        .child(notes(app, call.notes, cx))
}

/// One side of the call: lamp, name, time and meter.
fn side(name: &'static str, talking: bool, colour: Hsla, secs: f64, level: f32) -> Div {
    div()
        .flex_1()
        .min_w(px(260.))
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(lamp(talking, colour, 15.))
                .child(title(name, 21.).flex_1())
                .child(title(duration(secs), 21.)),
        )
        .child(led_row(decibels(level), decibels(level)))
}

/// The notes button, with what it does said before it is pressed.
fn notes(app: &MicApp, on: bool, cx: &mut Context<MicApp>) -> Div {
    let sure = app.confirm == Some(Confirm::DropNotes);
    let (text, control) = if on && sure {
        (
            "Throw away the sound kept so far? It cannot be brought back.",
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
    } else if on {
        (
            "The sound of this call is being kept. When the call ends, it is on the Recordings \
             page, with you and them as separate files.",
            div().child(
                button("notes-stop", Some("square"), "Stop and throw away", Look::InkChosen, cx, |app, _, cx| {
                    app.confirm = Some(Confirm::DropNotes);
                    cx.notify();
                }),
            ),
        )
    } else {
        (
            "This keeps the sound from now to the end of the call, about 30 MB a minute. The other \
             people's voices are in it, so tell them before you press it.",
            div().child(button("notes", Some("file-text"), "Take notes", Look::Ink, cx, |app, _, _| {
                app.send(Request::CallNotes(true))
            })),
        )
    };
    div()
        .flex()
        .items_center()
        .gap_4()
        .pt_4()
        .border_t_1()
        .border_color(theme::ink().opacity(0.28))
        .child(control.flex_none())
        .when(on, |s| s.child(lamp(true, theme::red(), 15.)))
        .child(div().min_w_0().flex_1().max_w(px(760.)).child(text))
}

/// Who talked when: you above the middle, they below it.
fn lane(talk: &Talk, height: f32, now: bool) -> Div {
    let parts = talk.lane.clone();
    div()
        .w_full()
        .h(px(height))
        .p(px((height / 14.).min(8.)))
        .rounded_md()
        .bg(theme::well())
        .child(
            canvas(|_, _, _| (), move |area, (), window, _| {
                let pitch = area.size.width / parts.len().max(SHORTEST_LANE) as f32;
                let (middle, half) = (area.center().y, area.size.height / 2. - px(1.));
                let mut bar = |x, top, width, height, colour: Hsla| {
                    window.paint_quad(fill(Bounds::new(point(x, top), size(width, height)), colour));
                };
                bar(area.left(), middle - px(0.5), area.size.width, px(1.), theme::line());
                let width = (pitch * 0.8).max(px(1.));
                for (i, [above, below]) in parts.iter().enumerate() {
                    let x = area.left() + pitch * i as f32;
                    let (up, down) = (half * (f32::from(*above) / 100.), half * (f32::from(*below) / 100.));
                    bar(x, middle - px(1.) - up, width, up, you());
                    bar(x, middle + px(1.), width, down, them());
                }
                if now {
                    let x = area.left() + pitch * parts.len() as f32;
                    bar(x.min(area.right() - px(2.)), area.top(), px(2.), area.size.height, theme::text());
                }
            })
            .size_full(),
        )
}

/// The times under a lane.
fn scale(talk: &Talk, secs: f64) -> Div {
    // A part is a second until the lane is full.
    let whole = if talk.lane.len() < SHORTEST_LANE { SHORTEST_LANE as f64 } else { secs };
    div()
        .flex()
        .justify_between()
        .text_size(px(13.))
        .children([0.0, 0.25, 0.5, 0.75, 1.0].map(|at| duration((whole * at).round())))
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
        .child(title(format!("{:.0}% them", 100.0 - percent), 21.).flex_none())
}

fn options(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    let calls = &app.calls;
    let mut sounds: Vec<String> = settings::builtin_presets().map(|(name, _)| name.to_owned()).into();
    sounds.extend(app.presets.keys().filter(|name| !sounds.contains(name)).cloned().collect::<Vec<_>>());
    let gone = calls.preset.as_ref().filter(|name| !sounds.contains(name));
    let shown = calls.preset.clone().unwrap_or_else(|| "Leave it as it is".into());
    let mut items: Vec<(SharedString, bool)> = vec![("Leave it as it is".into(), calls.preset.is_none())];
    items.extend(sounds.iter().map(|name| (name.clone().into(), calls.preset.as_ref() == Some(name))));
    let sound = menu(app, "call-sound", shown, items, cx, move |app, at, cx| {
        let chosen = at.checked_sub(1).map(|i| sounds[i].clone());
        app.edit_calls(cx, |c| c.preset = chosen);
    });
    let nudges = [(None, "Never".into())]
        .into_iter()
        .chain([2, 3, 5].map(|n| (Some(n), format!("{n} minutes").into())));
    module(theme::paint(3), "When a call starts")
        .child(option(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_3()
                .child("Sound of your mic")
                .child(sound.text_color(theme::text())),
            "Pick a sound you saved on the Mic page. The one you had comes back when the call ends, \
             unless you change it during the call.",
        ))
        .children(gone.map(|name| {
            warning(format!("The sound {name} is gone, so calls start with the sound you have. Pick another."))
        }))
        .child(option(
            toggle("call-music", "Pause music", calls.pause_music, on_plate(), cx, |app, cx| {
                app.edit_calls(cx, |c| c.pause_music = !c.pause_music)
            }),
            "Pauses music and video players that are playing. They go on when the call ends, except \
             the ones you started or stopped yourself.",
        ))
        .child(option(
            toggle("call-pedals", "Turn voice effects off", calls.no_pedals, on_plate(), cx, |app, cx| {
                app.edit_calls(cx, |c| c.no_pedals = !c.no_pedals)
            }),
            "So nobody hears you as a robot by accident. They come back when the call ends.",
        ))
        .child(option(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_3()
                .child("Tell me when I talk without a break for")
                .child(choices("call-nudge", nudges, &calls.nudge_minutes, theme::live(), cx, |app, to, cx| {
                    app.edit_calls(cx, |c| c.nudge_minutes = to)
                })),
            "One silent notification on your screen each time. The others do not see or hear it.",
        ))
}

fn module(paint: Hsla, name: &'static str) -> Div {
    plate(paint).px_6().py_5().gap_4().child(title(name, 26.))
}

fn option(control: impl IntoElement, why: &'static str) -> Div {
    div().flex().flex_col().gap_1().child(control).child(note(why).text_color(theme::ink()))
}

fn warning(text: String) -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(icon("triangle-alert", 18., theme::ink()))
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
    module(theme::gate(), "Programs that count as a call")
        .child(if app.calls.apps.is_empty() {
            warning("No programs, so no call is noticed.".into())
        } else {
            known
        })
        .child(note(
            "A call is on while one of these uses the mic. For calls in your web browser, add the \
             browser. Everything in it that uses the mic is then a call.",
        ).text_color(theme::ink()))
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
                    "Name of another program",
                    px(230.),
                    window,
                    cx,
                ))
                .child(button("call-app-add", Some("plus"), "Add", Look::InkChosen, cx, |app, _, cx| {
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
    button(id, Some(glyph), name, Look::Ink, cx, move |app, _, cx| act.clone()(app, cx)).tooltip(tip(what))
}

/// Programs are kept in lower case.
fn capital(name: &str) -> String {
    let mut chars = name.chars();
    chars.next().map_or_else(String::new, |first| first.to_uppercase().chain(chars).collect())
}

fn history(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    let head = div()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_3()
        .child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(title("Past calls", 26.))
                .children(week(&app.past_calls).map(note)),
        );
    if app.past_calls.is_empty() {
        return div().flex().flex_col().gap_2().child(head).child(note(
            "None yet. A call that lasts a minute or more is listed here, with who talked and for how long.",
        ));
    }
    let clear = if app.confirm == Some(Confirm::ClearCalls) {
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child("Forget them all? Recordings stay.")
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
        div().child(button("calls-clear", Some("trash-2"), "Forget all", Look::Quiet, cx, |app, _, cx| {
            app.confirm = Some(Confirm::ClearCalls);
            cx.notify();
        }))
    };
    let mut list = div().flex().flex_col().gap_1();
    let shown = if app.all_calls { usize::MAX } else { FEW };
    for (i, call) in app.past_calls.iter().take(shown).enumerate() {
        list = if app.selected_call == Some(call.started_unix) {
            list.child(opened(call, cx))
        } else {
            list.child(row(i, call, cx))
        };
    }
    div().flex().flex_col().gap_3().child(head.child(clear)).child(list).when(app.past_calls.len() > shown, |s| {
        let all = format!("Show all {}", app.past_calls.len());
        s.child(div().flex().child(button("calls-all", None, all, Look::Quiet, cx, |app, _, cx| {
            app.all_calls = true;
            cx.notify();
        })))
    })
}

/// The last seven days in one sentence.
fn week(calls: &[PastCall]) -> Option<String> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let recent = || calls.iter().filter(|c| c.started_unix + WEEK > now);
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

fn row(i: usize, call: &PastCall, cx: &mut Context<MicApp>) -> Stateful<Div> {
    let id = call.started_unix;
    let share = call.talk.your_share().map(|s| format!("You {:.0}%", s * 100.0)).unwrap_or_default();
    div()
        .id(("call", i))
        .debug_selector(move || format!("call-{i}"))
        .role(Role::ListItem)
        .tab_index(0)
        .flex()
        .items_center()
        .gap_4()
        .px_3()
        .py_2()
        .rounded_md()
        .cursor_pointer()
        .hover(|s| s.bg(theme::raised()))
        .focus_visible(|s| s.bg(theme::line()))
        .on_click(cx.listener(move |app, _, _, cx| {
            app.selected_call = Some(id);
            cx.notify();
        }))
        .child(
            div()
                .w(px(210.))
                .flex_none()
                .child(div().font_weight(FontWeight::SEMIBOLD).truncate().child(call.app.clone()))
                .child(
                    div()
                        .text_size(px(13.))
                        .text_color(theme::dim())
                        .child(format!("{}, {}", duration(call.secs), age(call.started_unix))),
                ),
        )
        .child(div().flex_1().min_w_0().child(lane(&call.talk, 34., false)))
        .child(div().w(px(70.)).flex_none().child(share))
        .child(div().w(px(18.)).flex_none().when(call.recording.is_some(), |s| {
            s.child(icon("audio-lines", 18., theme::dim()))
        }))
}

/// The call picked from the list.
fn opened(call: &PastCall, cx: &mut Context<MicApp>) -> Div {
    let fact = |name: &'static str, value: f64| {
        div().child(title(duration(value), 28.)).child(div().text_size(px(14.)).child(name))
    };
    let talk = &call.talk;
    let recording = call.recording.clone().map(|dir| {
        if dir.is_dir() {
            button("call-recording", Some("audio-lines"), "Open recording", Look::InkChosen, cx, move |app, _, cx| {
                app.select_recording(Some(dir.clone()), cx);
                app.open_page(Page::Recordings, cx);
            })
            .into_any_element()
        } else {
            div().child("Its recording was deleted").into_any_element()
        }
    });
    plate(theme::cream())
        .px_6()
        .py_5()
        .my_1()
        .gap_4()
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .items_end()
                        .gap_3()
                        .child(title(format!("{} call", call.app), 28.))
                        .child(div().pb(px(4.)).child(format!("{}, {}", spoken(call.secs), age(call.started_unix)))),
                )
                .children(recording),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(lane(talk, 96., false))
                .child(scale(talk, call.secs)),
        )
        .child(share(talk))
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap_x_8()
                .gap_y_3()
                .child(fact("You talked", talk.you_secs))
                .child(fact("They talked", talk.them_secs))
                .child(fact("Both at once", talk.both_secs))
                .child(fact("Your longest turn", talk.longest_you_secs)),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
