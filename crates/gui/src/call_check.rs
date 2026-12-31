//! A short check of the current mic level before a call. The existing meter is enough.
//! MicCheck would capture and replay audio, and Tune would change the user's sound.
mod desk;
mod desk_view;
mod levels;

use crate::{
    app::{Assist, MicApp, Page},
    chart,
    controls::{Look, blocked, button, icon, note, panel, tip, title},
    history, recordings_view,
    sound_view::Step,
    theme,
};
use gpui::{Context, Div, Hsla, Role, SharedString, Stateful, Window, div, point, prelude::*, px, relative};
use levels::{Advice, INTERRUPTED, Levels, QUIET, ROOM, Report, Run, TOTAL};
use std::time::{Duration, Instant};
use xdm100_core::{
    ipc::{CallActivity, Meters},
    studio::Tune,
    words::Dictation,
};

pub(crate) struct Check(Phase);

enum Phase {
    Intro,
    Measuring(Box<Run>),
    Finished(Report, Vec<f32>),
    Desk(Box<desk::Desk>),
    Stopped(&'static str),
}

impl MicApp {
    pub(crate) fn open_level_check(&mut self, cx: &mut Context<Self>) {
        if self.call.is_some() {
            return;
        }
        if self.page != Page::Calls {
            self.open_page(Page::Calls, cx);
        }
        self.call_settings_open = false;
        self.finding.calls.set_offset(point(px(0.), px(0.)));
        if matches!(self.level_check, None | Some(Check(Phase::Desk(_)))) {
            self.level_check = Some(Check(Phase::Intro));
        }
        cx.notify();
    }

    pub(crate) fn level_check_blocker(&self) -> Option<&'static str> {
        let state = &self.state;
        let reason = if !self.connected || !self.call_known {
            "Waiting for the mic service."
        } else if state.mic.is_none() {
            "Connect the XDM-100 to check your level."
        } else if self.call.is_some() || matches!(state.call_activity, CallActivity::Pending | CallActivity::Active) {
            "A call may be using the mic. Wait for it to finish."
        } else if state.call_activity == CallActivity::Unavailable {
            "Call detection is unavailable. Wait for it to reconnect."
        } else if let Some(why) = self.listener_warning() {
            why
        } else if self.other_mic_in_use() {
            "Another mic is live. Stop the app using it before testing."
        } else if !self.safe_to_practise() {
            "An app may hear you. Stop it using the mic or wait for confirmed privacy."
        } else if state.recorder.recording || state.compare.recording.is_some() {
            "A recording is in progress. Finish it before testing."
        } else if state.words.dictation != Dictation::Off {
            "Finish dictating before testing."
        } else if state.check.is_some()
            || matches!(state.tune, Some(Tune::Quiet { .. } | Tune::Speak { .. }))
            || matches!(self.assist, Assist::Listening)
        {
            "Finish the other mic test first."
        } else if state.recorder.playing.is_some()
            || self.compare_played.is_some()
            || self.check_played.is_some()
            || self.lab.playing
            || state.pad_status.values().any(|p| p.active || p.preview)
        {
            "Stop playback before testing."
        } else if self.muted() {
            // Only suggest unmuting after checking who could hear the mic.
            "The XDM-100 is muted. Unmute it when you want to test."
        } else {
            return None;
        };
        Some(reason)
    }

    fn begin_level_check(&mut self, cx: &mut Context<Self>) {
        if self.page == Page::Calls && self.level_check_blocker().is_none() {
            let run = Run::new(Instant::now(), self.state.studio.is_active());
            self.call_settings_open = false;
            self.level_check = Some(Check(Phase::Measuring(Box::new(run))));
            self.finding.calls.set_offset(point(px(0.), px(0.)));
        }
        cx.notify();
    }

    pub(crate) fn interrupt_level_check(&mut self, why: &'static str) {
        if let Some(Check(phase)) = &mut self.level_check {
            match phase {
                Phase::Measuring(_) => *phase = Phase::Stopped(why),
                Phase::Desk(desk) => desk.interrupt(why),
                // An old result cannot describe a new mic or a new gain.
                Phase::Finished(..) => *phase = Phase::Intro,
                _ => {}
            }
        }
    }

    pub(crate) fn guard_level_check(&mut self) {
        if self.level_check.is_none() {
            return;
        }
        if self.page != Page::Calls || !self.connected || self.call.is_some() {
            self.level_check = None;
        } else if self.level_check_blocker().is_some() {
            // While blocked, render the current reason. Don't repeat it once it has cleared.
            self.interrupt_level_check("The check was interrupted. Start again when you’re ready.");
        } else if let Some(Check(phase)) = &self.level_check {
            let stalled = match phase {
                Phase::Measuring(run) => run.stalled(Instant::now()),
                Phase::Desk(desk) => desk.stalled(Instant::now()),
                _ => false,
            };
            if stalled {
                self.interrupt_level_check(INTERRUPTED);
            }
        }
    }

    pub(crate) fn hear_level_check(&mut self, at: Instant, meters: &Meters) {
        let Some(Check(phase)) = &mut self.level_check else {
            return;
        };
        match phase {
            Phase::Desk(desk) => {
                if let Err(reason) = desk.hear(at, meters) {
                    desk.interrupt(reason);
                }
            }
            Phase::Measuring(run) => {
                *phase = match run.hear(at, meters) {
                    Ok(None) => return,
                    Ok(Some(report)) => Phase::Finished(report, heights(run)),
                    Err(reason) => Phase::Stopped(reason),
                };
            }
            _ => {}
        }
    }
}

/// The call detector and the hardware mute are independent of the meter.
pub(crate) fn status(app: &MicApp) -> (&'static str, Hsla) {
    match app.state.call_activity {
        _ if app.state.mic.is_none() => ("No XDM-100", theme::amber()),
        _ if app.muted() => ("Mic muted", theme::red()),
        _ if app.other_mic_in_use() => ("Another mic is live", theme::amber()),
        CallActivity::Active | CallActivity::Pending => ("Checking for a call", theme::amber()),
        CallActivity::Unavailable => ("Call detection unavailable", theme::amber()),
        _ if app.private() => ("XDM-100 private", theme::cream()),
        _ if app.state.aside.is_some() => ("Privacy unconfirmed", theme::amber()),
        _ if app.calls.apps.is_empty() => ("No call apps selected", theme::amber()),
        _ => ("Before your call", theme::text()),
    }
}

pub(crate) fn entry(cx: &mut Context<MicApp>) -> Div {
    div()
        .flex()
        .flex_wrap()
        .gap_2()
        .child(button(
            "level-check",
            Some("audio-lines"),
            "Check my level",
            Look::Quiet,
            cx,
            |app, _, cx| app.open_level_check(cx),
        ))
        .child(desk_entry(cx))
}

fn desk_entry(cx: &mut Context<MicApp>) -> Stateful<Div> {
    button("desk-open", None, "Desk test", Look::Quiet, cx, |app, _, cx| {
        app.open_desk_test(cx)
    })
    .tooltip(tip(
        "Compare your voice with typing or speaker sound at two mic positions",
    ))
}

pub(crate) struct CallPreset<'a> {
    pub name: &'a str,
    pub effect: &'static str,
    pub colour: Hsla,
}

impl CallPreset<'_> {
    pub fn label(&self) -> String {
        format!("Your call preset “{}”. {}.", self.name, self.effect)
    }
}

/// Use the same saved sound lookup as Sound, including presets with no Studio
/// settings. A name alone cannot tell whether the sound has since been edited.
pub(crate) fn call_preset(app: &MicApp) -> Option<CallPreset<'_>> {
    let name = app.calls.preset.as_deref()?;
    let effect = match app.saved(name) {
        _ if app.calls.apps.is_empty() => "No call apps selected",
        None => "Preset missing",
        Some(_) if app.kept.is_some() => "The call ends this preview",
        Some(preset) => {
            let now = app.whole();
            let mic = now.sound.complete() != preset.sound.complete();
            let studio = preset.studio.complete();
            match (mic, now.studio.is_active(), studio.is_active()) {
                (false, true, false) => "Studio turns off",
                (false, false, true) => "Studio turns on",
                (true, true, false) => "Mic settings change and Studio turns off",
                (true, false, true) => "Mic settings change and Studio turns on",
                (true, _, _) if now.studio != studio => "Mic and Studio settings change",
                (false, _, _) if now.studio != studio => "Studio settings change",
                (true, _, _) => "Mic settings change",
                _ => {
                    return Some(CallPreset {
                        name,
                        effect: "Matches current settings",
                        colour: theme::live(),
                    });
                }
            }
        }
    };
    Some(CallPreset {
        name,
        effect,
        colour: theme::amber(),
    })
}

fn preset_row(preset: CallPreset<'_>, review: bool, cx: &mut Context<MicApp>) -> Div {
    let label = preset.label();
    let summary = div()
        .id("level-preset")
        .debug_selector(|| "level-preset".into())
        .role(Role::Label)
        .aria_value(label.clone())
        .tooltip(tip(label))
        .flex()
        .flex_1()
        .min_w_0()
        .items_center()
        .gap_2()
        .text_size(px(14.))
        .child(icon("phone", 15., theme::dim()))
        .child(div().flex_none().text_color(theme::dim()).child("Call preset"))
        .child(div().min_w_0().truncate().child(preset.name.to_owned()))
        .child(div().flex_none().text_color(preset.colour).child(preset.effect));
    div().flex().items_center().gap_2().child(summary).when(review, |s| {
        s.child(button(
            "level-review",
            None,
            "Review preset",
            Look::Quiet,
            cx,
            |app, _, cx| app.show_call_settings(true, cx),
        ))
    })
}

impl Advice {
    fn check_studio(self) -> bool {
        self.studio_warning() || matches!(self, Self::QuietEnding { check_studio: true, .. })
    }
}

pub(crate) fn render(app: &MicApp, window: &Window, cx: &mut Context<MicApp>) -> Div {
    let phase = app.level_check.as_ref().map_or(&Phase::Intro, |check| &check.0);
    let (heading, tint) = match phase {
        Phase::Desk(desk) => return desk_view::render(desk, app, window, cx),
        Phase::Intro => ("Check your mic level", theme::cream()),
        Phase::Measuring(run) if run.elapsed() < QUIET => ("1 of 2   Stay quiet", theme::cream()),
        Phase::Measuring(_) => ("2 of 2   Read this aloud", theme::cream()),
        Phase::Finished(report, _) => {
            let (label, _, colour) = verdict(report.advice);
            (label, colour)
        }
        Phase::Stopped(_) => ("Check stopped", theme::amber()),
    };
    let running = matches!(phase, Phase::Measuring(_));
    let mut body = panel().flex_none().debug_selector(|| "level-check-panel".into());
    let mut actions = div().flex().flex_none().items_center().gap_2();
    let blocker = app.level_check_blocker();
    if (matches!(phase, Phase::Intro) || matches!(phase, Phase::Finished(report, _) if desk::usable(*report)))
        && blocker.is_none()
    {
        actions = actions.child(desk_entry(cx));
    }
    if let Phase::Finished(report, _) = phase
        && (report.advice.check_studio() || matches!(report.advice, Advice::Loud | Advice::NearLimit | Advice::Quiet))
    {
        let advice = report.advice;
        actions = actions.child(button(
            "level-sound",
            None,
            "Open Sound",
            Look::Quiet,
            cx,
            move |app, _, cx| {
                app.open_sound(cx);
                if advice == Advice::StudioBackground {
                    app.step = Step::Clean;
                } else if advice.check_studio()
                    && let Some(step) = [Step::Clean, Step::Deess, Step::Equaliser, Step::Steady]
                        .into_iter()
                        .find(|s| s.is_on(app))
                {
                    app.step = step;
                }
            },
        ));
    }
    if !running {
        let label = if matches!(phase, Phase::Intro) {
            "Start 8 s check"
        } else {
            "Try again"
        };
        actions = actions.child(if let Some(reason) = blocker {
            blocked("level-blocked", label, reason)
        } else {
            button(
                "level-start",
                Some("play"),
                label,
                Look::Lit(theme::cream()),
                cx,
                |app, _, cx| {
                    app.begin_level_check(cx);
                },
            )
        });
    }
    if app.level_check.is_some() {
        actions = actions.child(button(
            "level-close",
            None,
            if running { "Cancel" } else { "Close" },
            Look::Quiet,
            cx,
            |app, _, cx| {
                app.level_check = None;
                cx.notify();
            },
        ));
    }
    body = body.child(
        div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap_3()
            .child(icon("audio-lines", 24., tint))
            .child(
                title(heading, 23.)
                    .id("level-title")
                    .role(Role::Heading)
                    .aria_label(heading)
                    .text_color(tint)
                    .flex_1()
                    .min_w(px(200.)),
            )
            .child(actions),
    );
    if let Some(reason) = blocker {
        return body.child(message(reason).text_color(theme::amber()));
    }
    body = match phase {
        Phase::Intro => body.child(message("Stay quiet for two seconds, then read one line in your usual call voice. No recording or settings changes.")),
        Phase::Measuring(run) => voice_prompt(body, run),
        Phase::Desk(_) => unreachable!(),
        Phase::Finished(report, peaks) => body
            .child(message(explanation(report)).debug_selector(|| "level-result".into()))
            .child(graph(peaks.clone(), TOTAL, Some(*report)))
            .when_some(report.studio, |s, pair| s.child(comparison(pair, report.advice))),
        Phase::Stopped(reason) => body.child(message(*reason).text_color(theme::amber())),
    };
    let scope = match phase {
        _ if !app.state.studio.is_active() => "XDM-100 output before Studio sound and the call app’s processing.",
        Phase::Finished(Report { studio: None, .. }, _) => {
            "Only the mic level is shown. Studio readings were unavailable."
        }
        Phase::Finished(..) => {
            "The graph shows the mic. Studio levels are measured before voice effects and the call app."
        }
        _ => "Compare the same line before and after Studio, ahead of voice effects and the call app.",
    };
    footer(body, scope, running, app, cx)
}

fn voice_prompt(body: Div, run: &Run) -> Div {
    let (id, prompt) = if run.elapsed() < QUIET {
        ("level-room", "Keep quiet while the mic measures the room.")
    } else {
        (
            "level-read",
            "“Good morning, everyone. Can you hear me clearly at the back?”",
        )
    };
    body.child(
        div()
            .id(id)
            .role(Role::Status)
            .aria_label(prompt)
            .debug_selector(move || id.into())
            .text_size(px(24.))
            .line_height(px(30.))
            .child(prompt),
    )
    .child(graph(heights(run), run.elapsed(), None))
}

fn footer(body: Div, scope: &str, running: bool, app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    let mut scope = scope.to_string();
    if app.private() {
        scope.push_str(" The mic stays private.");
    }
    if app.kept.is_some() && app.calls.preset.is_none() && !app.calls.apps.is_empty() {
        scope.push_str(" A call ends this sound preview.");
    }
    // Without any history the preset selector already sits next to this check.
    let review = !running && !app.call_settings_open && !app.past_calls.is_empty();
    body.children(call_preset(app).map(|preset| preset_row(preset, review, cx)))
        .child(
            div()
                .id("level-scope")
                .debug_selector(|| "level-scope".into())
                .role(Role::Label)
                .aria_value(scope.clone())
                .text_size(px(13.))
                .text_color(theme::dim())
                .child(scope),
        )
}

fn message(text: impl Into<SharedString>) -> Stateful<Div> {
    let text = text.into();
    note(text.clone())
        .id("level-message")
        .role(Role::Status)
        .aria_label(text)
}

fn verdict(advice: Advice) -> (&'static str, &'static str, Hsla) {
    match advice {
        Advice::NoSpeech => (
            "No clear speech",
            "Read the whole line at your normal volume and try again.",
            theme::amber(),
        ),
        Advice::Background => (
            "Hard to hear over the room",
            "Quiet the room or move closer to the mic, then try again.",
            theme::amber(),
        ),
        Advice::NearLimit => (
            "Peaks near the limit",
            "Turn the gain down in Sound to leave room for louder words.",
            theme::red(),
        ),
        Advice::Loud => (
            "Little room for louder words",
            "Lower the gain slightly in Sound and check again.",
            theme::amber(),
        ),
        Advice::Quiet => (
            "A little quiet",
            "Move closer to the mic or raise the gain slightly in Sound.",
            theme::amber(),
        ),
        Advice::Good => (
            "Good mic level",
            "Your level rose above the background and left room for louder words.",
            theme::live(),
        ),
        Advice::StudioMissing => (
            "Studio level unavailable",
            "The mic level looked good. Try again to check Studio.",
            theme::amber(),
        ),
        Advice::StudioQuiet => (
            "Quiet after Studio",
            "Check the Studio settings in Sound before raising the gain.",
            theme::amber(),
        ),
        Advice::StudioLoud => (
            "Loud after Studio",
            "Check the Studio settings in Sound to leave room for louder words.",
            theme::amber(),
        ),
        Advice::StudioBackground => (
            "Room too loud after Studio",
            "Move closer to the mic or check De-noise in Sound.",
            theme::amber(),
        ),
        Advice::StudioGood => (
            "Good level after Studio",
            "There’s room for louder words.",
            theme::live(),
        ),
        Advice::QuietEnding { check_studio, .. } => (
            "Quieter at the end",
            if check_studio {
                "Check the Studio settings in Sound."
            } else {
                "Keep the same distance from the mic through the last word."
            },
            theme::amber(),
        ),
    }
}

fn heights(run: &Run) -> Vec<f32> {
    run.trace
        .peaks
        .iter()
        .map(|db| db.map_or(0., history::level_height))
        .collect()
}

fn db(value: f32) -> String {
    if value < history::FLOOR {
        format!("< {:.0} dB", history::FLOOR)
    } else {
        format!("{} dB", value.round() as i32)
    }
}

fn explanation(report: &Report) -> SharedString {
    let advice = verdict(report.advice).1;
    if let Advice::QuietEnding { drop_db, .. } = report.advice {
        let what = if report.studio.is_some() {
            "After Studio, the end"
        } else {
            "The end"
        };
        let change = match drop_db {
            Some(db) => format!("was about {db} dB quieter than the start"),
            None => format!("fell below {:.0} dB", history::FLOOR),
        };
        return format!("{what} {change}. {advice}").into();
    }
    let Some([before, after]) = report.studio else {
        return advice.into();
    };
    if !report.advice.check_studio() && report.advice != Advice::StudioGood {
        return advice.into();
    }
    let voice = change("Your line", before.speech, after.speech);
    if report.advice == Advice::StudioGood && before.room >= history::FLOOR && (before.room - after.room).abs() >= 3. {
        return format!("{voice} {}", change("The room", before.room, after.room)).into();
    }
    format!("{voice} {advice}").into()
}

fn change(what: &str, before: f32, after: f32) -> String {
    // Don't calculate a precise difference from a reading below the meter scale.
    if after < history::FLOOR {
        return format!("{what} fell below {:.0} dB.", history::FLOOR);
    }
    let difference = after.round() as i32 - before.round() as i32;
    match difference {
        0 => format!("{what} stayed at about the same level."),
        1.. => format!("{what} was {difference} dB louder."),
        _ => format!("{what} was {} dB quieter.", -difference),
    }
}

/// The same fixed dB scale for every bar. The live header meter only draws one
/// signal and would hide changes below its lowest LED.
fn comparison([before, after]: [Levels; 2], advice: Advice) -> Stateful<Div> {
    // A gate can suppress the ending without changing either the whole line
    // or its loudest peak. Show both sides for the highlighted interval.
    let ending = match advice {
        Advice::QuietEnding { levels, .. } => Some(levels),
        _ => None,
    };
    let describe = |v: Levels, i: usize| {
        let mut text = format!("room {}, your line {}, peak {}", db(v.room), db(v.speech), db(v.peak));
        if let Some(levels) = ending {
            text.push_str(&format!(", ending {}", db(levels[i])));
        }
        text
    };
    let label = format!(
        "Before Studio, {}. After Studio, {}.",
        describe(before, 0),
        describe(after, 1)
    );
    let cell = |value, colour| {
        div()
            .flex()
            .flex_1()
            .items_center()
            .gap_2()
            .child(
                div().flex_1().h(px(5.)).rounded_sm().bg(theme::raised()).child(
                    div()
                        .h_full()
                        .rounded_sm()
                        .bg(colour)
                        .w(relative(history::level_height(value))),
                ),
            )
            .child(div().w(px(62.)).text_right().child(db(value)))
    };
    let row = || div().flex().items_center().gap_4();
    let readings = |name: &'static str, colour, v: Levels, i: usize| {
        row()
            .child(div().w(px(110.)).child(chart::key(colour, name)))
            .child(cell(v.room, colour))
            .child(cell(v.speech, colour))
            .child(cell(v.peak, colour))
            .when_some(ending, |s, levels| s.child(cell(levels[i], colour)))
    };
    div()
        .id("level-studio")
        .debug_selector(|| "level-studio".into())
        .role(Role::Image)
        .aria_label(label)
        .flex()
        .flex_col()
        .flex_none()
        .gap_1()
        .rounded_md()
        .p_3()
        .bg(theme::well())
        .text_size(px(14.))
        .child(
            row()
                .text_color(theme::dim())
                .child(div().w(px(110.)))
                .children(["Room", "Your line", "Peak"].map(|title| div().flex_1().text_right().child(title)))
                .when(ending.is_some(), |s| {
                    s.child(div().flex_1().text_right().child("Ending"))
                }),
        )
        .child(readings("Before Studio", theme::cream(), before, 0))
        .child(readings("After Studio", theme::paint(7), after, 1))
}

/// Both parts use the same fixed scale. Normalising each part as a recording would
/// make a quiet room look as loud as the voice. Only the 100 ms peaks are shown.
fn graph(peaks: Vec<f32>, elapsed: Duration, result: Option<Report>) -> Stateful<Div> {
    let split = ROOM as f32 / peaks.len() as f32;
    let room_colour = theme::cream();
    let voice_colour = theme::compressor();
    let mut parts = vec![([0., split], room_colour)];
    let ending = if let Some(Advice::QuietEnding { bins, .. }) = result.map(|r| r.advice) {
        let range = bins.map(|i| i as f32 / peaks.len() as f32);
        parts.push((range, theme::phones()));
        Some(range.map(|fraction| fraction * TOTAL.as_secs_f32()))
    } else {
        None
    };
    let played = (result.is_none()).then(|| elapsed.as_secs_f32() / TOTAL.as_secs_f32());
    let (room, line, end) = match result {
        Some(report) => (
            format!("Room  {}", db(report.mic.room)),
            format!("Your line  {}", db(report.mic.speech)),
            format!(
                "{}  {}",
                if report.studio.is_some() { "Mic peak" } else { "Peak" },
                db(report.mic.peak)
            ),
        ),
        None => {
            let until = if elapsed < QUIET { QUIET } else { TOTAL };
            (
                "Room".into(),
                "Your line".into(),
                format!("{:.0} s left", (until - elapsed).as_secs_f32().ceil()),
            )
        }
    };
    let mut label = match result {
        Some(_) => format!("{room}, {line}, {end}"),
        None if elapsed < QUIET => format!("Room, {end}"),
        None => format!("Your line, {end}"),
    };
    if let Some([from, to]) = ending {
        label.push_str(&format!(". Ending highlighted from {from:.1} to {to:.1} seconds."));
    }
    div()
        .id("level-graph")
        .debug_selector(|| "level-graph".into())
        .role(if result.is_some() {
            Role::Image
        } else {
            Role::ProgressIndicator
        })
        .aria_label(label)
        .when_some(played, |s, part| {
            s.aria_min_numeric_value(0.)
                .aria_max_numeric_value(100.)
                .aria_numeric_value((100. * part).round().into())
        })
        .flex()
        .flex_col()
        .flex_none()
        .gap_2()
        .rounded_md()
        .p_3()
        .bg(theme::well())
        .child(
            div()
                .flex()
                .items_center()
                .child(div().w(relative(split)).child(chart::key(room_colour, room)))
                .child(chart::key(voice_colour, line))
                .when(ending.is_some(), |s| {
                    s.child(chart::key(theme::phones(), "Ending").ml_4())
                })
                .child(div().flex_1().text_right().text_size(px(14.)).child(end)),
        )
        .child(div().h(px(44.)).child(recordings_view::waveform_to(
            1.,
            peaks,
            played,
            voice_colour,
            vec![],
            vec![],
            parts,
        )))
}
