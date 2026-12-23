//! The Dictate page: speak and have it typed, read back what was said, the words to spell a certain way, and
//! the speech model.
use crate::{
    app::{Confirm, InputField, MicApp, SILENT},
    controls::{Look, button, choices, icon, lamp, led_row, note, panel, plate, tip, title},
    editors, header,
    page::{self, Width, filled},
    recordings_view::muted_warning,
    sound_view, theme,
    transcript_view::{always, copy_button, progress_bar},
    when,
};
use gpui::{Context, Div, FontWeight, Role, Stateful, Window, div, prelude::*, px, relative};
use xdm100_core::{
    ipc::Request,
    words::{Dictation, Model},
};

const SIZE: &str = "672 MB";
const COMMAND: &str = "xdm100d dictate toggle";
const HYPRLAND: &str = "bind = SUPER, D, exec, xdm100d dictate toggle";

pub fn render(app: &MicApp, window: &Window, cx: &mut Context<MicApp>) -> Div {
    if app.state.words.model != Model::Ready {
        return page::stack().gap(px(20.)).child(get_model(app, cx)).child(what_for());
    }
    let settings = [typing(app, cx), vocabulary(app, window, cx), shortcut(app, cx), transcripts(app, cx)];
    match Width::of(window) {
        Width::Small => page::stack().child(dictate(app, cx)).child(paper(app, 0.75, cx)).children(settings),
        width => page::columns()
            .child(
                page::column("dictate-main", None)
                    .child(dictate(app, cx).flex_none())
                    .child(filled(paper(app, if header::huge(window) { 1.6 } else { 1.0 }, cx)))
                    .when(sound_view::voice_below(window), |s| s.child(editors::voice(app).flex_none().h(px(420.)))),
            )
            .child(
                page::column("dictate-settings", Some(if width == Width::Large { 440. } else { 380. }))
                    .children(settings.map(Styled::flex_none)),
            ),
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

/// Start and stop, and whether it hears anything.
fn dictate(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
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
    let level = if app.connected { [app.output.level, app.output.held] } else { [SILENT; 2] };
    let big = div()
        .id("dictate")
        .debug_selector(|| "dictate".into())
        .role(Role::Button)
        .aria_label(if on { "Stop dictation" } else { "Start dictation" })
        .tab_index(0)
        .flex_none()
        .w(px(168.))
        .h(px(60.))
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
            app.send(Request::Dictate(!on));
        }))
        .child(icon(if on { "square" } else { "mic" }, 26., theme::ink()))
        .child(title(if on { "Stop" } else { "Start" }, 28.));
    let warning = |id: &'static str, text: String| {
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(icon("triangle-alert", 20., theme::amber()))
            .child(div().debug_selector(move || id.into()).font_weight(FontWeight::SEMIBOLD).child(text))
    };
    panel()
        .gap_4()
        .child(
            div().flex().items_center().gap_5().child(big).child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .when(on, |s| s.child(lamp(true, theme::red(), 14.)))
                            .child(title(heading, 26.)),
                    )
                    .child(note(story)),
            ),
        )
        .child(led_row(level[0], level[1]))
        .map(|s| match &words.notice {
            _ if app.muted() => s.child(muted_warning("You are muted, so nothing you say is heard.", cx)),
            _ if !app.connected => s.child(warning("no-mic", "The mic is not connected.".into())),
            Some(notice) => s.child(warning("notice", notice.clone())),
            None => s,
        })
}

/// What was said, the newest first. `scale`: a 4K window has room for steps that are read from across the desk.
fn paper(app: &MicApp, scale: f32, cx: &mut Context<MicApp>) -> Div {
    let words = &app.state.words;
    let heard = words.last_words.trim();
    let on = words.dictation != Dictation::Off;
    let count = heard.split_whitespace().count();
    let soft = theme::mix(theme::ink(), theme::cream(), 0.35);
    let head = div()
        .flex()
        .flex_none()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_2()
        .child(title("What you said", 22.))
        .when(!heard.is_empty() || !words.earlier.is_empty(), |s| {
            s.child(
                button("clear-words", Some("trash-2"), "Clear", Look::Ink, cx, |app, _, _| app.send(Request::ClearWords))
                    .tooltip(tip("Forgets everything on this page. The text you already typed or pasted elsewhere stays.")),
            )
        });
    let empty = heard.is_empty() && !on && words.earlier.is_empty();
    let now = div()
        .flex()
        .flex_col()
        .flex_none()
        .gap_2()
        .child(if empty {
            steps(app.state.words_settings.type_text, scale)
        } else {
            div()
                .debug_selector(|| "last-words".into())
                .text_size(px(21.))
                .line_height(px(31.))
                .when(heard.is_empty(), |s| s.text_color(soft))
                .child(match heard {
                    "" if on => "Go ahead, I am listening.".to_owned(),
                    "" => "Press Start to say more.".to_owned(),
                    heard => heard.to_owned(),
                })
        })
        .when(!heard.is_empty(), |s| {
            s.child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(copy_button(app, "copy-last", "Copy", Look::Ink, cx, |app| app.state.words.last_words.trim().to_owned()))
                    .child(div().text_color(soft).child(format!("{count} {}", if count == 1 { "word" } else { "words" }))),
            )
        });
    let mut earlier = div().flex().flex_col().flex_none();
    let mut day = String::new();
    for (i, passage) in words.earlier.iter().enumerate() {
        let this = when::day(passage.at);
        if this != day {
            earlier = earlier.child(div().pt_3().font_weight(FontWeight::SEMIBOLD).text_color(soft).child(format!("Earlier, {}", this.to_lowercase())));
            day = this;
        }
        let text = passage.text.clone();
        let id = format!("copy-earlier-{i}");
        let done = app.copied.as_deref() == Some(id.as_str());
        earlier = earlier.child(
            div()
                .flex()
                .items_start()
                .gap_3()
                .py_2()
                .border_t_1()
                .border_color(theme::mix(theme::cream(), theme::ink(), 0.2))
                .child(div().flex_none().w(px(44.)).pt(px(5.)).text_color(soft).child(when::clock(passage.at)))
                .child(div().flex_1().min_w_0().pt(px(3.)).line_height(px(24.)).child(text.clone()))
                .child(
                    button(id.clone(), Some(if done { "check" } else { "copy" }), "", Look::Ink, cx, move |app, _, cx| {
                        app.copy(id.clone(), text.clone(), cx)
                    })
                    .tooltip(tip(if done { "Copied" } else { "Copy this" })),
                ),
        );
    }
    let sheet = div().flex().flex_col().gap_3().p_5().rounded_lg().bg(theme::cream()).text_color(theme::ink()).child(head);
    let hint = div().flex_none().text_color(soft).child("Kept in memory until you clear it or log out. Never written to disk.");
    let small = scale < 1.0;
    let words = div().id("words").flex().flex_col().gap_4().when(empty && !small, |s| s.justify_center()).child(now).child(earlier);
    sheet.child(if small { words.max_h(px(420.)) } else { words.flex_1().min_h(px(200.)) }.overflow_y_scroll()).child(hint)
}

fn typing(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    let settings = &app.state.words_settings;
    let say = |words: &'static str, does: &'static str| {
        div()
            .flex()
            .items_center()
            .gap_3()
            .child(div().flex_none().px_2().rounded_sm().bg(theme::well()).font_weight(FontWeight::SEMIBOLD).child(words))
            .child(div().text_color(theme::dim()).child(does))
    };
    panel()
        .child(title("Where your words go", 22.))
        .child(choices(
            "type-text",
            [(true, "Typed into the window".into()), (false, "To the clipboard".into())],
            &settings.type_text,
            theme::paint(7),
            cx,
            |app, to, cx| app.edit_words(cx, |s| s.type_text = to),
        ))
        .child(note(if settings.type_text {
            "Works on Hyprland, Sway and others that let apps type. KDE Plasma and GNOME do not, so there the words go to the clipboard."
        } else {
            "Nothing is typed. When you stop, paste the words where you want them."
        }))
        .child(say("new line", "starts a new line"))
        .child(say("new paragraph", "leaves an empty line first"))
}

/// What to do, for a page without words.
fn steps(types: bool, scale: f32) -> Div {
    let soft = theme::mix(theme::ink(), theme::cream(), 0.35);
    let step = |n: &'static str, name: &'static str, story: &'static str| {
        div()
            .flex()
            .flex_1()
            .min_w(px(210. * scale))
            .gap_4()
            .child(title(n, 72. * scale).flex_none().line_height(relative(0.9)).text_color(theme::mix(theme::paint(7), theme::ink(), 0.25)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .min_w_0()
                    .child(title(name, 24. * scale.max(1.)))
                    .child(div().text_size(px(16. * scale.max(1.))).line_height(px(22. * scale.max(1.))).text_color(soft).child(story)),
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
        .flex_wrap()
        .gap_6()
        .py_4()
        .child(step("1", "Press Start", "Or the key you gave it. You can speak right away, nothing is lost."))
        .child(second)
        .child(third)
}

fn vocabulary(app: &MicApp, window: &Window, cx: &mut Context<MicApp>) -> Div {
    let mut chips = div().flex().flex_wrap().gap_2();
    for (i, term) in app.state.words_settings.vocabulary.iter().enumerate() {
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
        .child(title("Names and terms", 22.))
        .child(note(
            "Words that must be written a certain way, such as MobileNAV. When the text has the same \
             letters, with other capitals or with spaces, it is written your way.",
        ))
        .child(
            div().flex().flex_wrap().items_center().gap_2()
                .child(app.text_field("term", InputField::Term, "Name or term", px(230.), window, cx))
                .child(button("add-term", Some("plus"), "Add", Look::Quiet, cx, |app, _, cx| app.accept(InputField::Term, cx))),
        )
        .child(chips)
}

fn shortcut(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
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
    panel()
        .child(title("Start it with a key", 22.))
        .child(note("Give this command a key in your desktop's shortcut settings. The key starts it, and stops it again."))
        .child(line(COMMAND, copy_button(app, "copy-command", "", Look::Quiet, cx, |_| COMMAND.into())))
        .child(note("On Hyprland, one line in hyprland.conf does it. This one uses Super and D."))
        .child(line(HYPRLAND, copy_button(app, "copy-hyprland", "", Look::Quiet, cx, |_| HYPRLAND.into())))
}

/// Recordings and the speech model that writes them down.
fn transcripts(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    let sure = app.confirm == Some(Confirm::DeleteModel);
    let row = panel()
        .child(title("Recordings as text", 22.))
        .child(always(app, "always-transcribe", cx))
        .child(div().flex_none().h(px(1.)).bg(theme::line()));
    if !sure {
        return row.child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(icon("check", 20., theme::live()).flex_none())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(div().font_weight(FontWeight::SEMIBOLD).child("The speech model is ready"))
                        .child(note(format!("25 languages, on this computer only, {SIZE}.")).text_size(px(13.5))),
                )
                .child(
                    button("delete-model", Some("trash-2"), "", Look::Quiet, cx, |app, _, cx| {
                        app.confirm = Some(Confirm::DeleteModel);
                        cx.notify();
                    })
                    .tooltip(tip("Delete the speech model")),
                ),
        );
    }
    row.child(note("Delete it? Your transcripts stay. To dictate again you have to download it again."))
        .child(
            div().flex().gap_2()
                .child(button("delete-model-yes", None, "Delete", Look::Lit(theme::red()), cx, |app, _, cx| {
                    app.confirm = None;
                    app.send(Request::RemoveModel);
                    cx.notify();
                }))
                .child(button("delete-model-no", None, "Keep it", Look::Quiet, cx, |app, _, cx| {
                    app.confirm = None;
                    cx.notify();
                })),
        )
}
