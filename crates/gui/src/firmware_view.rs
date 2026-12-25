//! The Settings page: what the mic runs and updating it in three steps, and what is set once.
use crate::{
    bar::Scrolls,
    app::{Confirm, MicApp, Page},
    controls::{Look, blocked, button, icon, lamp, note, on_rack, panel, plate, tip, title, toggle},
    header, hero, mic_view,
    page::{self, Width},
    sound_view::Step as Part,
    theme,
    transcript_view::{always, copy_button},
    when,
    workers::{FirmwareRequest, FirmwareTask, Progress},
};
use gpui::{Context, Div, FontWeight, Hsla, Stateful, Window, div, linear_color_stop, linear_gradient, prelude::*, px};
use std::process::Command;
use xdm100_core::{ipc::{Hears, Request}, protocol::Firmware, recording::recordings_dir, words::Model};

const UNIT: &str = "xdm100.service";
const SOURCE: &str = env!("CARGO_PKG_REPOSITORY");

/// What the page shows about this computer. Read when it opens, away from the window's own thread.
#[derive(Clone, Default)]
pub struct Facts {
    /// Bytes of all recordings.
    pub kept: Option<u64>,
    /// Whether the service starts after login. `None` where systemd does not say.
    pub starts: Option<bool>,
    /// The last lines of the log, newest first: when, and what.
    pub lately: Vec<(String, String)>,
}

/// What the service wrote down in the last three days. systemd keeps it, so there is no log file of our own.
pub fn log() -> Result<Vec<u8>, String> {
    let answer = Command::new("journalctl").args(["--user", "--unit", UNIT, "--since", "-3days", "--no-pager", "--no-hostname"]).output();
    let answer = answer.map_err(|e| format!("journalctl did not start: {e}"))?;
    if answer.status.success() { Ok(answer.stdout) } else { Err(String::from_utf8_lossy(&answer.stderr).trim().to_owned()) }
}

/// A line of the log in the form `Dec 24 05:55:33 xdm100d[123]: connected`, without the name of the program.
fn log_line(line: &str) -> Option<(String, String)> {
    let (when, rest) = line.split_at_checked(15)?;
    let (from, says) = rest.trim_start().split_once("]: ")?;
    // systemd's own lines are about starting and stopping, which the program says itself.
    let mut says = says.trim().chars();
    let says: String = says.next().into_iter().flat_map(char::to_uppercase).chain(says).collect();
    (!from.starts_with("systemd[")).then(|| (when.to_owned(), says))
}

impl Facts {
    pub fn read() -> Self {
        let kept = recordings_dir().ok().map(|dir| {
            let folders = std::fs::read_dir(dir).into_iter().flatten().flatten();
            let files = folders.filter_map(|f| std::fs::read_dir(f.path()).ok()).flatten().flatten();
            files.filter_map(|f| f.metadata().ok()).filter(std::fs::Metadata::is_file).map(|m| m.len()).sum()
        });
        let answer = Command::new("systemctl").args(["--user", "is-enabled", UNIT]).output().ok();
        let starts = answer.and_then(|a| match String::from_utf8_lossy(&a.stdout).trim() {
            "enabled" => Some(true),
            "disabled" => Some(false),
            _ => None,
        });
        let lines = log().unwrap_or_default();
        let lately = String::from_utf8_lossy(&lines).lines().rev().filter_map(log_line).enumerate()
            .filter(|(i, (_, says))| *i < NEWEST || is_problem(says)).map(|(_, line)| line).take(4 * NEWEST).collect();
        Self { kept, starts, lately }
    }

    /// Only for the next login: what runs now goes on.
    pub fn start_after_login(on: bool) {
        let _ = Command::new("systemctl").args(["--user", if on { "enable" } else { "disable" }, UNIT]).output();
    }
}

pub fn render(app: &MicApp, window: &Window, cx: &mut Context<MicApp>) -> Div {
    let check = app.firmware_check.as_ref().and_then(|c| c.as_ref().ok());
    let update_mode = check.is_some_and(|c| c.update_mode);
    // The check is from when the page opened, so it only counts while the service cannot say.
    let current = if app.connected {
        app.firmware().map(|f| f.to_string())
    } else {
        check.and_then(|c| c.connected.clone())
    };
    let latest = check
        .map(|c| c.latest.clone())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| Firmware::CURRENT.to_string());
    let up_to_date = !update_mode
        && (app.firmware().is_some_and(|f| f >= Firmware::CURRENT) || current.as_ref() == Some(&latest));
    let width = Width::of(window);
    let small = width == Width::Small;
    let first = if up_to_date { current_row(app, current, cx) } else { summary(app, current, &latest, update_mode, small, window, cx) };
    let update = match &app.firmware_check {
        Some(Err(why)) => Some(
            panel()
                .child(title("The update tool did not answer", 22.))
                .child(note(why.clone()))
                .child(div().flex().child(again(Look::Quiet, cx))),
        ),
        None => None,
        // Nobody needs three steps when there is nothing to update.
        Some(Ok(_)) if up_to_date && !app.update_tool && app.firmware_task.is_none() => None,
        Some(Ok(_)) => Some(steps(app, &latest, up_to_date, cx)),
    };
    let knob = mic_view::knob_press(app, cx);
    let computer = panel()
        .child(title("Sound processing on this computer", 22.))
        .child(toggle("studio", "Process microphone for all apps", app.studio.on, on_rack(theme::live()), cx, crate::studio_view::flip_all))
        .child(note("The steps De-noise, De-esser, Equaliser and Steady. Turning this off stops only these steps. The steps inside the mic still run.").max_w_full())
        .child(note("It delays your voice by 62 milliseconds, too little to notice in a call.").max_w_full());
    let tall = page::tall(window);
    let shows_log = !small && (tall || width == Width::Large);
    let log = (!shows_log && app.show_log).then(|| lately(app, false, false, cx));
    let state = std::iter::once(first).chain(update).chain([health(app, small, !shows_log, cx)]).chain(log);
    let sound = [computer, knob, recordings(app, cx), speech(app, cx)];
    // Folded, one card stands for both kinds of keys.
    let folds = small || header::low(window);
    let everywhere = (!folds || app.show_keys).then(|| commands(app, cx));
    let help = [Some(keys(app, folds, cx)), everywhere, Some(about(app, cx))];
    // One order at every size: the state, then what is set, then what is only read.
    if small {
        return page::stack().children(state).children(sound).children(help.into_iter().flatten());
    }
    // Every panel is as high as what it holds. Only the log takes the room that is left.
    let stand = |id: &'static str, width: Option<f32>, parts: Vec<Div>| page::column(id, width).children(parts.into_iter().map(|p| p.flex_none()));
    if tall {
        // The last card of a short column runs on to the foot of the longest one.
        let column = |mut parts: Vec<Div>| {
            let last = parts.pop().map(page::filled);
            div().flex().flex_col().flex_1().min_w_0().gap_4().children(parts.into_iter().map(|p| p.flex_none())).children(last)
        };
        let [keys, commands, about] = help;
        // How it is, what is set, and what is only read. Half a monitor has the keys under how it is.
        let columns = if width == Width::Large {
            let [computer, knob, recordings, speech] = sound;
            let set = [computer, knob, recordings].into_iter().chain(about).collect();
            vec![column(state.chain([speech]).collect()), column(set), column(keys.into_iter().chain(commands).collect())]
        } else {
            vec![column(state.chain(keys).collect()), column(sound.into_iter().chain(commands).chain(about).collect())]
        };
        // The log stands under them and takes the height that is left.
        return div().size_full().flex().justify_center().child(
            page::column("settings-main", None).max_w(px(2400.))
                .child(div().flex().flex_none().gap_4().children(columns))
                .child(lately(app, true, width == Width::Large, cx)).scrolls("settings-main"),
        );
    }
    if width == Width::Middle {
        // Split evenly at 1280x800 so neither column overflows while the other sits half empty.
        let [computer, knob, recordings, speech] = sound;
        let left = state.chain([computer]).collect();
        let right = [recordings, speech, knob].into_iter().chain(help.into_iter().flatten()).collect();
        return page::columns()
            .child(stand("settings-main", None, left).scrolls("settings-main"))
            .child(stand("settings-keys", Some(500.), right).scrolls("settings-keys"));
    }
    let state = stand("settings-main", None, state.collect()).child(lately(app, true, false, cx)).scrolls("settings-main");
    let [keys_card, commands_card, about_card] = help;
    let middle = sound.into_iter().chain(about_card).collect();
    page::columns()
        .child(state)
        .child(stand("settings-sound", None, middle).scrolls("settings-sound"))
        .child(stand("settings-keys", Some(440.), [keys_card, commands_card].into_iter().flatten().collect()).scrolls("settings-keys"))
}

/// Whether a line from the service log looks like a problem worth filtering to.
fn is_problem(says: &str) -> bool {
    // What the service was doing when it went wrong, as it writes these: "download https://...: the server sent nothing".
    const TASKS: [&str; 8] = ["listen to a call: ", "read the call from before: ", "save the call: ", "transcript of ", "cuts of ", "set the gain back: ", "dictation: ", "download "];
    if TASKS.iter().any(|task| says.to_lowercase().starts_with(task)) {
        return true;
    }
    // Only the good news goes, as the same line can hold bad news too. The space in front keeps "10 errors" a problem.
    let lower = [" 0 error", " no error", " no dropout", " 0 dropout"].iter().fold(format!(" {}", says.to_lowercase()), |s, ok| s.replace(ok, " "));
    [
        "lost the mic",
        "disconnected",
        "failed",
        "error",
        "dropout",
        "voice was cut",
        "noise got through",
        "bad request",
        "client is dropped",
        "no noise removal",
        "noise removal stopped",
        "no real-time priority",
        "could not",
        "cannot",
        "did not",
        "timed out",
        "warning",
    ]
    .iter()
    .any(|word| lower.contains(word))
}

/// What to say when the USB connection was lost more than once in the three days of the log, newest first. A mic that
/// comes back by itself still leaves a call without a voice for as long as it is gone.
fn came_off(log: &[(String, String)]) -> Option<String> {
    let lost: Vec<&str> = log.iter().filter(|(_, says)| says.starts_with("Lost the mic")).map(|(when, _)| when.as_str()).collect();
    if lost.len() < 2 {
        return None;
    }
    let (day, clock) = log_day_time(lost[0]);
    let clock = clock.get(..5).unwrap_or(clock);
    Some(format!(
        "Connected. Its USB connection was lost {} times in three days, last on {day} at {clock}. If you did not unplug it, try another cable or another USB port.",
        lost.len()
    ))
}

/// Splits `Dec 24 13:02:47` into `("24 Dec", "13:02:47")`.
fn log_day_time(when: &str) -> (String, &str) {
    let Some((day, clock)) = when.rsplit_once(' ') else {
        return (String::new(), when);
    };
    let day = match day.split_once(' ') {
        Some((month, num)) => format!("{} {month}", num.trim()),
        None => day.to_owned(),
    };
    (day, clock)
}

fn save_log_button(cx: &mut Context<MicApp>) -> Stateful<Div> {
    button("save-log", Some("download"), "Save the log", Look::Quiet, cx, |app, _, cx| app.save_log(cx))
        .tooltip(tip("The last three days of what the program in the background wrote down, to look into a problem or to send with a question."))
}

/// So many of the newest lines are shown. Problems count from the whole time.
const NEWEST: usize = 60;

/// What the program in the background wrote down, newest first. Problems alone take only the height they need.
/// The rest `fills` the height that is left, or has one of its own among other cards.
/// With `abreast` the days stand beside each other, as a line of the log is short.
fn lately(app: &MicApp, fills: bool, abreast: bool, cx: &mut Context<MicApp>) -> Div {
    let problems = app.log_problems;
    let mut days: Vec<Vec<Div>> = vec![vec![]];
    let mut last_day = String::new();
    for (i, (when, says)) in app.facts.lately.iter().enumerate().filter(|(i, (_, says))| if problems { is_problem(says) } else { *i < NEWEST }) {
        let (day, clock) = log_day_time(when);
        if !day.is_empty() && day != last_day {
            if abreast && !last_day.is_empty() {
                days.push(vec![]);
            }
            let rows = days.last_mut().expect("starts with one");
            rows.push(
                div()
                    .flex_none()
                    .pt(px(if rows.is_empty() { 4. } else { 12. }))
                    .pb(px(3.))
                    .text_size(px(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme::dim())
                    .child(day.clone()),
            );
            last_day = day;
        }
        let warn = is_problem(says);
        days.last_mut().expect("starts with one").push(
            div()
                .debug_selector(move || format!("log-line-{i}"))
                .flex()
                .flex_none()
                .items_start()
                .gap_3()
                .py(px(5.))
                .border_b_1()
                .border_color(theme::line().opacity(0.4))
                .child(div().flex_none().w(px(74.)).text_color(theme::dim()).child(clock.to_owned()))
                .child(div().flex_1().min_w_0().when(warn, |s| s.text_color(theme::amber())).child(says.clone())),
        );
    }
    let empty_note = if app.facts.lately.is_empty() {
        "Nothing was written down."
    } else {
        "No problems in the last three days."
    };
    let filter = toggle("log-problems", "Problems only", problems, on_rack(theme::live()), cx, move |app, cx| {
        app.log_problems = !problems;
        cx.notify();
    });
    let empty = days.iter().all(Vec::is_empty);
    let whole = !problems && fills;
    let list = div()
        .id("lately")
        .debug_selector(|| "lately".into())
        .flex()
        .flex_col()
        .w_full()
        .map(|s| if whole { s.h_full().pb_6() } else { s.max_h(px(if fills { 520. } else { 380. })).pb_1() })
        .px_3()
        .pt_1()
        .text_size(px(14.5))
        .map(|s| {
            let columns = days.into_iter().map(|rows| div().flex().flex_col().flex_1().min_w_0().children(rows));
            s.child(div().flex().flex_none().gap(px(36.)).children(columns))
        })
        .when(empty, |s| s.child(div().py_2().child(note(empty_note))))
        .scrolls("lately");
    let fade = div()
        .absolute()
        .left_0()
        .right_0()
        .bottom_0()
        .h(px(26.))
        .bg(linear_gradient(180., linear_color_stop(theme::well().opacity(0.0), 0.), linear_color_stop(theme::well(), 1.)));
    panel()
        .map(|s| if whole { s.flex_1().min_h(px(240.)) } else { s.flex_none() })
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_3()
                .child(title("What happened lately", 22.).flex_1().min_w_0())
                .child(filter)
                .child(save_log_button(cx)),
        )
        .child(note("From the log of the last three days, newest first. Save the log keeps all of it."))
        .children(app.log_saved.clone().map(|told| {
            let (glyph, colour, text) = match told {
                Ok(text) => ("check", theme::live(), text),
                Err(why) => ("triangle-alert", theme::amber(), why),
            };
            div().flex().items_center().gap_2().child(icon(glyph, 16., colour)).child(note(text).max_w_full().flex_1().min_w_0())
        }))
        .child(
            div()
                .relative()
                .when(whole, |s| s.flex_1().min_h_0())
                .rounded_md()
                .bg(theme::well())
                .overflow_hidden()
                .child(list)
                .when(whole && !empty, |s| s.child(fade)),
        )
}

/// Whether everything between the voice and the apps works, a line each, with what to do about it.
fn health(app: &MicApp, small: bool, with_log: bool, cx: &mut Context<MicApp>) -> Div {
    let row = |state: (&'static str, Hsla), name: &'static str, story: String| {
        let (glyph, colour) = state;
        div()
            .flex()
            .items_start()
            .gap_3()
            .py(px(8.))
            .border_t_1()
            .border_color(theme::line().opacity(0.5))
            .child(icon(glyph, 20., colour).flex_none())
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .when(small, |s| s.flex_col())
                    .when(!small, |s| s.gap_3())
                    .child(div().flex_none().w(px(118.)).font_weight(FontWeight::SEMIBOLD).child(name))
                    .child(note(story).max_w_full().flex_1().min_w_0().when(small, |s| s.flex_none())),
            )
    };
    let (good, bad, quiet) = (("check", theme::live()), ("triangle-alert", theme::amber()), ("info", theme::dim()));
    let mic = match &app.state.mic {
        None => row(bad, "The mic", "Not connected. Try the other end of its cable, or another USB port.".into()),
        Some(m) if m.muted => row(quiet, "The mic", "Connected, and muted. Nobody hears you.".into()),
        Some(_) => match came_off(&app.facts.lately) {
            // Unplugging it by hand looks the same from here, so this informs and does not warn.
            Some(story) => row(quiet, "The mic", story).debug_selector(|| "mic-came-off".into()),
            None => row(good, "The mic", "Connected over USB, 48 kHz.".into()),
        },
    };
    let mut other: Vec<&str> = app.state.listeners.iter().filter(|l| matches!(l.hears, Hears::Other(_))).map(|l| l.name.as_str()).collect();
    other.dedup();
    let ours = app.hearing();
    let hear = |names: &[&str]| format!("{} {}", names.join(" and "), if names.len() == 1 { "hears" } else { "hear" });
    let apps = match (ours.as_slice(), other.as_slice()) {
        ([], []) => row(quiet, "Your apps", "None is listening now.".into()),
        (ours, []) => row(good, "Your apps", format!("{} this mic.", hear(ours))),
        (_, other) => row(bad, "Your apps", format!("{} another mic. Choose the XDM-100 in its settings.", hear(other))),
    };
    let kept = &app.state.keeping_up;
    let time = match kept.minutes {
        0 => "the first minute".to_owned(),
        m if m < 60 => format!("{m} min"),
        m => format!("{} h {} min", m / 60, m % 60),
    };
    let times = |n: u32| match n {
        1 => "once".to_owned(),
        2 => "twice".to_owned(),
        n => format!("{n} times"),
    };
    let when = kept.last.map(|last| {
        let day = match when::short_date(last) {
            day if day == "Today" || day == "Yesterday" => day.to_lowercase(),
            day => format!("on {day}"),
        };
        format!(", last {day} at {}", when::clock(last))
    });
    let when = when.unwrap_or_default();
    let (state, told) = match (kept.breaks, kept.noisy) {
        (0, 0) if kept.minutes == 0 && app.studio.on && !ours.is_empty() => (good, "None so far.".to_owned()),
        (0, 0) if kept.minutes == 0 => (quiet, "None. They are counted while an app listens and the sound processing is on.".to_owned()),
        (0, 0) => (good, format!("None in {time} of listening.")),
        (0, noisy) => (bad, format!("Some noise got through {} in {time}{when}, because this computer was too busy. Your voice was never cut.", times(noisy))),
        (breaks, _) => (bad, format!("Your voice cut out {} in {time}{when}. This computer was too busy.", times(breaks))),
    };
    // What takes the most work can be turned down or off, which is the one thing to do about it here.
    let lighter = (state == bad && app.studio.on && app.studio.clean.on).then(|| {
        button("lighter", None, "Open De-noise", Look::Quiet, cx, |app, _, cx| {
            app.step = Part::Clean;
            app.open_page(Page::Mic, cx);
        })
        .flex_none()
        .tooltip(tip("Noise removal needs the most work of all steps. Turned off, a busy computer keeps up more easily."))
    });
    let dropouts = row(state, "Dropouts", told).children(lighter).debug_selector(move || format!("kept-{}", state.0));
    let model = if app.state.words.model == Model::Ready {
        row(good, "Speech to text", "Ready. 25 languages, on this computer only.".into())
    } else {
        row(quiet, "Speech to text", "Not downloaded. You need it to dictate and for transcripts.".into())
    };
    panel()
        .gap(px(0.))
        .child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .pb_3()
                .child(title("Is everything working?", 22.).flex_1().min_w_0())
                .when(with_log, |s| {
                    s.child(button("show-log", None, if app.show_log { "Hide the log" } else { "Show the log" }, Look::Quiet, cx, |app, _, cx| {
                        app.show_log = !app.show_log;
                        cx.notify();
                    }).tooltip(tip("What the program in the background wrote down in the last three days, and a button to save it.")))
                }),
        )
        .child(mic)
        .child(apps)
        .child(dropouts)
        .child(model)
}

/// Where recordings are, and how much room they take.
fn recordings(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    let dir = recordings_dir().ok();
    let place = dir.as_ref().map(|d| match std::env::home_dir().and_then(|home| Some(d.strip_prefix(home).ok()?.to_owned())) {
        Some(inside) => format!("~/{}", inside.display()),
        None => d.display().to_string(),
    });
    let count = app.recordings.len();
    let much = app.facts.kept.map(|bytes| match bytes as f64 / 1e6 {
        mb if mb < 1000.0 => format!("{mb:.0} MB"),
        mb => format!("{:.1} GB", mb / 1000.0),
    });
    panel()
        .child(title("Recordings", 22.))
        .child(
            div().flex().items_baseline().gap_2()
                .child(title(format!("{count} {}", if count == 1 { "recording" } else { "recordings" }), 18.))
                .children(much.map(|much| div().text_color(theme::dim()).child(format!("{much} on your disk")))),
        )
        .children(place.map(|place| {
            let full = place.clone();
            // The end tells more than the beginning.
            let place = match place.rsplitn(3, '/').collect::<Vec<_>>().as_slice() {
                [last, above, _] if place.len() > 44 => format!("…/{above}/{last}"),
                _ => place,
            };
            div()
                .id("recordings-path")
                .flex()
                .items_center()
                .gap_2()
                .pl_3()
                .rounded_md()
                .bg(theme::well())
                .tooltip(tip(full))
                .child(div().flex_1().min_w_0().truncate().py(px(6.)).font_family("monospace").text_size(px(13.)).child(place))
                .children(dir.map(|dir| {
                    button("open-recordings", Some("folder-open"), "Open", Look::Quiet, cx, move |_, _, cx| cx.open_with_system(&dir))
                }))
        }))
}

/// The keys of this window. Where there is little room they are shown on demand.
fn keys(app: &MicApp, folds: bool, cx: &mut Context<MicApp>) -> Div {
    let cap = |key: &'static str| {
        div()
            .px_2()
            .min_w(px(30.))
            .flex()
            .justify_center()
            .rounded_sm()
            .bg(theme::well())
            .border_1()
            .border_color(theme::line())
            .text_size(px(13.5))
            .font_weight(FontWeight::SEMIBOLD)
            .child(key)
    };
    let row = |does: &'static str, keys: &[&'static str]| {
        div()
            .flex()
            .items_center()
            .gap(px(5.))
            .py(px(5.))
            .border_b_1()
            .border_color(theme::line().opacity(0.5))
            .child(div().flex_1().min_w_0().child(does))
            .children(keys.iter().map(|key| cap(key)))
    };
    let shown = !folds || app.show_keys;
    let head = div().flex().items_center().gap_3().child(title(if folds { "Keys" } else { "Keys in this window" }, 22.).flex_1().min_w_0()).when(folds, |s| {
        s.child(button("show-keys", None, if shown { "Hide" } else { "Show" }, Look::Quiet, cx, |app, _, cx| {
            app.show_keys = !app.show_keys;
            cx.notify();
        }))
    });
    if !shown {
        return panel().child(head).child(note("The keys of this window, and commands for keys that work everywhere."));
    }
    let items = [
        row("Mute and unmute", &["Ctrl", "M"]),
        row("Find a sound, a page or something said", &["Ctrl", "K"]),
        row("The pages, from top to bottom", &["Ctrl", "1 to 7"]),
        row("Play a pad, on its page or the mixer", &["1 to 8"]),
        row("Mark this moment of a call, on its page", &["M"]),
        row("Undo a change to your sound", &["Ctrl", "Z"]),
        row("Do it again", &["Ctrl", "Shift", "Z"]),
        row("Next control", &["Tab"]),
        row("Turn the dial you are on", &["↑", "↓"]),
        row("Change sound while comparing", &["1 to 6"]),
        row("Play and stop while comparing", &["Space"]),
    ];
    panel().gap(px(0.)).child(head.pb_2()).children(items)
}

/// What a key of the desktop can do while this window is closed.
fn commands(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    let mut row = |id: &'static str, does: &'static str, command: &'static str| {
        div()
            .flex()
            .items_center()
            .gap_3()
            .w_full()
            .pl_3()
            .rounded_md()
            .bg(theme::well())
            .child(div().flex_none().w(px(124.)).truncate().child(does))
            .child(div().flex_1().min_w_0().truncate().font_family("monospace").text_size(px(13.)).text_color(theme::dim()).child(command))
            .child(copy_button(app, id, "", Look::Quiet, cx, move |_| command.into()).tooltip(tip("Copy the command")))
    };
    let rows = [
        row("copy-mute", "Mute", "xdm100d mute toggle"),
        row("copy-dictate", "Dictate", "xdm100d dictate toggle"),
        row("copy-mark", "Mark a moment", "xdm100d call mark"),
    ];
    panel()
        .child(title("Keys that work everywhere", 22.))
        .child(note("Give a command a key in your desktop's shortcut settings. It works with this window closed."))
        .children(rows)
}

fn about(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    panel()
        .child(title("This program", 22.))
        .children(app.facts.starts.map(|on| {
            toggle("after-login", "Start after login", on, on_rack(theme::live()), cx, move |app: &mut MicApp, cx: &mut Context<MicApp>| {
                app.facts.starts = Some(!on);
                cx.background_executor().spawn(async move { Facts::start_after_login(!on) }).detach();
                cx.notify();
            })
        }))
        .when(app.facts.starts.is_some(), |s| s.child(note("Your sound, notes and dictation work in the background, without this window.")))
        .child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(div().flex_1().min_w_0().text_color(theme::dim()).child(concat!("Version ", env!("CARGO_PKG_VERSION"), ", open source")))
                .child(button("source", Some("globe"), "Source code", Look::Quiet, cx, |_, _, cx| cx.open_url(SOURCE))),
        )
}

/// The speech model that writes recordings down.
fn speech(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    panel().child(title("Speech to text", 22.)).children(model(app, cx))
}

fn model(app: &MicApp, cx: &mut Context<MicApp>) -> Vec<Div> {
    let sure = app.confirm == Some(Confirm::DeleteModel);
    let line = |words: &'static str| div().flex().items_center().gap_3().child(note(words).max_w_full().flex_1().min_w_0());
    let always = div().child(always(app, "always-transcribe", cx));
    if app.state.words.model != Model::Ready {
        return vec![
            always,
            line("Needs the speech model, which you download on the page Dictate.").child(button(
                "to-dictate",
                Some("keyboard"),
                "Open Dictate",
                Look::Quiet,
                cx,
                |app, _, cx| app.open_page(crate::app::Page::Dictation, cx),
            )),
        ];
    }
    if !sure {
        let delete = button("delete-model", Some("trash-2"), "Delete the model", Look::Quiet, cx, |app, _, cx| {
            app.confirm = Some(Confirm::DeleteModel);
            cx.notify();
        });
        return vec![always, line("The speech model takes 672 MB of your disk.").child(delete.tooltip(tip("Delete the speech model")))];
    }
    vec![
        always,
        line("Delete the speech model? Your transcripts stay. To dictate again you have to download it again."),
        div()
            .flex()
            .gap_2()
            .child(button("delete-model-yes", None, "Delete", Look::Lit(theme::red()), cx, |app, _, cx| {
                app.confirm = None;
                app.send(Request::RemoveModel);
                cx.notify();
            }))
            .child(button("delete-model-no", None, "Keep it", Look::Quiet, cx, |app, _, cx| {
                app.confirm = None;
                cx.notify();
            })),
    ]
}

fn again(look: Look, cx: &mut Context<MicApp>) -> Stateful<Div> {
    button("check-again", Some("refresh-cw"), "Check again", look, cx, |app, _, cx| {
        app.firmware_check = None;
        let _ = app.workers.firmware.send(FirmwareRequest::Check);
        cx.notify();
    })
}

/// A mic that needs nothing takes one line, so that the page begins with what can be wrong or set.
fn current_row(app: &MicApp, current: Option<String>, cx: &mut Context<MicApp>) -> Div {
    let version = current.map(|v| format!("Version {v}, the newest RØDE has made.")).unwrap_or_default();
    let checked = app.checked.map(|at| format!(" Checked {} at {}.", when::day(at).to_lowercase(), when::clock(at))).unwrap_or_default();
    let tool = app.firmware_check.as_ref().is_some_and(Result::is_ok).then(|| {
        let (label, open) = if app.update_tool { ("Hide the update tool", false) } else { ("Update tool", true) };
        button("update-tool", Some("cpu"), label, Look::Quiet, cx, move |app, _, cx| {
            app.update_tool = open;
            cx.notify();
        })
        .tooltip(tip("Download the update to keep it, or test the tool on a pretend mic."))
    });
    panel()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap_3()
        .child(icon("check", 26., theme::live()).flex_none())
        .child(div().flex_1().min_w(px(260.)).child(title("Your mic is up to date", 22.)).child(note(format!("{version}{checked}"))))
        .child(div().flex().flex_none().gap_2().child(again(Look::Quiet, cx)).children(tool))
}

fn summary(
    app: &MicApp,
    current: Option<String>,
    latest: &str,
    update_mode: bool,
    small: bool,
    window: &Window,
    cx: &mut Context<MicApp>,
) -> Div {
    let (heading, story) = if update_mode {
        (
            "The mic is waiting to finish an update".to_owned(),
            "An update stopped part way. The mic is not broken: press Install below and it carries \
             on.",
        )
    } else if current.is_some() {
        (
            format!("Version {latest} is ready for your mic"),
            "It lets the noise gate dials reach every app, and lets you hear yourself in \
             headphones plugged into the mic. The mic works fine without it.",
        )
    } else {
        (
            "No mic connected".to_owned(),
            "Plug in the XDM-100 to see its version. You can download the update without it.",
        )
    };
    let huge = header::huge(window);
    let version = |label: &'static str, number: String| {
        div()
            .child(div().text_size(px(14.)).child(label))
            .child(title(number, if huge { 72. } else { 54. }))
    };
    let line = if app.state.mic.is_some() { "RØDE XDM-100, connected over USB" } else { "RØDE XDM-100" };
    plate(theme::compressor())
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(if small { 14. } else { 24. }))
        .px(px(if small { 18. } else { 30. }))
        .py(px(if small { 14. } else { 24. }))
        // The stand goes down to the edge of the plate.
        .when(!small, |s| {
            s.child(hero::portrait(280., app.state.mic.is_some().then(theme::live), window).mb(px(-24.)).mt(px(-8.)))
        })
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w(px(300.))
                .gap_2()
                .child(div().font_weight(FontWeight::SEMIBOLD).child(line))
                .child(title(heading, if huge { 42. } else { 30. }))
                .child(div().max_w(px(560.)).line_height(px(21.)).child(story))
                .child(div().flex().pt_2().child(again(Look::Ink, cx))),
        )
        .child(div().flex().flex_none().items_end().gap_6().map(|s| match current {
            Some(current) => s
                .child(version("On the mic", current))
                .child(div().pb_2().child(title("→", 40.)))
                .child(version("New", latest.to_owned())),
            None => s.child(version("Newest", latest.to_owned())),
        }))
}

#[derive(Clone, Copy, PartialEq)]
enum Step {
    Done,
    Now,
    Later,
}

fn step(number: u8, name: &'static str, state: Step, story: String, action: Div) -> Div {
    let colour = match state {
        Step::Done => theme::live(),
        Step::Now => theme::amber(),
        Step::Later => theme::raised(),
    };
    let ink = if state == Step::Later { theme::dim() } else { theme::ink() };
    div()
        .flex()
        .items_start()
        .gap_4()
        .child(
            div()
                .flex_none()
                .size(px(44.))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(colour)
                .text_color(ink)
                .child(if state == Step::Done {
                    icon("check", 24., ink).into_any_element()
                } else {
                    title(number.to_string(), 24.).into_any_element()
                }),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap_2()
                .child(title(name, 23.))
                .child(note(story))
                .child(action),
        )
}

fn bar(progress: &Progress) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .max_w(px(620.))
        .child(
            div()
                .flex()
                .justify_between()
                .child(progress.message.clone())
                .child(div().font_weight(FontWeight::SEMIBOLD).child(format!("{:.0}%", progress.percent))),
        )
        .child(
            div().h(px(16.)).p(px(3.)).rounded_md().bg(theme::well()).child(
                div()
                    .h_full()
                    .rounded_sm()
                    .w(gpui::relative((progress.percent / 100.0).clamp(0.01, 1.0)))
                    .bg(theme::amber()),
            ),
        )
}

/// What a step shows under its words: its progress, how it ended, or its button.
fn action(app: &MicApp, task: FirmwareTask, idle: Div) -> Div {
    match &app.firmware_task {
        Some((running, progress)) if *running == task => {
            if !progress.done {
                bar(progress)
            } else if let Some(error) = &progress.error {
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .gap_2()
                            .max_w(px(620.))
                            .child(icon("triangle-alert", 20., theme::amber()))
                            .child(div().flex_1().min_w_0().child(error.clone())),
                    )
                    .child(idle)
            } else {
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .when(!progress.message.is_empty(), |s| s.child(progress.message.clone()))
                    .child(idle)
            }
        }
        _ => idle,
    }
}

fn steps(app: &MicApp, latest: &str, up_to_date: bool, cx: &mut Context<MicApp>) -> Div {
    let Some(Ok(check)) = &app.firmware_check else {
        return div();
    };
    let busy = app.firmware_busy();
    let row = || div().flex().flex_wrap().items_center().gap_3();
    let run = |id: &'static str, glyph, label: &'static str, main: bool, task, cx: &mut Context<MicApp>| {
        // Nothing asks for attention while there is nothing to update.
        let main = main && !up_to_date;
        if busy {
            return blocked(id, label, "Another step is running");
        }
        let look = if main { Look::Lit(theme::amber()) } else { Look::Quiet };
        button(id, Some(glyph), label, look, cx, move |app, _, cx| app.run_firmware(task, cx))
    };

    let fetch = row().child(run(
        "fw-download",
        "download",
        if check.cached { "Download again" } else { "Download" },
        !check.cached,
        FirmwareTask::Fetch,
        cx,
    ));
    let rehearse = if check.cached {
        row().child(run(
            "fw-rehearse",
            "play",
            if app.rehearsed { "Test again" } else { "Run the test" },
            !app.rehearsed,
            FirmwareTask::Rehearse,
            cx,
        ))
    } else {
        row().child(blocked("fw-rehearse", "Run the test", "Download the update first"))
    };

    let failing: Vec<_> = check.checks.iter().filter(|c| !c.ok).collect();
    let access = failing.iter().any(|c| c.name == "permission");
    let sure = app.confirm == Some(Confirm::Install);
    let mut checks = div().flex().flex_col().gap_1();
    for item in &check.checks {
        checks = checks.child(
            div()
                .flex()
                .items_start()
                .gap_2()
                .max_w(px(680.))
                .child(div().pt(px(4.)).child(lamp(true, if item.ok { theme::live() } else { theme::red() }, 11.)))
                .child(div().flex_1().min_w_0().child(item.detail.clone())),
        );
    }
    let install = if up_to_date {
        row().child(blocked("fw-install", "Nothing to install", "Your mic already has this version"))
    } else if sure {
        div()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .rounded_lg()
            .bg(theme::raised())
            .child(title("Install it on your mic now?", 21.))
            .child(note(
                "Leave the mic plugged in and the laptop on until it finishes, about a minute. The \
                 mic is silent meanwhile. RØDE gives no way back to the old version.",
            ).text_color(theme::text()))
            .child(
                row()
                    .child(button("fw-install-yes", Some("check"), "Yes, install it", Look::Lit(theme::amber()), cx, |app, _, cx| {
                        app.run_firmware(FirmwareTask::Install, cx)
                    }))
                    .child(button("fw-install-no", None, "Not now", Look::Quiet, cx, |app, _, cx| {
                        app.confirm = None;
                        cx.notify();
                    })),
            )
    } else if !check.cached {
        row().child(blocked("fw-install", "Install", "Download the update first"))
    } else if !failing.is_empty() {
        row()
            .child(blocked("fw-install", "Install", "Fix the red items first"))
            .when(access, |s| {
                s.child(run("fw-allow", "check", "Allow access", true, FirmwareTask::AllowAccess, cx))
            })
    } else if busy {
        row().child(blocked("fw-install", "Install", "Another step is running"))
    } else {
        row().child(button("fw-install", Some("cpu"), "Install", Look::Lit(theme::amber()), cx, |app, _, cx| {
            app.confirm = Some(Confirm::Install);
            cx.notify();
        }))
    };
    let install = match &app.firmware_task {
        Some((FirmwareTask::AllowAccess, _)) => action(app, FirmwareTask::AllowAccess, install),
        _ => action(app, FirmwareTask::Install, install),
    };

    let after = |done: bool| if done { Step::Now } else { Step::Later };
    panel()
        .gap_6()
        .p_6()
        .child(div().flex().flex_col().gap_1().child(title("Update tool", 22.)).child(note(if up_to_date {
            "Your mic already has this version. You can still keep a copy of the update, and see the tool work on a pretend mic."
        } else {
            "Three steps, one after the other."
        })))
        .child(step(
            1,
            "Download",
            if check.cached { Step::Done } else { after(!up_to_date) },
            if check.cached {
                format!("Version {latest} is on this computer, checked against RØDE's original.")
            } else {
                format!("Gets version {latest} from RØDE's website (59 MB) and checks that it is genuine.")
            },
            action(app, FirmwareTask::Fetch, fetch),
        ))
        .child(step(
            2,
            "Test run",
            if app.rehearsed { Step::Done } else { after(check.cached && !up_to_date) },
            "Does the whole update on a pretend mic inside this computer. Your mic is not touched. \
             You can skip it."
                .into(),
            action(app, FirmwareTask::Rehearse, rehearse),
        ))
        .child(step(
            3,
            "Install",
            after(check.cached && !up_to_date),
            "Writes the new version to the mic, then checks that the mic reports it. If the cable \
             comes out half way, plug it back in and press Install again."
                .into(),
            div()
                .flex()
                .flex_col()
                .gap_3()
                .when(!up_to_date && !check.checks.is_empty(), |s| s.child(checks))
                .child(install),
        ))
}

#[cfg(test)]
mod tests {
    use super::{is_problem, log_day_time, log_line};

    #[test]
    fn the_log_is_shown_without_the_lines_of_systemd() {
        let ours = log_line("Dec 24 05:55:33 xdm100d[1350559]: lost the mic: Broken pipe (os error 32)");
        assert_eq!(ours, Some(("Dec 24 05:55:33".into(), "Lost the mic: Broken pipe (os error 32)".into())));
        assert_eq!(log_line("Dec 24 05:55:33 systemd[1205]: Stopped the service."), None);
        assert_eq!(log_line("-- No entries --"), None);
        assert_eq!(log_line(""), None);
    }

    #[test]
    fn only_real_problems_match_the_log_filter() {
        for problem in [
            "Lost the mic: Broken pipe (os error 32)",
            "XDM-100 disconnected",
            "Failed to start studio sound: device busy",
            "No noise removal: model did not load",
            "Download https://example.org/model: the server sent nothing",
            "0 dropouts, 2 errors",
            "No errors, XDM-100 disconnected",
        ] {
            assert!(is_problem(problem), "should match: {problem}");
        }
        for harmless in [
            "Teams started to listen",
            "XDM-100 connected, firmware 1.1.0",
            "0 errors, nothing lost",
            "No dropouts in 2 h",
        ] {
            assert!(!is_problem(harmless), "should not match: {harmless}");
        }
        assert_eq!(log_day_time("Dec 24 13:02:47"), ("24 Dec".into(), "13:02:47"));
    }
}
