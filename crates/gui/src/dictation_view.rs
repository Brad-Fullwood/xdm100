//! The Dictation page: speak and have it typed, the words to spell a certain way, and the speech
//! model.
use crate::{
    app::{Confirm, InputField, MicApp},
    controls::{Look, button, choices, icon, lamp, led_row, note, panel, plate, tip, title},
    recordings_view::muted_warning,
    theme,
    transcript_view::{always, copy_button, progress_bar},
};
use gpui::{Context, Div, FontWeight, Role, Window, div, prelude::*, px};
use xdm100_core::{
    ipc::Request,
    words::{Dictation, Model},
};

const SIZE: &str = "672 MB";
const COMMAND: &str = "xdm100d dictate toggle";
const HYPRLAND: &str = "bind = SUPER, D, exec, xdm100d dictate toggle";

pub fn render(app: &MicApp, window: &Window, cx: &mut Context<MicApp>) -> Div {
    let page = div().flex().flex_col().gap_5();
    if app.state.words.model != Model::Ready {
        return page.child(get_model(app, cx)).child(what_for());
    }
    page.child(dictate(app, cx))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_start()
                .gap_5()
                .child(typing(app, cx).flex_1().min_w(px(360.)))
                .child(vocabulary(app, window, cx).flex_1().min_w(px(360.))),
        )
        .child(shortcut(app, cx))
        .child(model(app, cx))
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

/// Start, stop, and what was heard.
fn dictate(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    let words = &app.state.words;
    let on = matches!(words.dictation, Dictation::Starting | Dictation::Listening);
    let types = app.state.words_settings.type_text;
    let (heading, story) = match words.dictation {
        Dictation::Off if types => ("Ready", "Press the button, click in the window where the words should go, and speak."),
        Dictation::Off => ("Ready", "Press the button and speak. Your words go to the clipboard, ready to paste."),
        Dictation::Starting => ("Getting ready", "You can start speaking. Nothing you say is lost."),
        Dictation::Listening => ("Listening", "Words appear each time you pause. It stops by itself after a minute of silence."),
        Dictation::Finishing => ("Finishing", "Writing down your last words."),
    };
    let level = if app.connected { [app.output.level, app.output.held] } else { [crate::app::SILENT; 2] };
    let glyph = if on { "square" } else { "mic" };
    let big = div()
        .id("dictate")
        .debug_selector(|| "dictate".into())
        .role(Role::Button)
        .aria_label(if on { "Stop dictation" } else { "Start dictation" })
        .tab_index(0)
        .flex_none()
        .size(px(112.))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(theme::well())
        .border_4()
        .border_color(if on { theme::red() } else { theme::ink() })
        .cursor_pointer()
        .hover(|s| s.bg(theme::raised()))
        .focus_visible(|s| s.border_color(theme::text()))
        .on_click(cx.listener(move |app, _, window, cx| {
            // A dictated space would press the button again.
            window.blur(cx);
            app.send(Request::Dictate(!on));
        }))
        .child(icon(glyph, 46., if on { theme::red() } else { theme::text() }));
    let heard = words.last_words.trim();
    let paper = div()
        .flex()
        .flex_col()
        .gap_3()
        .p_4()
        .rounded_md()
        .bg(theme::cream())
        .child(
            div()
                .id("last-words")
                .debug_selector(|| "last-words".into())
                .max_h(px(200.))
                .overflow_y_scroll()
                .text_size(px(18.))
                .line_height(px(26.))
                .child(if heard.is_empty() { "Your words show up here.".to_owned() } else { heard.to_owned() }),
        )
        .when(!heard.is_empty(), |s| {
            s.child(div().flex().child(copy_button(app, "copy-last", "Copy", Look::Ink, cx, |app| app.state.words.last_words.trim().to_owned())))
        });
    let muted = app.state.mic.as_ref().is_some_and(|m| m.muted);
    let mut warnings = div().flex().flex_col().gap_3();
    if muted {
        warnings = warnings.child(muted_warning("The mic is muted, so nothing you say is heard.", cx));
    } else if let Some(notice) = &words.notice {
        warnings = warnings.child(
            div().flex().items_center().gap_2()
                .child(icon("triangle-alert", 20., theme::amber()))
                .child(div().debug_selector(|| "notice".into()).font_weight(FontWeight::SEMIBOLD).child(notice.clone())),
        );
    }
    let warned = muted || words.notice.is_some();
    div()
        .flex()
        .flex_col()
        .gap_3()
        .child(
            plate(theme::paint(7))
                .px(px(34.))
                .py(px(28.))
                .gap_5()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_6()
                        .child(big)
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .gap_2()
                                .child(
                                    div().flex().items_center().gap_3()
                                        .child(lamp(on, theme::red(), 14.))
                                        .child(title(heading, 34.)),
                                )
                                .child(story)
                                .child(div().pt_1().child(led_row(level[0], level[1]))),
                        ),
                )
                .child(paper),
        )
        .when(warned, |s| s.child(panel().child(warnings)))
}

fn typing(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    let settings = &app.state.words_settings;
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
            "Works on desktops that let apps type, such as Hyprland and Sway. KDE Plasma and GNOME \
             do not, so there your words go to the clipboard and you paste them."
        } else {
            "Nothing is typed. When you stop, paste the words where you want them."
        }))
        .child(note("Say \"new line\" or \"new paragraph\" to start one."))
        .child(title("Transcripts", 22.).pt_2())
        .child(div().flex().child(always(app, "always-transcribe", cx)))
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
    let line = |text: &'static str| {
        div()
            .flex_1()
            .min_w(px(300.))
            .px_3()
            .py(px(6.))
            .rounded_md()
            .bg(theme::well())
            .font_family("monospace")
            .text_size(px(14.))
            .child(text)
    };
    let row = || div().flex().flex_wrap().items_center().gap_3();
    panel()
        .child(title("Start it with a key", 22.))
        .child(note(
            "Give this command a key in your desktop's keyboard shortcut settings. Press the key to \
             start, and again to stop.",
        ))
        .child(row().child(line(COMMAND)).child(copy_button(app, "copy-command", "Copy", Look::Quiet, cx, |_| COMMAND.into())))
        .child(note("On Hyprland, add this line to hyprland.conf. It uses the Super key with D."))
        .child(row().child(line(HYPRLAND)).child(copy_button(app, "copy-hyprland", "Copy", Look::Quiet, cx, |_| HYPRLAND.into())))
}

fn model(app: &MicApp, cx: &mut Context<MicApp>) -> Div {
    let sure = app.confirm == Some(Confirm::DeleteModel);
    let row = div().flex().flex_wrap().items_center().justify_between().gap_3().px_3();
    if !sure {
        return row
            .child(note(format!("The speech model uses {SIZE} of your disk. Everything it hears stays on this computer.")))
            .child(button("delete-model", Some("trash-2"), "Delete the model", Look::Quiet, cx, |app, _, cx| {
                app.confirm = Some(Confirm::DeleteModel);
                cx.notify();
            }));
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
