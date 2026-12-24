//! The Dictate page: speak and have it typed, read back what was said, the words to spell a certain way, and
//! the speech model.
use crate::{
    app::{InputField, MicApp, SILENT},
    chart::key,
    controls::{Look, button, choices, icon, lamp, note, panel, plate, tip, title},
    editors, header, history,
    page::{self, Width, filled},
    recordings_view::muted_warning,
    sound_view, theme,
    transcript_view::{copy_button, progress_bar},
    when,
};
use gpui::{Bounds, Context, Div, FontWeight, Role, Stateful, Window, canvas, div, fill, point, prelude::*, px, relative};
use std::sync::LazyLock;
use xdm100_core::{
    ipc::Request,
    transcript::spoken_lines,
    words::{Dictation, Model, Passage},
};

pub const SIZE: &str = "672 MB";
const COMMAND: &str = "xdm100d dictate toggle";
const HYPRLAND: &str = "bind = SUPER, D, exec, xdm100d dictate toggle";
const HYPRLAND_LUA: &str = "hl.bind(\"SUPER + D\", hl.dsp.exec_cmd(\"xdm100d dictate toggle\"))";
/// Words a minute, for how long the same text takes on a keyboard. Most people type 40.
const TYPED: usize = 40;

pub fn render(app: &MicApp, window: &Window, cx: &mut Context<MicApp>) -> Div {
    if app.state.words.model != Model::Ready {
        return page::stack().gap(px(20.)).child(get_model(app, cx)).child(what_for());
    }
    let words = &app.state.words;
    let empty = words.last_words.trim().is_empty() && words.dictation == Dictation::Off && words.earlier.is_empty();
    match Width::of(window) {
        Width::Small => page::stack()
            .child(dictate(app, Width::Small, cx))
            .child(sheet(app, empty, false, window, cx))
            .child(vocabulary(app, false, window, cx))
            .child(commands(false))
            .child(shortcut(app, cx)),
        width => {
            let high = f32::from(window.viewport_size().height);
            let shown = high >= 950.;
            // The parts on the side share what is left, so that both columns end together.
            let columns = page::columns()
                .child(
                    page::column("dictate-main", None)
                        .child(dictate(app, width, cx).flex_none())
                        .child(filled(sheet(app, empty, true, window, cx))),
                )
                .child(
                    page::column("dictate-settings", Some(if width == Width::Large { 440. } else { 360. }))
                        .child(filled(vocabulary(app, shown, window, cx)))
                        .child(filled(commands(shown)))
                        .child(filled(shortcut(app, cx))),
                );
            // The voice only stands here while there is no text that needs the room.
            if !empty || !sound_view::voice_below(window) {
                return columns;
            }
            div()
                .flex()
                .flex_col()
                .size_full()
                .gap(px(16.))
                .child(columns.h(gpui::Length::Auto).flex_1())
                .child(editors::voice(app).flex_none().h(px((high * 0.2).clamp(260., 330.))))
        }
    }
}

fn module(name: &'static str, story: &'static str) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_3()
        .child(title(name, 34.))
        .child(div().max_w(px(640.)).line_height(px(21.)).child(story))
}

/// The page without a speech model.
fn get_model(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    let state = &app.state.words.model;
    let download = |label: &'static str, cx: &mut Context<MicApp>| {
        button("download-model", Some("download"), label, Look::InkChosen, cx, |app, _, _| app.send(Request::DownloadModel))
    };
    let below = match state {
        Model::Downloading { done, total } => {
            let part = *done as f32 / (*total).max(1) as f32;
            let mb = |bytes: u64| bytes as f64 / 1e6;
            div()
                .flex()
                .flex_col()
                .gap_3()
                .child(progress_bar(part, theme::live()))
                .child(
                    div().flex().flex_wrap().items_center().gap_4()
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(if done < total {
                            format!("{:.0} of {:.0} MB", mb(*done), mb(*total))
                        } else {
                            "Checking the files".to_owned()
                        }))
                        .child(button("stop-download", Some("pause"), "Pause", Look::Ink, cx, |app, _, _| app.send(Request::RemoveModel)))
                        .child("You can close this window. It goes on by itself."),
                )
        }
        Model::Failed(why) => div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div().flex().items_center().gap_2()
                    .child(icon("triangle-alert", 20., theme::ink()))
                    .child(div().debug_selector(|| "model-failed".into()).font_weight(FontWeight::SEMIBOLD).child(why.clone())),
            )
            .child(
                div().flex().flex_wrap().items_center().gap_3()
                    .child(download("Go on", cx))
                    .child(button("drop-download", Some("trash-2"), "Throw away what is here", Look::Ink, cx, |app, _, _| app.send(Request::RemoveModel))),
            ),
        _ => div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_4()
            .child(download("Download the speech model", cx))
            .child(format!("{SIZE} to download, and the same on your disk. You can delete it at any time.")),
    };
    plate(theme::paint(7))
        .px(px(34.))
        .py(px(28.))
        .gap_5()
        .child(module(
            "Talk instead of typing",
            "A speech model turns what you say into text. It runs on this computer. Your voice and \
             your words are never sent anywhere, and it works without the internet once it is here.",
        ))
        .child(below)
}

fn what_for() -> Div {
    let reason = |glyph: &'static str, name: &'static str, story: &'static str| {
        div()
            .flex()
            .flex_1()
            .min_w(px(260.))
            .gap_3()
            .child(icon(glyph, 26., theme::paint(7)))
            .child(div().flex().flex_col().gap_1().min_w_0().child(title(name, 20.)).child(note(story)))
    };
    div()
        .flex()
        .flex_wrap()
        .gap_6()
        .px_3()
        .child(reason("keyboard", "Dictation", "Press a key, speak, and your words are typed into the window you are in."))
        .child(reason("captions", "Transcripts", "Read a recording, search in it, and cut words out of the copies you share."))
        .child(reason("globe", "25 languages", "English and most other European languages. It hears by itself which one you speak."))
}

/// Start and stop, what it hears, and where the words go.
fn dictate(app: &MicApp, width: Width, cx: &mut Context<MicApp>) -> Div {
    let small = width == Width::Small;
    let words = &app.state.words;
    let on = matches!(words.dictation, Dictation::Starting | Dictation::Listening);
    let types = app.state.words_settings.type_text;
    let (heading, story) = match words.dictation {
        Dictation::Off if types => ("Ready", "Press Start, click in the window where the words should go, and speak."),
        Dictation::Off => ("Ready", "Press Start and speak. Your words go to the clipboard, ready to paste."),
        Dictation::Starting => ("Getting ready", "You can start speaking. Nothing you say is lost."),
        Dictation::Listening => ("Listening", "Words appear each time you pause. It stops by itself after a minute of silence."),
        Dictation::Finishing => ("Finishing", "Writing down your last words."),
    };
    let start = div()
        .id("dictate")
        .debug_selector(|| "dictate".into())
        .role(Role::Button)
        .aria_label(if on { "Stop dictation" } else { "Start dictation" })
        .tab_index(0)
        .flex_none()
        .w(px(if small { 150. } else { 200. }))
        .h(px(if small { 60. } else { 76. }))
        .rounded_lg()
        .flex()
        .items_center()
        .justify_center()
        .gap_3()
        .bg(if on { theme::red() } else { theme::paint(7) })
        .text_color(theme::ink())
        .border_2()
        .border_color(gpui::transparent_black())
        .cursor_pointer()
        .hover(|s| s.border_color(theme::cream()))
        .focus_visible(|s| s.border_color(theme::text()))
        .on_click(cx.listener(move |app, _, window, cx| {
            // A dictated space would press the button again.
            window.blur(cx);
            app.passage = None;
            app.send(Request::Dictate(!on));
        }))
        .child(icon(if on { "square" } else { "mic" }, 28., theme::ink()))
        .child(title(if on { "Stop" } else { "Start" }, 32.));
    let warning = |id: &'static str, text: String| {
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(icon("triangle-alert", 20., theme::amber()))
            .child(div().debug_selector(move || id.into()).flex_1().min_w_0().font_weight(FontWeight::SEMIBOLD).child(text))
    };
    let place = |s: Stateful<Div>, types: bool| {
        s.tooltip(tip(if types {
            "Works on Hyprland, Sway and others that let apps type. KDE Plasma and GNOME do not, so there the words go to the clipboard."
        } else {
            "Nothing is typed. When you stop, paste the words where you want them."
        }))
    };
    let goes = div()
        .flex()
        .flex_none()
        .items_center()
        .gap_3()
        .child(div().text_color(theme::dim()).child("Your words go to"))
        .child(place(
            div().id("goes-to").child(choices(
                "type-text",
                [(true, "The window you are in".into()), (false, "The clipboard".into())],
                &types,
                theme::cream(),
                cx,
                |app, to, cx| app.edit_words(cx, |s| s.type_text = to),
            )),
            types,
        ));
    let apps = app.hearing();
    let hearing = format!("{} {}", apps.join(" and "), if apps.len() == 1 { "hears" } else { "hear" });
    let state = div()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .when(on, |s| s.child(lamp(true, theme::red(), 14.)))
                .child(title(heading, 28.)),
        )
        .child(note(story));
    let top = div().flex().flex_wrap().items_center().gap_x(px(20.)).gap_y(px(12.)).child(start);
    // A wide window has the room for the voice in the same line.
    let line = if width == Width::Large {
        div().child(top.flex_nowrap().child(state.gap_2().flex_none().w(px(560.)).child(goes)).child(live(app, on, 92.).flex_1().min_w_0()))
    } else {
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(top.child(state.flex_1().min_w(px(240.))).child(goes))
            .child(live(app, on, if small { 56. } else { 84. }))
    };
    panel()
        .gap_4()
        .child(line)
        .map(|s| match &words.notice {
            _ if app.muted() => s.child(muted_warning("You are muted, so nothing you say is heard.", cx)),
            _ if !app.connected => s.child(warning("no-mic", "The mic is not connected.".into())),
            _ if !apps.is_empty() => {
                s.child(warning("call-hears", format!("{hearing} you dictate. Mute yourself there first: muting the mic stops the dictation too.")))
            }
            Some(notice) => s.child(warning("notice", notice.clone())),
            None => s,
        })
}

/// The voice of the last seconds, in the colour of the page while it is written down.
fn live(app: &MicApp, on: bool, height: f32) -> Div {
    let levels = app.history.clone();
    let there = app.connected && !app.muted() && app.output.held > SILENT;
    let colour = if on { theme::paint(7) } else { theme::mix(theme::dim(), theme::panel(), 0.35) };
    let view = history::View { levels: |r| [r.input; 2], colour, on: true };
    let picture = canvas(|_, _, _| (), move |area, (), window, _| history::paint(area, &levels.borrow(), &view, window));
    div()
        .flex()
        .flex_col()
        .gap(px(5.))
        .child(
            div()
                .flex()
                .justify_between()
                .child(key(colour, match (there, on) {
                    (false, _) => "Hears nothing now",
                    (true, true) => "Writing this down",
                    (true, false) => "Hears you, and writes nothing down",
                }))
                .child(div().text_size(px(13.)).text_color(theme::dim()).child("Now")),
        )
        .child(div().flex_none().h(px(height)).rounded_md().overflow_hidden().bg(theme::well()).child(picture.size_full()))
}

fn soft() -> gpui::Hsla {
    theme::mix(theme::ink(), theme::cream(), 0.3)
}

fn line() -> Div {
    div().flex_none().h(px(1.)).bg(theme::mix(theme::cream(), theme::ink(), 0.2))
}

/// What was said. With room for it, a list of the passages stands beside the one that is being read.
fn sheet(app: &MicApp, empty: bool, roomy: bool, window: &Window, cx: &mut Context<MicApp>) -> Div {
    let words = &app.state.words;
    let huge = header::huge(window);
    let head = div()
        .flex()
        .flex_none()
        .items_center()
        .gap_3()
        .child(title("What you said", 24.).flex_1())
        .child(div().text_color(soft()).text_size(px(14.)).child("Only in memory, until you clear it or log out."))
        .when(!empty, |s| {
            s.child(
                button("clear-words", Some("trash-2"), "Clear", Look::Ink, cx, |app, _, _| {
                    app.passage = None;
                    app.send(Request::ClearWords)
                })
                .tooltip(tip("Forgets everything on this page. The text you already typed or pasted elsewhere stays.")),
            )
        });
    let sheet = div().flex().flex_col().gap_4().p_5().rounded_lg().bg(theme::cream()).text_color(theme::ink()).child(head);
    if empty {
        return sheet
            .when(roomy, |s| s.child(blank(huge)))
            .child(line())
            .child(steps(app.state.words_settings.type_text, if huge { 1.2 } else { 0.75 }))
            // A laptop has the height for the paper or for an example of it.
            .when(!roomy || f32::from(window.viewport_size().height) >= 950., |s| s.child(line()).child(example(roomy, if huge { 1.2 } else { 1.0 })));
    }
    let list = !words.earlier.is_empty();
    let chosen = app.passage.and_then(|at| words.earlier.iter().find(|p| p.at == at));
    if !roomy {
        return sheet.child(
            div()
                .id("words")
                .flex()
                .flex_col()
                .gap_4()
                .max_h(px(420.))
                .overflow_y_scroll()
                .child(now(app, chosen, 20., cx))
                .when(list, |s| s.child(passages(app, cx))),
        );
    }
    let side = if huge { 460. } else { 340. };
    sheet.child(
        div()
            .flex()
            .flex_1()
            .min_h(px(260.))
            .gap(px(24.))
            .when(list, |s| {
                s.child(div().id("passages").flex_none().w(px(side)).h_full().overflow_y_scroll().child(passages(app, cx)))
                    .child(div().flex_none().w(px(1.)).h_full().bg(theme::mix(theme::cream(), theme::ink(), 0.2)))
            })
            .child(
                div()
                    .id("words")
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_y_scroll()
                    // Longer lines are hard to follow.
                    .child(now(app, chosen, if huge { 27. } else { 22. }, cx).max_w(px(if huge { 1150. } else { 860. }))),
            ),
    )
}

/// The empty paper, with the place where the first word goes.
fn blank(huge: bool) -> Div {
    let (size, pitch) = if huge { (30., 56.) } else { (23., 44.) };
    let rules = canvas(|_, _, _| (), move |area, (), window, _| {
        let mut y = area.top() + px(pitch);
        while y < area.bottom() {
            window.paint_quad(fill(Bounds::new(point(area.left(), y), gpui::size(area.size.width, px(1.))), theme::ink().opacity(0.12)));
            y += px(pitch);
        }
    });
    div()
        .relative()
        .flex_1()
        .min_h(px(pitch * 2. + 2.))
        .overflow_hidden()
        .child(rules.absolute().size_full())
        .child(
            div()
                .flex()
                .items_center()
                .h(px(pitch))
                .gap_2()
                .text_size(px(size))
                .text_color(soft())
                .child(div().flex_none().w(px(3.)).h(px(size * 1.2)).rounded_full().bg(theme::mix(theme::paint(7), theme::ink(), 0.25)))
                .child("Press Start, and your words are written here."),
        )
}

/// The passage that is read: the last one, or one from the list.
fn now(app: &MicApp, chosen: Option<&Passage>, size: f32, cx: &mut Context<MicApp>) -> Div {
    let words = &app.state.words;
    let on = words.dictation != Dictation::Off;
    let text = chosen.map_or(words.last_words.trim(), |p| p.text.trim()).to_owned();
    let count = text.split_whitespace().count();
    let minutes = count.div_ceil(TYPED);
    let body = div()
        .debug_selector(|| "last-words".into())
        .text_size(px(size))
        .line_height(relative(1.5))
        .when(text.is_empty(), |s| s.text_color(soft()))
        .child(match text.as_str() {
            "" if on => "Go ahead, I am listening.".to_owned(),
            "" => "Press Start to say more.".to_owned(),
            _ => text.clone(),
        });
    let copied = text.clone();
    div().flex().flex_col().gap_4().child(body).when(count > 0, |s| {
        s.child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_3()
                .child(copy_button(app, "copy-last", "Copy", Look::InkChosen, cx, move |_| copied.clone()))
                .child(div().text_color(soft()).child(format!(
                    "{count} {}. Typing them takes about {minutes} {}.",
                    if count == 1 { "word" } else { "words" },
                    if minutes == 1 { "minute" } else { "minutes" },
                ))),
        )
    })
}

/// Every passage by day, the newest first.
fn passages(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    let words = &app.state.words;
    let last = Passage { at: words.last_at, text: words.last_words.trim().to_owned() };
    let shown = app.passage.filter(|at| words.earlier.iter().any(|p| p.at == *at));
    let mut all = div().flex().flex_col().flex_none().gap(px(4.));
    let mut day = String::new();
    let kept = words.earlier.iter().enumerate().map(|(i, p)| (Some(i), p));
    for (i, passage) in std::iter::once((None, &last)).filter(|(_, p)| !p.text.is_empty()).chain(kept) {
        let this = when::day(passage.at);
        if this != day {
            all = all.child(div().when(!day.is_empty(), |s| s.pt_3()).pb_1().font_weight(FontWeight::SEMIBOLD).text_color(soft()).child(this.clone()));
            day = this;
        }
        let at = i.map(|_| passage.at);
        let chosen = shown == at;
        let text = passage.text.clone();
        let id = i.map_or("copy-now".to_owned(), |i| format!("copy-earlier-{i}"));
        let row = i.map_or("passage-now".to_owned(), |i| format!("passage-{i}"));
        let done = app.copied.as_deref() == Some(id.as_str());
        all = all.child(
            div()
                .id(gpui::SharedString::from(row.clone()))
                .debug_selector(move || row.clone())
                .flex()
                .w_full()
                .items_center()
                .gap_3()
                .px_3()
                .py(px(7.))
                .rounded_md()
                .cursor_pointer()
                .map(|s| if chosen { s.bg(theme::ink()).text_color(theme::cream()) } else { s.hover(|s| s.bg(theme::mix(theme::cream(), theme::ink(), 0.1))) })
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.passage = at;
                    cx.notify();
                }))
                .child(div().flex_none().w(px(42.)).when(!chosen, |s| s.text_color(soft())).child(when::clock(passage.at)))
                .child(div().flex_1().min_w_0().truncate().child(text.replace('\n', " ")))
                .child(
                    button(id.clone(), Some(if done { "check" } else { "copy" }), "", Look::Ink, cx, move |app, _, cx| {
                        cx.stop_propagation();
                        app.copy(id.clone(), text.clone(), cx)
                    })
                    .tooltip(tip(if done { "Copied" } else { "Copy this" })),
                ),
        );
    }
    all
}

/// What to do, for a page without words.
fn steps(types: bool, scale: f32) -> Div {
    let large = scale.max(1.);
    let step = |n: &'static str, name: &'static str, story: &'static str| {
        div()
            .flex()
            .flex_1()
            .min_w(px(280. * scale))
            .gap_4()
            .child(title(n, 72. * scale).flex_none().line_height(relative(0.9)).text_color(theme::mix(theme::paint(7), theme::ink(), 0.25)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .gap_1()
                    .min_w_0()
                    .child(title(name, 24. * large))
                    .child(div().text_size(px(16. * large)).line_height(px(22. * large)).text_color(soft()).child(story)),
            )
    };
    let [second, third] = if types {
        [
            step("2", "Click where it goes", "A mail, a chat, a document. The words are typed into the window you are in."),
            step("3", "Speak", "Words appear each time you pause. It stops by itself after a minute of silence."),
        ]
    } else {
        [
            step("2", "Speak", "Words appear here each time you pause. It stops by itself after a minute of silence."),
            step("3", "Paste", "When you stop, everything you said is on the clipboard."),
        ]
    };
    div()
        .debug_selector(|| "dictate-steps".into())
        .flex()
        .flex_none()
        .flex_wrap()
        .gap_6()
        .py_2()
        .child(step("1", "Press Start", "Or the key you gave it. You can speak right away, nothing is lost."))
        .child(second)
        .child(third)
}

/// Something said, and what it becomes. The new lines are made by the code that writes a dictation down.
fn example(roomy: bool, scale: f32) -> Div {
    const SAID: &str = "Hi Sam, new paragraph the new scanner build is ready for you to try. New line call me if \
        anything looks wrong. New paragraph thanks, Alex";
    static WRITTEN: LazyLock<String> = LazyLock::new(|| spoken_lines(SAID));
    let side = |name: &'static str| {
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(260.))
            .gap_2()
            .child(div().font_weight(FontWeight::SEMIBOLD).text_color(soft()).text_size(px(15. * scale)).child(name))
    };
    let words = |text: String| div().text_size(px(if roomy { 21. } else { 17. } * scale)).line_height(relative(1.45)).child(text);
    // The commands stand out in what is said.
    let mut said = div().flex().flex_wrap().gap_x(px(6. * scale)).text_size(px(if roomy { 21. } else { 17. } * scale)).line_height(relative(1.45));
    let all: Vec<&str> = SAID.split_whitespace().collect();
    let mut i = 0;
    while i < all.len() {
        let command = all[i].eq_ignore_ascii_case("new") && all.get(i + 1).is_some_and(|w| ["line", "paragraph"].contains(w));
        said = said.child(if command {
            i += 1;
            div().px(px(7.)).rounded_md().bg(theme::paint(7)).child(format!("{} {}", all[i - 1].to_lowercase(), all[i]))
        } else {
            div().child(all[i])
        });
        i += 1;
    }
    div()
        .flex()
        .flex_wrap()
        .items_start()
        .gap(px(28.))
        .child(side("You say").child(said))
        .child(
            side("It writes").child(
                words(WRITTEN.clone())
                    .p(px(18. * scale))
                    .rounded_md()
                    .bg(theme::mix(theme::cream(), gpui::white(), 0.6))
                    .border_1()
                    .border_color(theme::mix(theme::cream(), theme::ink(), 0.2)),
            ),
        )
}

/// What can be said for the shape of the text. `shown` draws what each does on a piece of paper.
fn commands(shown: bool) -> Div {
    let ink = |wide: f32| div().flex_none().h(px(5.)).w(gpui::relative(wide)).rounded_full().bg(theme::mix(theme::ink(), theme::cream(), 0.45));
    let paper = |gap: f32| {
        div()
            .flex_none()
            .w(px(150.))
            .h(px(92.))
            .flex()
            .flex_col()
            .justify_center()
            .gap(px(8.))
            .px_4()
            .rounded_md()
            .bg(theme::cream())
            .children([ink(1.), ink(0.62)])
            .child(div().flex_none().h(px(gap)))
            .children([ink(0.9), ink(0.4)])
    };
    let say = |words: &'static str, does: &'static str, gap: f32| {
        let chip = div().flex_none().px_2().py(px(2.)).rounded_sm().bg(theme::well()).font_weight(FontWeight::SEMIBOLD).child(words);
        if shown {
            let named = div().flex().flex_col().items_start().gap_2().flex_1().min_w_0().child(chip).child(div().text_color(theme::dim()).child(does));
            return div().flex().items_center().gap_3().child(named).child(paper(gap));
        }
        div()
            .flex()
            .items_center()
            .gap_3()
            .child(chip.w(px(128.)))
            .child(div().flex_1().min_w_0().text_color(theme::dim()).child(does))
    };
    panel()
        .child(title("Say it while you dictate", 22.))
        .child(say("new line", "Goes to the next line", 0.))
        .child(say("new paragraph", "Leaves an empty line", 10.))
        .child(note("Full stops, commas and capitals come by themselves. It hears which of 25 languages you speak."))
}

fn vocabulary(app: &MicApp, shown: bool, window: &Window, cx: &mut Context<MicApp>) -> Div {
    let terms = &app.state.words_settings.vocabulary;
    let mut chips = div().flex().flex_wrap().gap_2();
    for (i, term) in terms.iter().enumerate() {
        let gone = term.clone();
        chips = chips.child(
            button(format!("term-{i}"), Some("x"), term.clone(), Look::Quiet, cx, move |app, _, cx| {
                app.edit_words(cx, |s| s.vocabulary.retain(|t| *t != gone))
            })
            .max_w_full()
            .tooltip(tip("Press to take it off the list")),
        );
    }
    panel()
        .child(title("Names, written your way", 22.))
        .child(note("Names of people, products and places. Add them the way they must be written, and it gets the capitals and spaces right."))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(app.text_field("term", InputField::Term, "Name or term", px(230.), window, cx))
                .child(button("add-term", Some("plus"), "Add", Look::Quiet, cx, |app, _, cx| app.accept(InputField::Term, cx))),
        )
        .child(chips)
        .when(terms.is_empty() || shown, |s| {
            let turns = |heard: &'static str, written: &'static str| {
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(div().w(px(110.)).text_color(theme::dim()).child(heard))
                    .child(div().text_color(theme::dim()).child("→"))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(written))
            };
            s.child(div().text_size(px(13.)).text_color(theme::dim()).child("Without them, and with them"))
                .child(turns("pipe wire", "PipeWire")).child(turns("mobile nav", "MobileNAV")).child(turns("git hub", "GitHub"))
        })
}

fn shortcut(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    // Hyprland reads its settings from a Lua file where there is one.
    static BIND: LazyLock<Option<(&str, &str)>> = LazyLock::new(|| {
        std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE")?;
        let folder = std::env::home_dir()?.join(".config/hypr");
        Some(if folder.join("hyprland.lua").exists() { ("hyprland.lua", HYPRLAND_LUA) } else { ("hyprland.conf", HYPRLAND) })
    });
    let line = |text: &'static str, copy: Stateful<Div>| {
        div()
            .flex()
            .items_center()
            .gap_2()
            .pl_3()
            .rounded_md()
            .bg(theme::well())
            .child(div().flex_1().min_w_0().py(px(6.)).font_family("monospace").text_size(px(13.)).child(text))
            .child(copy.tooltip(tip("Copy")))
    };
    let page = panel()
        .child(title("Start it with a key", 22.))
        .child(note("Give this command a key in your desktop's shortcut settings. The key starts it, and stops it again."))
        .child(line(COMMAND, copy_button(app, "copy-command", "", Look::Quiet, cx, |_| COMMAND.into())));
    match *BIND {
        Some((file, text)) => page
            .child(note(format!("Or add this line to {file}, for Super and D.")))
            .child(line(text, copy_button(app, "copy-hyprland", "", Look::Quiet, cx, move |_| text.into()))),
        None => page,
    }
}
