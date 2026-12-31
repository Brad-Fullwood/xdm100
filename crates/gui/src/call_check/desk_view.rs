//! An A/B test for a real desk. Only the person at the desk knows which
//! sound is playing. The window never needs a key handler or a player.
use super::{
    Check, Phase, change, db,
    desk::{Action, Desk, LENGTH, Position, Problem, Reading, Sample, Source, Stage},
    footer, message, verdict, voice_prompt,
};
use crate::{
    app::{MicApp, Page},
    chart,
    controls::{Look, button, choices, icon, panel, tip, title},
    header, hero, history, recordings_view, theme,
};
use gpui::{Context, Div, Hsla, Role, Stateful, Window, div, point, prelude::*, px, relative};
use std::time::Instant;

impl MicApp {
    pub(crate) fn open_desk_test(&mut self, cx: &mut Context<Self>) {
        if self.call.is_some() {
            return;
        }
        if self.page != Page::Calls {
            self.open_page(Page::Calls, cx);
        }
        self.call_settings_open = false;
        self.finding.calls.set_offset(point(px(0.), px(0.)));
        let report = match &self.level_check {
            Some(Check(Phase::Desk(_))) => return cx.notify(),
            Some(Check(Phase::Finished(report, _))) => Some(*report),
            _ => None,
        };
        self.level_check = Some(Check(Phase::Desk(Box::new(Desk::new(report)))));
        cx.notify();
    }

    fn desk_action(&mut self, action: Action, cx: &mut Context<Self>) {
        if self.page == Page::Calls
            && self.level_check_blocker().is_none()
            && let Some(Check(Phase::Desk(desk))) = &mut self.level_check
        {
            desk.act(action, Instant::now(), self.state.studio.is_active());
            self.finding.calls.set_offset(point(px(0.), px(0.)));
        }
        cx.notify();
    }
}

impl Source {
    fn name(self) -> &'static str {
        match self {
            Self::Typing => "Typing",
            Self::Speakers => "Speakers",
        }
    }

    fn prompt(self) -> &'static str {
        match self {
            Self::Typing => {
                "Press Measure typing, then type letters here for five seconds without speaking. Only the mic level counts."
            }
            Self::Speakers => {
                "Play some speech at call volume in another app. Start the test and stay quiet for five seconds."
            }
        }
    }
}

fn action(id: &'static str, label: &'static str, what: Action, cx: &mut Context<MicApp>) -> Stateful<Div> {
    let look = if matches!(what, Action::Read | Action::Measure) {
        Look::Lit(theme::cream())
    } else {
        Look::Quiet
    };
    button(id, None, label, look, cx, move |app, window, cx| {
        // If a past call is being renamed, leave the edit intact and direct
        // the typing exercise away from its text field.
        if matches!(what, Action::Measure) {
            window.focus(&app.ground, cx);
        }
        app.desk_action(what, cx);
    })
}

pub(super) fn render(desk: &Desk, app: &MicApp, window: &Window, cx: &mut Context<MicApp>) -> Div {
    let b = desk.first.is_some();
    let blocked = app.level_check_blocker();
    let heading = if b {
        "Desk test   ·   Position B"
    } else {
        "Desk test   ·   Position A"
    };
    let mut head = div()
        .flex()
        .items_center()
        .flex_wrap()
        .gap_2()
        .child(icon("monitor", 23., theme::cream()))
        .child(
            title(heading, 23.)
                .id("desk-title")
                .role(Role::Heading)
                .aria_label(heading)
                .text_color(theme::cream())
                .min_w(px(183.))
                .flex_1(),
        );
    if desk.running() {
        head = head.child(action("desk-cancel", "Cancel", Action::Cancel, cx));
    } else {
        if blocked.is_none() {
            if b {
                head = head.child(action("desk-back", "Discard B", Action::Back, cx).tooltip(tip(
                    "Keep the readings from A. Put the boom back at A before measuring again.",
                )));
            }
            match &desk.stage {
                Stage::Ready(_) | Stage::Stopped(_) => {
                    head = head.child(action("desk-start", "Check voice · 8 s", Action::Read, cx));
                }
                Stage::Board(pos, _) if pos.has(desk.source) => {
                    head = head.child(action(
                        "desk-move",
                        if b { "Retry B" } else { "Try position B" },
                        Action::Move,
                        cx,
                    ));
                }
                _ => {}
            }
        }
        head = head.child(button("desk-close", None, "Close", Look::Quiet, cx, |app, _, cx| {
            app.level_check = None;
            cx.notify();
        }));
    }
    let mut body = panel().flex_none().debug_selector(|| "desk-test".into()).child(head);
    if let Some(reason) = blocked {
        return body.child(message(reason).text_color(theme::amber()));
    }
    let mut scope = "No recordings or settings changes. Closing clears both positions.".to_owned();
    body = match &desk.stage {
        Stage::Ready(_) | Stage::Stopped(_) => {
            let prompt = match desk.stage {
                Stage::Ready(Some(advice)) => {
                    let (what, help, _) = verdict(advice);
                    format!("{what}. {help}")
                }
                Stage::Stopped(why) => why.into(),
                _ if b => "Move the boom. Keep the same distance from the grille and speak at the same volume as before.".into(),
                _ => "Start with the mic where you use it. Compare your voice with typing or speaker sound, then try a second position.".into(),
            };
            body.child(message(prompt).when(!matches!(desk.stage, Stage::Ready(None)), |s| {
                s.text_color(theme::amber())
            }))
            .child(placement(desk, window))
            .child(label(
                "desk-next",
                "Pause any playback. Stay quiet for two seconds, then read the line aloud.",
            ))
        }
        Stage::Voice(run) => voice_prompt(body, run),
        Stage::Noise(pos, sample) => {
            let prompt = match desk.source {
                Source::Typing => "Type letters at your usual pace. Don’t speak.",
                Source::Speakers => "Let the speech play. Don’t speak.",
            };
            body.child(message(prompt).text_size(px(20.)).line_height(px(26.)))
                .child(progress(desk.source, sample, pos.report.mic.speech))
        }
        Stage::Board(pos, problem) => {
            scope = explain(desk, *pos);
            board(body, desk, *pos, *problem, app.state.studio.is_active(), cx)
        }
    };
    footer(body, &scope, desk.running(), app, cx)
}

fn placement(desk: &Desk, window: &Window) -> Stateful<Div> {
    let width = if header::low(window) { 158. } else { 226. };
    let a = desk.first.and_then(|pos| pos.mic(desk.source));
    let voice = a.map_or("Speak into the grille".into(), |r| format!("At A   {}", db(r.voice)));
    let (noise, kind) = match (desk.source, a) {
        (_, None) => ("Typing or speakers", "keyboard"),
        (Source::Typing, _) => ("Typing", "keyboard"),
        (Source::Speakers, _) => ("Speakers", "speaker"),
    };
    let behind = a.map_or("Behind the mic".into(), |r| format!("At A   {}", db(r.sound)));
    let side = |name, symbol, detail: String, colour, front| {
        let tag = div()
            .flex()
            .flex_col()
            .gap_1()
            .items_center()
            .child(icon(symbol, 24., colour))
            .child(title(name, 19.).text_color(colour))
            .child(div().text_size(px(14.)).text_color(theme::dim()).child(detail));
        let leader = div().flex_1().h(px(1.)).bg(colour.opacity(0.5));
        let mark = div().size(px(8.)).bg(colour).when(front, |s| s.rounded_full());
        let row = div().flex().flex_1().items_center();
        if front {
            row.child(tag.mr_3()).child(leader).child(mark)
        } else {
            row.child(mark).child(leader).child(tag.ml_3())
        }
    };
    div()
        .id("desk-placement")
        .debug_selector(|| "desk-placement".into())
        .role(Role::Image)
        .aria_label(format!(
            "Your voice at the front of the mic. {voice}. {noise} at the back. {behind}."
        ))
        .flex()
        .items_center()
        .justify_center()
        .h(px(width * 0.72))
        .flex_none()
        .rounded_md()
        .overflow_hidden()
        .bg(theme::well())
        .child(
            div()
                .flex()
                .items_center()
                .px_5()
                .gap_3()
                .w_full()
                .max_w(px(900.))
                .child(side("Your voice", "audio-lines", voice, theme::compressor(), true))
                .child(
                    div().relative().flex_none().w(px(width)).h(px(0.)).child(
                        hero::portrait(width, Some(theme::live()), window)
                            .absolute()
                            .top(px(-hero::HEAD.1 * width * hero::TALL)),
                    ),
                )
                .child(side(noise, kind, behind, theme::paint(7), false)),
        )
}

fn label(id: &'static str, text: impl Into<String>) -> Stateful<Div> {
    let text = text.into();
    div()
        .id(id)
        .role(Role::Label)
        .aria_value(text.clone())
        .text_size(px(14.))
        .text_color(theme::dim())
        .child(text)
}

fn positions(first: Option<Position>, here: Position) -> impl Iterator<Item = (&'static str, Position)> {
    first
        .into_iter()
        .map(|pos| ("A", pos))
        .chain(std::iter::once((if first.is_some() { "B" } else { "A" }, here)))
}

fn board(
    mut body: Div,
    desk: &Desk,
    pos: Position,
    problem: Option<Problem>,
    studio: bool,
    cx: &mut Context<MicApp>,
) -> Div {
    let source = desk.source;
    let measured = pos.has(source);
    let sources = [Source::Typing, Source::Speakers];
    let both = desk.first.is_none_or(|a| sources.iter().all(|&s| a.has(s)));
    let measure = match (source, measured) {
        (Source::Typing, false) => "Measure typing",
        (Source::Speakers, false) => "Measure speakers",
        (Source::Typing, true) => "Retest typing",
        (Source::Speakers, true) => "Retest speakers",
    };
    let bar = div()
        .flex()
        .items_center()
        .gap_3()
        .flex_wrap()
        .when(both, |bar| {
            bar.child(choices(
                "desk-source",
                sources.map(|s| (s, s.name().into())),
                &source,
                theme::paint(7),
                cx,
                |app, source, cx| {
                    app.desk_action(Action::Select(source), cx);
                },
            ))
        })
        .child(action("desk-measure", measure, Action::Measure, cx))
        .child(label(
            "desk-voice",
            format!(
                "Your voice   {}     Room   {}",
                db(pos.report.mic.speech),
                db(pos.report.mic.room)
            ),
        ));
    body = body.child(bar);
    let warnings = positions(desk.first, pos)
        .filter(|(_, p)| p.report.advice.studio_warning())
        .map(|(letter, p)| {
            format!(
                "{} at {letter}. Showing mic only for {letter}.",
                verdict(p.report.advice).0
            )
        })
        .collect::<Vec<_>>();
    if !warnings.is_empty() {
        body = body.child(label("desk-warning", warnings.join("   ")).text_color(theme::amber()));
    }
    if let Some(why) = problem {
        let reason = match why {
            Problem::Faint => {
                "No clear sound above the room. If you kept going for five seconds, there’s too little pickup to compare."
            }
            Problem::Brief => "The sound stopped too soon. Keep it going for the full five seconds.",
            Problem::Frozen => "The level barely changed. Try distinct keystrokes or a clip of someone talking.",
            Problem::Overload => {
                "The sound reached the top of the meter. If you move the mic, check your voice again too."
            }
        };
        let kept = if measured {
            " The previous result is still shown."
        } else {
            ""
        };
        body = body.child(message(format!("{reason}{kept}")).text_color(theme::amber()));
    } else if let Some(now) = pos.mic(source) {
        body = body.child(summary(desk.first, pos, source, now));
    } else {
        let prompt = match (source, desk.first) {
            (Source::Speakers, Some(_)) => {
                "Replay the same clip at the same volume. Measure five seconds without speaking."
            }
            (Source::Typing, Some(_)) => "Type the same letters at the same pace for five seconds. Stay quiet.",
            _ => source.prompt(),
        };
        body = body.child(message(prompt));
    }
    if measured || desk.first.is_some() {
        body = body.child(plot(desk.first, pos, source, studio));
    }
    body
}

fn difference(a: Reading, b: Reading) -> i32 {
    b.gap().round() as i32 - a.gap().round() as i32
}

fn explain(desk: &Desk, here: Position) -> String {
    let source = desk.source;
    let a = desk.first.and_then(|pos| pos.studio(source));
    let b = here.studio(source);
    let caption = match (a, b) {
        // A gated output tells us only a minimum gap. Comparing the two
        // displayed numbers as if both were exact could reverse the verdict.
        _ if a.into_iter().chain(b).any(|r| r.sound < history::FLOOR) => {
            format!("Below {:.0} dB, the Studio gap is a minimum (≥).", history::FLOOR)
        }
        // Replaying identical audio through Studio with missed meter
        // updates can shift the displayed gap by up to 5 dB in our tests.
        (Some(a), Some(b)) => match difference(a, b) {
            delta @ 6.. => format!("After Studio, B’s voice gap was {delta} dB larger."),
            delta @ ..=-6 => format!("After Studio, A’s voice gap was {} dB larger.", -delta),
            _ => "Less than 6 dB apart after Studio. Too close to call.".into(),
        },
        _ => "A larger gap means your voice stands out more.".into(),
    };
    let method = match source {
        Source::Speakers => "This test can’t measure echo cancellation.",
        Source::Typing => "Typing uses a typical peak over four seconds.",
    };
    format!("{caption} {method}")
}

fn both_sounds(first: Position, here: Position) -> Option<(String, String)> {
    let delta = |s| Some(difference(first.mic(s)?, here.mic(s)?));
    let typing = delta(Source::Typing)?;
    let speakers = delta(Source::Speakers)?;
    let winner = |delta| match delta {
        3.. => Some("B"),
        ..=-3 => Some("A"),
        _ => None,
    };
    let (keys, clip) = (winner(typing)?, winner(speakers)?);
    if keys == clip {
        return Some((
            format!("{keys} for both typing and speakers"),
            format!(
                "At {keys}, the mic gave your voice {} dB more separation from typing and {} dB more from speakers.",
                typing.abs(),
                speakers.abs()
            ),
        ));
    }
    Some((
        format!("{keys} for typing, {clip} for speakers"),
        format!(
            "At the mic, {keys} led by {} dB for typing and {clip} by {} dB for speakers.",
            typing.abs(),
            speakers.abs()
        ),
    ))
}

fn summary(first: Option<Position>, here: Position, source: Source, now: Reading) -> Stateful<Div> {
    let name = source.name();
    let (headline, mut detail) = if let Some(both) = first.and_then(|a| both_sounds(a, here)) {
        both
    } else if let Some(a) = first.and_then(|a| a.mic(source)) {
        let delta = difference(a, now);
        let headline = match delta {
            3.. => format!("B improved the voice gap by {delta} dB at the mic"),
            ..=-3 => format!("A gave your voice {} dB more separation at the mic", -delta),
            _ => "The two positions were within 2 dB at the mic".into(),
        };
        let sound = match source {
            Source::Typing => "typing",
            Source::Speakers => "speaker sound",
        };
        let sound = change(sound, a.sound, now.sound);
        let voice = change("Your voice", a.voice, now.voice);
        (headline, format!("At B, {sound} {voice}"))
    } else {
        let gap = now.gap().round() as i32;
        let headline = match gap {
            1.. => format!("Your voice was {gap} dB above {} at the mic", name.to_lowercase()),
            0 => format!("{name} matched your voice at the mic"),
            _ => format!("{name} came through {} dB above your voice", -gap),
        };
        let tip = match source {
            Source::Typing => "For B, aim the back of the mic at the keyboard.",
            Source::Speakers => "Pause playback. For B, aim the back of the mic at a speaker.",
        };
        (headline, tip.to_string())
    };
    let other = match source {
        Source::Typing => Source::Speakers,
        Source::Speakers => Source::Typing,
    };
    if !here.has(other) && first.is_none_or(|a| a.has(other)) {
        detail.push_str(match (first.is_some(), other) {
            (false, Source::Typing) => " To compare both, test typing here first.",
            (false, Source::Speakers) => " To compare both, test speakers here first.",
            (true, Source::Typing) => " Pause playback and test typing at B too.",
            (true, Source::Speakers) => " Test speakers at B too.",
        });
    }
    div()
        .id("desk-result")
        .debug_selector(|| "desk-result".into())
        .role(Role::Status)
        .aria_label(format!("{headline}. {detail}"))
        .child(title(headline, 22.))
        .child(div().text_size(px(14.)).text_color(theme::dim()).child(detail))
}

fn progress(source: Source, sample: &Sample, voice: f32) -> Stateful<Div> {
    let elapsed = sample.elapsed();
    let part = elapsed.as_secs_f32() / LENGTH.as_secs_f32();
    let remaining = (LENGTH - elapsed).as_secs_f32().ceil() as u32;
    let count = if remaining == 5 {
        "Get ready".to_owned()
    } else {
        format!("{remaining} s left")
    };
    let reference = format!("Your voice  {}", db(voice));
    let peaks = sample
        .peaks
        .iter()
        .map(|v| v.map_or(0., history::level_height))
        .collect();
    let height = history::level_height(voice);
    let wave = recordings_view::waveform_to(
        1.,
        peaks,
        Some(part),
        theme::paint(7),
        vec![],
        vec![],
        vec![([0., 0.2], theme::dim())],
    );
    div()
        .id("desk-progress")
        .debug_selector(|| "desk-progress".into())
        .role(Role::ProgressIndicator)
        .aria_min_numeric_value(0.)
        .aria_max_numeric_value(100.)
        .aria_numeric_value((part * 100.).round().into())
        .aria_label(format!("{}, {reference}, {count}", source.name()))
        .flex()
        .flex_col()
        .gap_2()
        .p_3()
        .rounded_md()
        .bg(theme::well())
        .child(
            div()
                .flex()
                .items_center()
                .gap_4()
                .child(chart::key(theme::paint(7), source.name()))
                .child(chart::key(theme::compressor(), reference))
                .child(div().flex_1().text_right().child(count)),
        )
        .child(
            div()
                .relative()
                .h(px(70.))
                .child(wave)
                .children([-height, height].map(|level| {
                    div()
                        .absolute()
                        .left_0()
                        .w_full()
                        .top(relative((1. + level) / 2.))
                        .h(px(1.))
                        .bg(theme::compressor())
                })),
        )
}

/// A level bar starts at silence. Here each bridge starts at the measured
/// distraction and ends at the voice, on the same dB scale for every row.
fn bridge(reading: Reading) -> Div {
    let sound = history::level_height(reading.sound);
    let voice = history::level_height(reading.voice);
    let end = |x: f32, colour: Hsla, round: bool| {
        div()
            .absolute()
            .left(relative(x))
            .ml(px(-5.))
            .top(px(5.))
            .size(px(10.))
            .bg(colour)
            .when(round, |s| s.rounded_full())
    };
    div()
        .flex_1()
        .relative()
        .h(px(20.))
        .mx_2()
        .child(div().absolute().top(px(9.)).w_full().h(px(2.)).bg(theme::line()))
        .children((0..=11).map(|i| {
            div()
                .absolute()
                .top(px(5.))
                .left(relative(i as f32 / 11.))
                .h(px(10.))
                .w(px(1.))
                .bg(theme::line())
        }))
        .child(
            div()
                .absolute()
                .left(relative(voice.min(sound)))
                .w(relative((voice - sound).abs()))
                .top(px(7.))
                .h(px(6.))
                .bg(if voice >= sound {
                    theme::cream()
                } else {
                    theme::exciter()
                }),
        )
        .child(end(sound, theme::paint(7), false))
        .child(end(voice, theme::compressor(), true))
}

// Show the inputs to a tenth so the rounded gap is easy to follow. Rounding
// both levels before subtracting can give identical takes different verdicts.
fn measured_db(level: f32) -> String {
    if level < history::FLOOR {
        db(level)
    } else {
        format!("{level:.1} dB")
    }
}

fn plot(first: Option<Position>, here: Position, source: Source, studio: bool) -> Stateful<Div> {
    let row = || div().flex().items_center().gap_2();
    let name = |s: &'static str| div().w(px(92.)).child(s);
    let cell = |s: String, colour| div().w(px(68.)).text_right().text_color(colour).child(s);
    let axis = div().flex_1().relative().mx_2().h(px(18.)).text_size(px(12.)).children(
        [-60., -48., -36., -24., -12., 0.].map(|level| {
            div()
                .absolute()
                .left(relative(history::level_height(level)))
                .ml(px(-13.))
                .w(px(26.))
                .text_center()
                .child(format!("{level:.0}"))
        }),
    );
    let mut chart = div()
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
                .child(name("Position"))
                .child(axis)
                .child(cell(source.name().into(), theme::paint(7)))
                .child(cell("Your voice".into(), theme::compressor()))
                .child(cell("Voice gap".into(), theme::cream())),
        );
    let mut description = String::new();
    let mut missing = false;
    for (letter, pos) in positions(first, here).filter(|(_, p)| p.has(source)) {
        for (point, reading) in [("Mic", pos.mic(source)), ("Studio", pos.studio(source))] {
            let Some(r) = reading else {
                missing |= studio && !pos.report.advice.studio_warning();
                continue;
            };
            let gap = r.gap().round() as i32;
            let difference = if r.sound < history::FLOOR {
                format!("≥ {gap} dB")
            } else {
                format!("{gap} dB")
            };
            let sound = measured_db(r.sound);
            let voice = measured_db(r.voice);
            description.push_str(&format!(
                "Position {letter}, {point}. {} {sound}, your voice {voice}, voice gap {difference}. ",
                source.name()
            ));
            chart = chart.child(
                row()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .w(px(92.))
                            .child(
                                title(letter, 17.)
                                    .w(px(22.))
                                    .rounded_sm()
                                    .text_center()
                                    .bg(if letter == "A" { theme::raised() } else { theme::cream() })
                                    .text_color(if letter == "A" { theme::text() } else { theme::ink() }),
                            )
                            .child(point),
                    )
                    .child(bridge(r))
                    .child(cell(sound, theme::paint(7)))
                    .child(cell(voice, theme::compressor()))
                    .child(title(difference, 18.).w(px(68.)).text_right().text_color(if gap < 0 {
                        theme::amber()
                    } else {
                        theme::cream()
                    })),
            );
        }
    }
    if missing {
        let text = "Some Studio readings were unavailable.";
        description.push_str(text);
        chart = chart.child(div().text_color(theme::amber()).child(text));
    }
    chart
        .id("desk-plot")
        .debug_selector(|| "desk-plot".into())
        .role(Role::Image)
        .aria_label(description)
}
