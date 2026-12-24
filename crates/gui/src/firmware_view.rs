//! The Settings page: what the mic runs and updating it in three steps, and what is set once.
use crate::{
    app::{Confirm, MicApp, Page},
    controls::{Look, blocked, button, icon, lamp, note, on_rack, panel, plate, tip, title, toggle},
    dictation_view::SIZE,
    header, hero, mic_view,
    page::{self, Width},
    sound_view::Step as Part,
    theme,
    transcript_view::{always, copy_button},
    when,
    workers::{FirmwareRequest, FirmwareTask, Progress},
};
use gpui::{Context, Div, FontWeight, Hsla, PathBuilder, SharedString, Stateful, Window, canvas, div, point, prelude::*, px};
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
    (!from.starts_with("systemd[")).then(|| (when.to_owned(), says.trim().to_owned()))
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
        let lately = String::from_utf8_lossy(&lines).lines().rev().filter_map(log_line).take(60).collect();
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
    let first = summary(app, current, &latest, up_to_date, update_mode, small, window, cx);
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
        .child(toggle("studio", "De-noise, De-esser, Equaliser and Steady", app.studio.on, on_rack(theme::live()), cx, crate::studio_view::flip_all))
        .child(note("It runs for every app and delays your voice by 0.06 seconds, which nobody notices on a call. Off, apps get the mic as it is.").max_w_full());
    let state = std::iter::once(first).chain(update).chain([health(app, small, cx)]);
    let sound = [computer, knob, recordings(app, cx), speech(app, cx)];
    let help = [keys(app, small || header::low(window), cx), commands(app, cx), about(app, cx)];
    // One order at every size: the state, then what is set, then what is only read.
    if small {
        return page::stack().children(state).children(sound).children(help).child(where_to_speak(window));
    }
    // Every panel is as high as what it holds.
    let stand = |id: &'static str, width: Option<f32>, parts: Vec<Div>| page::column(id, width).children(parts.into_iter().map(|p| p.flex_none()));
    if width == Width::Middle {
        let main = page::column("settings-main", None).children(state.chain(sound).map(|p| p.flex_none()));
        let help = help.into_iter().chain([where_to_speak(window)]).collect();
        return page::columns()
            .child(main.when(page::tall(window), |s| s.child(lately(app))))
            .child(stand("settings-keys", Some(400.), help));
    }
    let columns = page::columns()
        .child(stand("settings-main", None, state.chain([where_to_speak(window)]).collect()))
        .child(stand("settings-sound", None, sound.into()))
        .child(stand("settings-keys", Some(440.), help.into()));
    if !page::tall(window) {
        return columns;
    }
    // Lines of a set width in the middle, and the log under them down to the edge.
    page::columns()
        .flex_col()
        .max_w(px(2300.))
        .self_center()
        .child(columns.h_auto().flex_none())
        .child(lately(app))
}

/// What the program in the background wrote down, newest first, as high as the room that is left.
fn lately(app: &MicApp) -> Div {
    let lines = app.facts.lately.iter().map(|(when, says)| {
        div()
            .flex()
            .flex_none()
            .gap_4()
            .py(px(5.))
            .border_b_1()
            .border_color(theme::line().opacity(0.4))
            .child(div().flex_none().w(px(130.)).text_color(theme::dim()).child(when.clone()))
            .child(div().flex_1().min_w_0().child(says.clone()))
    });
    let empty = app.facts.lately.is_empty();
    panel()
        // As high as its lines, and it scrolls where the window ends first.
        .flex_initial()
        .min_h(px(220.))
        .child(title("What happened lately", 22.))
        .child(note("From the log of the last three days, newest first. Save the log above keeps all of it."))
        .child(
            div()
                .id("lately")
                .debug_selector(|| "lately".into())
                .flex()
                .flex_col()
                .flex_initial()
                .min_h_0()
                .overflow_y_scroll()
                .text_size(px(14.5))
                .children(lines)
                .when(empty, |s| s.child(note("Nothing was written down."))),
        )
}

/// How far from the mic to speak, drawn to scale. The distances and the end to speak into are from RØDE's own guide.
fn where_to_speak(window: &Window) -> Div {
    /// Centimetres from one side of the picture to the other.
    const SHOWN: f32 = 34.0;
    let mic = 150.;
    let zones = [(5.0, theme::amber()), (15.0, theme::live()), (30.0, theme::phones())];
    let picture = canvas(|_, _, _| (), move |area, (), window, _| {
        let scale = f32::from(area.size.width) / SHOWN;
        let from = point(area.right(), area.center().y);
        let at = |cm: f32, turn: f32| point(from.x - px(cm * scale * turn.cos()), from.y + px(cm * scale * turn.sin()));
        // As wide as the height allows for the farthest one, so that no arc is cut.
        let open = (f32::from(area.size.height) * 0.48 / (30.0 * scale)).clamp(0.1, 0.9).asin();
        let arc = |cm: f32| (0..=40).map(move |i| at(cm, open * (i as f32 / 20.0 - 1.0)));
        let mut inner = 0.0;
        for (outer, colour) in zones {
            let mut zone = PathBuilder::fill();
            zone.move_to(at(inner, -open));
            arc(outer).for_each(|p| zone.line_to(p));
            arc(inner).collect::<Vec<_>>().into_iter().rev().for_each(|p| zone.line_to(p));
            zone.close();
            if let Ok(zone) = zone.build() {
                window.paint_path(zone, colour.opacity(if outer == 15.0 { 0.42 } else { 0.16 }));
            }
            let edge: Vec<_> = arc(outer).collect();
            crate::history::stroke(&edge, if outer == 15.0 { 3.0 } else { 1.5 }, colour.opacity(0.9), window);
            inner = outer;
        }
    });
    let mark = |cm: f32, words: &'static str| {
        div()
            .absolute()
            // On the middle line, just inside its arc.
            .top(gpui::relative(0.5))
            .mt(px(-12.))
            .right(gpui::relative(cm / SHOWN))
            .mr(px(-68.))
            .w(px(60.))
            .text_size(px(13.5))
            .font_weight(FontWeight::SEMIBOLD)
            .child(words)
    };
    let zone = |colour: Hsla, name: &'static str, story: &'static str| {
        div()
            .flex_1()
            .min_w(px(110.))
            .child(div().flex().items_center().gap_2().child(lamp(true, colour, 12.)).child(title(name, 18.)))
            .child(note(story).text_size(px(14.)).line_height(px(19.)))
    };
    let zones = [
        zone(theme::phones(), "Further away", "Thinner, and the room and the keys come up."),
        zone(theme::live(), "A hand's width", "Clear, full and even. The best place."),
        zone(theme::amber(), "Closer", "Deep and warm, but P and B pop."),
    ];
    let intro = "Into the end of the mic, not its side. It hears least from behind, so that is the place for the keyboard.";
    let picture = div()
        .relative()
        .h(px(150.))
        .rounded_md()
        .bg(theme::well())
        .overflow_hidden()
        // The front of the mic is a third down its picture, where the arcs begin.
        .child(hero::portrait(mic, Some(theme::live()), window).absolute().right(px(10.)).top(gpui::relative(0.5)).mt(px(-0.31 * mic * hero::TALL)))
        .child(div().absolute().top_0().bottom_0().left(px(12.)).right(px(mic + 6.)).child(picture.absolute().size_full()).child(mark(5., "5 cm")).child(mark(15., "15 cm")).child(mark(30., "30 cm")));
    panel()
        .child(title("Where to speak", 22.))
        .child(note(intro).max_w_full())
        .child(picture)
        .child(div().flex().gap_3().children(zones))
}

fn number(what: impl Into<SharedString>, value: String) -> Div {
    div().flex().flex_col().child(title(value, 34.)).child(div().text_color(theme::dim()).child(what.into()))
}

/// Whether everything between the voice and the apps works, a line each, with what to do about it.
fn health(app: &MicApp, small: bool, cx: &mut Context<MicApp>) -> Div {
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
        Some(_) => row(good, "The mic", "Connected over USB, 48 kHz.".into()),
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
        1 => "Once".to_owned(),
        2 => "Twice".to_owned(),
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
        (0, noisy) => (bad, format!("None in {time}. {} some noise got through{when}, because this computer was too busy.", times(noisy))),
        (breaks, _) => (bad, format!("{} in {time} your voice was cut{when}. This computer was too busy.", times(breaks))),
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
        row(good, "Speech to text", format!("Ready. 25 languages, on this computer only, {SIZE}."))
    } else {
        row(quiet, "Speech to text", "Not downloaded. You need it to dictate and for transcripts.".into())
    };
    let log = button("save-log", Some("download"), "Save the log", Look::Quiet, cx, |app, _, cx| app.save_log(cx))
        .tooltip(tip("The last three days of what the program in the background wrote down, to look into a problem or to send with a question."));
    panel()
        .gap(px(0.))
        .child(div().flex().items_center().gap_3().pb_3().child(title("Is everything working?", 22.).flex_1().min_w_0()).child(log))
        .child(mic)
        .child(apps)
        .child(dropouts)
        .child(model)
        .children(app.log_saved.clone().map(|told| row(if told.is_ok() { good } else { bad }, "The log", told.unwrap_or_else(|why| why))))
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
            div()
                .flex()
                .gap_8()
                .child(number(if count == 1 { "recording" } else { "recordings" }, count.to_string()))
                .children(much.map(|much| number("on your disk", much))),
        )
        .children(place.map(|place| {
            // The end tells more than the beginning.
            let place = match place.rsplitn(3, '/').collect::<Vec<_>>().as_slice() {
                [last, above, _] if place.len() > 44 => format!("…/{above}/{last}"),
                _ => place,
            };
            div()
                .flex()
                .items_center()
                .gap_2()
                .pl_3()
                .rounded_md()
                .bg(theme::well())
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
    let head = div().flex().items_center().gap_3().child(title("Keys in this window", 22.).flex_1().min_w_0()).when(folds, |s| {
        s.child(button("show-keys", None, if shown { "Hide" } else { "Show" }, Look::Quiet, cx, |app, _, cx| {
            app.show_keys = !app.show_keys;
            cx.notify();
        }))
    });
    if !shown {
        return panel().child(head);
    }
    panel()
        .gap(px(0.))
        .child(head.pb_2())
        .child(row("Mute and unmute", &["Ctrl", "M"]))
        .child(row("Find a sound, a page or something said", &["Ctrl", "K"]))
        .child(row("The pages, from top to bottom", &["Ctrl", "1 to 7"]))
        .child(row("Undo a change to your sound", &["Ctrl", "Z"]))
        .child(row("Do it again", &["Ctrl", "Shift", "Z"]))
        .child(row("Next control", &["Tab"]))
        .child(row("Turn the dial you are on", &["↑", "↓"]))
        .child(row("Change sound while comparing", &["1 to 6"]))
        .child(row("Play and stop while comparing", &["Space"]))
}

/// What a key of the desktop can do while this window is closed.
fn commands(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    let mut row = |id: &'static str, does: &'static str, command: &'static str| {
        div()
            .flex()
            .items_center()
            .gap_2()
            .pl_3()
            .rounded_md()
            .bg(theme::well())
            .child(div().flex_1().min_w_0().truncate().child(does))
            .child(div().flex_none().font_family("monospace").text_size(px(13.)).text_color(theme::dim()).child(command))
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

#[allow(clippy::too_many_arguments)]
fn summary(
    app: &MicApp,
    current: Option<String>,
    latest: &str,
    up_to_date: bool,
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
    } else if up_to_date {
        (
            "Your mic is up to date".to_owned(),
            "It runs the newest software RØDE has made for it.",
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
    // In three columns the banner has a third of the window.
    let slim = up_to_date && !small && !huge && Width::of(window) == Width::Large;
    let checked = app.checked.map(|at| format!(" Checked {} at {}.", when::day(at).to_lowercase(), when::clock(at))).filter(|_| up_to_date);
    let story = format!("{story}{}", checked.unwrap_or_default());
    let version = |label: &'static str, number: String| {
        div()
            .child(div().text_size(px(14.)).child(label))
            .child(title(number, if huge { 72. } else if slim { 44. } else { 54. }))
    };
    let line = if app.state.mic.is_some() { "RØDE XDM-100, connected over USB" } else { "RØDE XDM-100" };
    let buttons = div()
        .flex()
        .flex_wrap()
        .gap_2()
        .child(again(Look::Ink, cx))
        .when(up_to_date && app.firmware_check.as_ref().is_some_and(Result::is_ok), |s| {
            let (label, open) = if app.update_tool { ("Hide the update tool", false) } else { ("Update tool", true) };
            s.child(
                button("update-tool", Some("cpu"), label, Look::Ink, cx, move |app, _, cx| {
                    app.update_tool = open;
                    cx.notify();
                })
                .tooltip(tip("Download the update to keep it, or test the tool on a pretend mic.")),
            )
        });
    plate(if up_to_date { theme::gate() } else { theme::compressor() })
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(if small || slim { 14. } else { 24. }))
        .px(px(if small || slim { 18. } else { 30. }))
        .py(px(if small || up_to_date { 14. } else { 24. }))
        // The stand goes down to the edge of the plate.
        .when(!small, |s| {
            let wide = match (up_to_date, huge) {
                (true, false) => if slim { 130. } else { 170. },
                (true, true) => 250.,
                (false, _) => 280.,
            };
            s.child(hero::portrait(wide, app.state.mic.is_some().then(theme::live), window).mb(px(if up_to_date { -14. } else { -24. })).mt(px(-8.)))
        })
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w(px(if slim { 260. } else { 300. }))
                .gap_2()
                .child(div().font_weight(FontWeight::SEMIBOLD).child(line))
                .child(title(heading, if huge { 42. } else { 30. }))
                .child(div().max_w(px(560.)).line_height(px(21.)).child(story))
                .child(buttons.pt_2()),
        )
        .child(div().flex().flex_none().items_end().gap_6().map(|s| match current {
            Some(current) => s.child(version("On the mic", current)).when(!up_to_date, |s| {
                s.child(div().pb_2().child(title("→", 40.))).child(version("New", latest.to_owned()))
            }),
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
    use super::log_line;

    #[test]
    fn the_log_is_shown_without_the_lines_of_systemd() {
        let ours = log_line("Dec 24 05:55:33 xdm100d[1350559]: lost the mic: Broken pipe (os error 32)");
        assert_eq!(ours, Some(("Dec 24 05:55:33".into(), "lost the mic: Broken pipe (os error 32)".into())));
        assert_eq!(log_line("Dec 24 05:55:33 systemd[1205]: Stopped the service."), None);
        assert_eq!(log_line("-- No entries --"), None);
        assert_eq!(log_line(""), None);
    }
}
