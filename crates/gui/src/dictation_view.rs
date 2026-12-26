//! The Dictate page: speak and have it typed, read back what was said, the words to spell a certain way, and
//! the speech model.
use crate::{
    bar::Scrolls,
    app::{InputField, MicApp, SILENT},
    chart::key,
    controls::{Look, blocked, button, choices, duration, icon, lamp, note, panel, plate, tip, title},
    header, history,
    page::{self, Width},
    recordings_view::muted_warning,
    theme,
    transcript_view::{copy_button, progress_bar},
    when,
};
use gpui::{Context, Div, FontWeight, HighlightStyle, Hsla, Role, ScrollHandle, Stateful, StyledText, Window, canvas, div, prelude::*, px, relative};
use std::{cell::Cell, collections::BTreeMap, hash::{DefaultHasher, Hash, Hasher}, ops::Range, sync::LazyLock, time::{SystemTime, UNIX_EPOCH}};
use xdm100_core::{
    ipc::Request,
    transcript::{letters, spoken_lines},
    words::{Dictation, Model, Passage, WordsState},
};

pub const SIZE: &str = "672 MB";
const COMMAND: &str = "xdm100d dictate toggle";
const HYPRLAND: &str = "bind = SUPER, D, exec, xdm100d dictate toggle";
const HYPRLAND_LUA: &str = "hl.bind(\"SUPER + D\", hl.dsp.exec_cmd(\"xdm100d dictate toggle\"))";
const HYPRLAND_LUA_SPLIT: &str = "hl.bind(\"SUPER + D\",\n  hl.dsp.exec_cmd(\"xdm100d dictate toggle\"))";
/// Words a minute, for how long the same text takes on a keyboard. Most people type 40.
const TYPED: usize = 40;

/// The service owns the text. Keep only byte ranges for the corrections made in this window.
#[derive(Default)]
pub(crate) struct Session {
    pub(crate) query: String,
    fixes: BTreeMap<u64, Fixes>,
    /// The paper, and how much stood on it when it was last drawn: new words are followed down.
    scroll: ScrollHandle,
    shown: Cell<usize>,
}

#[derive(Default)]
struct Fixes {
    version: u64,
    ranges: Vec<Range<usize>>,
}

fn version(text: &str) -> u64 {
    let mut hash = DefaultHasher::new();
    text.hash(&mut hash);
    hash.finish()
}

impl Session {
    pub(crate) fn keep(&mut self, words: &WordsState) {
        if words.last_words.is_empty() && words.earlier.is_empty() {
            self.query.clear();
            self.fixes.clear();
        } else {
            self.fixes.retain(|at, _| words.last_at == *at || words.earlier.iter().any(|p| p.at == *at));
        }
    }

    /// A different window can also correct a passage. Never apply old offsets to its new text.
    fn marks(&self, at: u64, text: &str) -> &[Range<usize>] {
        self.fixes.get(&at).filter(|f| f.version == version(text)).map_or(&[], |f| f.ranges.as_slice())
    }

    fn fix(&mut self, at: u64, old: &str, place: Range<usize>, to: &str) -> String {
        let text = mended(old, place.clone(), to).trim().to_owned();
        let mut ranges = self.marks(at, old).to_owned();
        let shift = text.len() as isize - old.len() as isize;
        ranges.retain_mut(|part| {
            if part.start >= place.end {
                *part = part.start.saturating_add_signed(shift)..part.end.saturating_add_signed(shift);
                true
            } else {
                part.end <= place.start
            }
        });
        if !to.is_empty() {
            ranges.push(place.start..place.start + to.len());
            ranges.sort_unstable_by_key(|r| r.start);
        }
        self.fixes.insert(at, Fixes { version: version(&text), ranges });
        text
    }
}

/// The service lists the newest first. Paste passages in the order they were spoken.
fn joined(words: &WordsState) -> String {
    words.earlier.iter().rev().map(|p| p.text.trim()).chain([words.last_words.trim()])
        .filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n\n")
}

pub fn render(app: &MicApp, window: &Window, cx: &mut Context<MicApp>) -> Div {
    if app.state.words.model != Model::Ready {
        return page::stack().gap(px(20.)).child(get_model(app, cx)).child(what_for());
    }
    let words = &app.state.words;
    let empty = words.last_words.trim().is_empty() && words.dictation == Dictation::Off && words.earlier.is_empty();
    let width = Width::of(window);
    let start = dictate(app, width, header::low(window), cx).flex_none();
    match width {
        Width::Small => page::stack()
            .child(start)
            .child(sheet(app, empty, window, cx).flex_none())
            .child(before(app, window, cx).flex_none())
            .when(!alone(app), |s| s.child(commands().flex_none()))
            .child(vocabulary(app, false, !empty, window, cx))
            .child(shortcut(app, width, !empty, cx)),
        width => {
            // A few passages leave the side with the room for the cards themselves.
            let folds = !empty && (header::low(window) || !few(app));
            let names = vocabulary(app, !header::low(window), folds, window, cx).flex_none();
            let shortcut = shortcut(app, width, folds, cx).flex_none();
            let session = &app.dictation;
            let now = app.state.words.last_words.len();
            if session.shown.replace(now) < now && app.state.words.dictation != Dictation::Off {
                session.scroll.scroll_to_bottom();
            }
            // As high as the words, and it scrolls when they need more than the panel under it leaves.
            let paper = div().id("dictate-main").flex().flex_col().flex_initial().min_h_0()
                .child(sheet(app, empty, window, cx).flex_none())
                .scrolls_with("dictate-main", &session.scroll);
            // Keep Start and Stop in reach while the passage history scrolls.
            let side = if header::huge(window) { 620. } else if width == Width::Large { 516. } else if header::tight(window) { 390. } else { 424. };
            let main = div().flex().flex_col().gap_4().flex_1().min_w_0().min_h_0()
                .child(start)
                .child(paper)
                // It ends with what it holds, and scrolls when the window has no room for all of it.
                .child(before(app, window, cx).flex_initial().min_h(px(if header::low(window) { 150. } else { 230. })));
            page::columns().child(main).child(
                page::column("dictate-settings", Some(side))
                    .when(!alone(app), |s| s.child(commands().flex_none()))
                    .map(|s| if empty { s.child(shortcut).child(names) } else { s.child(names).child(shortcut) })
                    .scrolls("dictate-settings"),
            )
        }
    }
}

/// The passage on the paper: what is said now, or else the last one that was not forgotten. With its place among the
/// earlier ones.
fn newest(words: &WordsState) -> Option<(Option<usize>, Passage)> {
    let last = Passage { at: words.last_at, text: words.last_words.trim().to_owned() };
    if words.dictation != Dictation::Off || !last.text.is_empty() {
        return Some((None, last));
    }
    words.earlier.first().map(|p| (Some(0), p.clone()))
}

/// The passages under the paper, with their places.
fn others(words: &WordsState) -> impl Iterator<Item = (usize, &Passage)> {
    let first = usize::from(matches!(newest(words), Some((Some(_), _))));
    words.earlier.iter().enumerate().skip(first)
}

/// Nothing stands under the paper yet, so there is room for what can be said.
fn alone(app: &MicApp) -> bool {
    others(&app.state.words).next().is_none()
}

/// So few passages that the page has room to spare.
fn few(app: &MicApp) -> bool {
    others(&app.state.words).count() < 4
}

/// What the page looks for among the passages before this one, in small letters.
fn query(app: &MicApp) -> String {
    app.dictation.query.trim().to_lowercase()
}

/// Under the paper: the passages before it, or how to shape a text while there are none.
fn before(app: &MicApp, window: &Window, cx: &mut Context<MicApp>) -> Div {
    let words = &app.state.words;
    let small = Width::of(window) == Width::Small;
    let list = div().id("words").flex().flex_col();
    let panel = panel().debug_selector(|| "dictate-earlier".into());
    let scrolls = |list: Stateful<Div>| if small { list } else { list.flex_initial().min_h_0().scrolls("words") };
    if alone(app) {
        let roomy = !small && !header::low(window);
        let list = list.gap_4()
            .child(sayings(!small))
            .child(example(roomy, if page::tall(window) { 1.0 } else if roomy { 0.85 } else { 0.75 }).flex_none());
        return panel.max_w(px(1040.)).child(title("Say it while you dictate", 22.)).child(scrolls(list));
    }
    let query = query(app);
    let count = others(words).count();
    let head = div().flex().flex_none().flex_wrap().items_center().gap_3()
        .child(title("Earlier", 22.))
        .child(note(if count == 1 { "1 passage".to_owned() } else { format!("{count} passages") }))
        .child(app.text_field("find-passage", InputField::Passages, "Find a passage", px(250.), window, cx))
        .when(!query.is_empty(), |s| {
            s.child(button("all-passages", Some("x"), "Show all", Look::Quiet, cx, |app, _, cx| {
                app.dictation.query.clear();
                cx.notify();
            }))
        });
    let size = if page::tall(window) { 20. } else if small { 17. } else { 18. };
    let mut days: Vec<(String, Vec<Div>)> = Vec::new();
    for (i, said) in others(words).filter(|(_, p)| query.is_empty() || p.text.to_lowercase().contains(&query)) {
        let day = when::day(said.at);
        let one = passage(app, Some(i), said, size, Place::Dark, window, cx);
        match days.last_mut().filter(|(name, _)| *name == day) {
            Some((_, all)) => all.push(one),
            None => days.push((day, vec![one])),
        }
    }
    let none = days.is_empty();
    let list = list
        // The page is about today, so only another day is named.
        .children(days.into_iter().map(|(day, all)| {
            div().flex().flex_col()
                .when(day != "Today", |s| s.child(div().pt_4().child(title(day, 19.))))
                .child(div().grid().grid_cols(if page::grand(window) { 2 } else { 1 }).gap_x(px(40.)).children(all))
        }))
        .when(none, |s| {
            let shown = newest(words).is_some_and(|(_, p)| p.text.to_lowercase().contains(&query));
            s.child(div().debug_selector(|| "no-passage".into()).pt_2().text_color(theme::dim())
                .child(if shown { "Only the passage above has those words." } else { "No passage has those words." }))
        });
    panel.child(head).child(scrolls(list))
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

/// Whether the words are typed. Some desktops refuse that, which only the first words tell.
fn types(app: &MicApp) -> bool {
    app.state.words_settings.type_text && !app.state.words.no_typing
}

/// Start and stop, what it hears, and where the words go.
fn dictate(app: &MicApp, width: Width, low: bool, cx: &mut Context<MicApp>) -> Div {
    let small = width == Width::Small;
    let words = &app.state.words;
    let on = matches!(words.dictation, Dictation::Starting | Dictation::Listening);
    let types = types(app);
    let (heading, story) = match words.dictation {
        Dictation::Off if types => ("Ready", "Press Start, click where the words should go, and speak."),
        Dictation::Off if app.state.words.no_typing => ("Ready", "Speak, then paste. This desktop does not let apps type."),
        Dictation::Off => ("Ready", "Speak, then paste."),
        Dictation::Starting => ("Getting ready", "You can start speaking. Nothing you say is lost."),
        Dictation::Listening if types => ("Listening", "Typing into the window you are in each time you pause."),
        Dictation::Listening => ("Listening", "Copying to the clipboard each time you pause."),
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
            app.mending = None;
            app.active_input = None;
            app.dictation.query.clear();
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
            .child(div().debug_selector(move || id.into()).min_w_0().font_weight(FontWeight::SEMIBOLD).child(text))
    };
    let place = |s: Stateful<Div>, types: bool| {
        s.tooltip(tip(if types {
            "Works on Hyprland, Sway and others that let apps type. KDE Plasma and GNOME do not, so there the words go to the clipboard."
        } else {
            "Nothing is typed. When you stop, paste the words where you want them."
        }))
    };
    let refused = app.state.words_settings.type_text && words.no_typing;
    let goes = div()
        .flex()
        .flex_none()
        .items_center()
        .gap_3()
        .child(div().text_color(theme::dim()).child("Your words go to"))
        .child(if refused {
            div().id("goes-to").flex().items_center().gap_2()
                .child(blocked("type-text-refused", "The window you are in", "This desktop does not let apps type. Hyprland, Sway and others do."))
                .child(div().debug_selector(|| "clipboard-only".into()).px_3().py(px(5.)).rounded_md().bg(theme::cream()).text_color(theme::ink())
                    .font_weight(FontWeight::SEMIBOLD).text_size(px(14.)).child("The clipboard"))
        } else { place(
            div().id("goes-to").child(choices(
                "type-text",
                [(true, "The window you are in".into()), (false, "The clipboard".into())],
                &types,
                theme::cream(),
                cx,
                |app, to, cx| app.edit_words(cx, |s| s.type_text = to),
            )),
            types,
        ) });
    let elapsed = (words.dictation != Dictation::Off && words.last_at > 1_000_000_000)
        .then(|| SystemTime::now().duration_since(UNIX_EPOCH).ok().map(|now| now.as_secs().saturating_sub(words.last_at)))
        .flatten()
        .filter(|secs| *secs < 24 * 3600)
        .map(|secs| duration(secs as f64));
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
                .child(title(heading, 28.))
                .children(elapsed.map(|time| {
                    let id = format!("dictate-elapsed-{time}");
                    div()
                        .debug_selector(move || id)
                        .px_2()
                        .py(px(2.))
                        .rounded_md()
                        .bg(theme::well())
                        .text_size(px(16.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::text())
                        .child(time)
                })),
        )
        .child(note(story));
    let top = div().flex().flex_wrap().items_center().gap_x(px(20.)).gap_y(px(12.)).child(start);
    // A wide window has the room for the voice in the same line.
    let line = if width == Width::Large {
        let state = state.gap_2().flex_none().w(px(490.)).child(goes);
        div().flex().flex_col().gap_3().child(top.flex_nowrap().flex_grow_1().child(state).child(live(app, on, 92.).flex_1().min_w_0().self_stretch()))
            .children(audience(app, on, cx))
    } else {
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(top.child(state.flex_1().min_w(px(240.))).child(goes))
            .children(audience(app, on, cx))
            // In a low window the words need the height, and the strip over the page shows the level.
            .when(small || !low, |s| s.child(live(app, on, if small { 56. } else { 84. }).flex_grow_1()))
    };
    panel()
        .gap_4()
        .child(line.flex_none().flex_grow_1())
        .map(|s| {
            if app.muted() {
                s.child(muted_warning("Unmute the XDM-100 to dictate.", cx))
            } else if !app.connected || app.state.mic.is_none() {
                s.child(warning("no-mic", "The mic is not connected.".into()))
            } else { s }
        })
        .children(words.notice.clone().map(|notice| warning("notice", notice)))
}

/// Who hears what is dictated, right under the button that starts and stops it, and the way to keep it from them.
/// PipeWire tells who listens, but it cannot press an app's own mute button.
fn audience(app: &MicApp, on: bool, cx: &mut Context<MicApp>) -> Option<Div> {
    // Privacy and the hardware button apply to this microphone only. A call
    // on a webcam can still pick up the speaker, even with the XDM-100 unplugged.
    let other = app.other_mic_in_use();
    if !app.connected || (!other && (app.muted() || app.state.mic.is_none())) {
        return None;
    }
    let apps = app.hearing();
    let names = apps.join(" and ");
    let (id, glyph, colour, words) = if other {
        ("dictate-other-mic", "triangle-alert", theme::amber(), "Another mic is live. Apps may hear what you dictate.".to_owned())
    } else if app.private() {
        ("dictate-private", "unlink", theme::cream(), "Private. Apps hear no XDM-100 audio.".to_owned())
    } else if let Some(warning) = app.listener_warning() {
        ("dictate-checking", "triangle-alert", theme::amber(), format!("{warning}. Apps may hear what you dictate."))
    } else if apps.is_empty() {
        return None;
    } else if on {
        ("call-hears", "triangle-alert", theme::amber(), format!("{names} {} what you dictate", if apps.len() == 1 { "hears" } else { "hear" }))
    } else {
        ("call-hears", "triangle-alert", theme::amber(), format!("{names} will hear you"))
    };
    Some(div().flex().flex_none().items_center().gap_3().px_3().py_2().rounded_md()
        .bg(theme::mix(theme::well(), colour, 0.12)).border_1().border_color(colour.opacity(0.6))
        .child(icon(glyph, 20., colour).flex_none())
        .child(div().debug_selector(move || id.into()).min_w_0().font_weight(FontWeight::SEMIBOLD).text_color(colour).child(words))
        .when(app.state.mic.is_some(), |s| s.children(crate::aside_view::either("private-dictation", false, app, cx))))
}

/// The voice of the last seconds, in the colour of the page while it is written down.
fn live(app: &MicApp, on: bool, height: f32) -> Div {
    let levels = app.history.clone();
    let there = app.connected && !app.muted() && app.output.held > SILENT;
    let colour = if on { theme::paint(7) } else { theme::mix(theme::dim(), theme::panel(), 0.35) };
    // A single input, not a before-and-after comparison.
    let view = history::View { levels: |r| [r.input; 2], colour, on: false };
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
                .child(div().text_size(px(13.)).text_color(theme::dim()).child("Last 8 seconds")),
        )
        .child(
            div().relative().flex_none().flex_grow_1().debug_selector(|| "dictate-meter".into())
                .min_h(px(height))
                .rounded_md()
                .overflow_hidden()
                .bg(if on { theme::mix(theme::well(), colour, 0.16) } else { theme::well() })
                .child(picture.absolute().inset_0().size_full()),
        )
}

fn soft() -> gpui::Hsla {
    theme::mix(theme::ink(), theme::cream(), 0.3)
}

fn line() -> Div {
    div().flex_none().h(px(1.)).bg(theme::mix(theme::cream(), theme::ink(), 0.2))
}

/// The paper: the passage that was said last, or what to do for a page without words.
fn sheet(app: &MicApp, empty: bool, window: &Window, cx: &mut Context<MicApp>) -> Div {
    let words = &app.state.words;
    let width = Width::of(window);
    let on = words.dictation != Dictation::Off;
    let count = |text: &str| text.split_whitespace().count();
    let all = count(&words.last_words) + words.earlier.iter().map(|p| count(&p.text)).sum::<usize>();
    let saved = match all / TYPED {
        0 if all == 0 => None,
        // A minute is too coarse for a few sentences.
        0 | 1 => Some(format!("{all} words")),
        minutes => Some(format!("{all} words. Saved you about {minutes} minutes of typing.")),
    };
    let head = div()
        .flex()
        .flex_none()
        .flex_wrap()
        .items_center()
        .gap_x_3()
        .gap_y_1()
        .child(title(if empty { "How it works" } else { "What you said" }, 24.))
        .children(saved.map(|saved| div().debug_selector(|| "words-saved".into()).child(saved)))
        .child(div().flex_1())
        .when(!empty, |s| s.child(div().text_color(soft()).text_size(px(14.)).child("Kept in memory until you clear it or log out.")));
    let sheet = div().debug_selector(|| "dictate-sheet".into()).flex().flex_col().gap_3().p_5()
        .rounded_lg().bg(theme::cream()).text_color(theme::ink());
    if empty {
        let low = header::low(window);
        let scale = if low || width == Width::Small || header::tight(window) { 0.75 } else if width == Width::Middle { 0.9 } else { 1.0 };
        return sheet.child(head).child(line()).child(steps(types(app), low, scale));
    }
    // The words still change while it listens, so nothing is cleared then.
    let clear = (!on).then(|| {
        button("clear-words", Some("trash-2"), "Clear all", Look::Ink, cx, |app, _, cx| {
            app.mending = None;
            app.dictation = Session::default();
            app.send(Request::ClearWords);
            cx.notify();
        })
        .tooltip(tip("Forget these passages. Text already typed or pasted elsewhere stays."))
    });
    let head = head.children(clear);
    let tools = div().flex().child(
            copy_button(app, "copy-passages", "Copy all", Look::Ink, cx, |app| joined(&app.state.words))
                .tooltip(tip("Copy all the passages in the order you spoke them.")),
        );
    let size = match width {
        Width::Large if header::huge(window) => 40.,
        Width::Large if page::tall(window) => 32.,
        Width::Middle if page::tall(window) => 28.,
        Width::Small => 21.,
        _ if few(app) && !header::low(window) => 30.,
        _ => 24.,
    };
    let size = if few(app) && page::tall(window) && width != Width::Small { size * 1.2 } else { size };
    let place = if width == Width::Large { Place::Beside } else { Place::Above };
    let said = newest(words).map(|(i, said)| passage(app, i, &said, size, place, window, cx));
    sheet.child(head).child(tools).children(said)
}

/// Where a passage stands.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    /// On the paper, with its time and buttons over it.
    Above,
    /// On a wide paper, with them at its right.
    Beside,
    /// On the dark panel.
    Dark,
}

impl Place {
    fn soft(self) -> Hsla {
        if self == Self::Dark { theme::dim() } else { soft() }
    }

    fn look(self, chosen: bool) -> Look {
        match (self, chosen) {
            (Self::Dark, false) => Look::Quiet,
            (Self::Dark, true) => Look::Lit(theme::cream()),
            (_, false) => Look::Ink,
            (_, true) => Look::InkChosen,
        }
    }
}

/// The words of a passage that are being put right.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mending {
    /// When the passage started.
    pub at: u64,
    /// The first and the last of the words, counted from 0.
    pub words: Option<(usize, usize)>,
    /// What they should be.
    pub to: String,
}

/// Where each word of a text is.
fn places(text: &str) -> Vec<Range<usize>> {
    let start = text.as_ptr() as usize;
    text.split_whitespace().map(|w| (w.as_ptr() as usize - start, w.len())).map(|(at, len)| at..at + len).collect()
}

/// These words of a text, without the marks around them.
fn span(text: &str, (first, last): (usize, usize)) -> Option<Range<usize>> {
    let places = places(text);
    let (from, to) = (places.get(first)?.start, places.get(last)?.end);
    let mark = |c: char| !c.is_alphanumeric();
    let core = text[from..to].trim_start_matches(mark);
    let from = to - core.len();
    let core = core.trim_end_matches(mark);
    // Only marks: then they are the word.
    if core.is_empty() { Some(places[first].start..to) } else { Some(from..from + core.len()) }
}

/// The text with other words in that place. Without words the space before them goes too.
fn mended(text: &str, place: Range<usize>, to: &str) -> String {
    let before = &text[..place.start];
    let before = if to.is_empty() { before.trim_end_matches(' ') } else { before };
    format!("{before}{to}{}", &text[place.end..])
}

/// Whether the list of names would write it like this by itself the next time. It knows words by their letters alone.
fn is_spelling(from: &str, to: &str) -> bool {
    from != to && !letters(to).is_empty() && letters(from) == letters(to)
}

impl MicApp {
    fn dictated(&self, at: u64) -> Option<&str> {
        let words = &self.state.words;
        if words.last_at == at && !words.last_words.trim().is_empty() {
            return Some(words.last_words.trim());
        }
        words.earlier.iter().find(|p| p.at == at).map(|p| p.text.trim())
    }

    /// A click on a word: it is the one to put right, or with the one beside it.
    fn pick_word(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mending) = &self.mending else { return };
        let at = mending.at;
        let words = match mending.words {
            Some((first, last)) if i + 1 == first => (i, last),
            Some((first, last)) if i == last + 1 => (first, i),
            _ => (i, i),
        };
        let Some(to) = self.dictated(at).and_then(|text| Some(text[span(text, words)?].to_owned())) else { return };
        self.mending = Some(Mending { at, words: Some(words), to });
        self.type_over(InputField::Mend, window, cx);
    }

    /// Puts the chosen words right, and with `always` keeps that spelling for what is said from now on.
    pub(crate) fn mend(&mut self, always: bool, cx: &mut Context<Self>) {
        let Some(mending) = self.mending.take() else { return };
        self.active_input = None;
        let to = mending.to.trim();
        let Some(text) = self.dictated(mending.at).map(str::to_owned) else { return };
        let Some(place) = mending.words.and_then(|words| span(&text, words)) else { return };
        if always {
            self.edit_words(cx, |s| {
                s.vocabulary.retain(|old| !old.eq_ignore_ascii_case(to));
                s.vocabulary.push(to.to_owned());
            });
        }
        let text = self.dictation.fix(mending.at, &text, place, to);
        self.send(Request::SetPassage { at: mending.at, text });
        // There may be more to put right.
        self.mending = Some(Mending { at: mending.at, ..Mending::default() });
        cx.notify();
    }
}

/// One passage: when, how long, what can be done with it, and all of its words. `i` is its place among the earlier ones.
fn passage(app: &MicApp, i: Option<usize>, said: &Passage, size: f32, place: Place, window: &Window, cx: &mut Context<MicApp>) -> Div {
    let live = i.is_none() && app.state.words.dictation != Dictation::Off;
    let at = said.at;
    let text = said.text.trim().to_owned();
    let count = text.split_whitespace().count();
    let marks = app.dictation.marks(at, &text);
    let mending = app.mending.as_ref().filter(|m| m.at == at && !live);
    let id = |what: &str| i.map_or(format!("{what}-last"), |i| format!("{what}-{i}"));
    let row = i.map_or("passage-now".to_owned(), |i| format!("passage-{i}"));
    let copy = i.map_or("copy-last".to_owned(), |i| format!("copy-earlier-{i}"));
    let copied = app.copied.as_deref() == Some(copy.as_str());
    let time = div()
        .flex()
        .flex_none()
        .flex_wrap()
        .items_baseline()
        .gap_2()
        .child(title(if live { "Now".to_owned() } else if same_minute(app, at) { when::clock_seconds(at) } else { when::clock(at) }, 20.))
        .when(count > 0, |s| s.child(div().text_size(px(13.5)).text_color(place.soft()).child(format!("{count} {}", if count == 1 { "word" } else { "words" }))))
        .when(!marks.is_empty(), |s| s.child(div().text_size(px(13.5)).font_weight(FontWeight::SEMIBOLD).child("Edited")));
    let (copy_id, copy_text) = (copy.clone(), text.clone());
    let tools = div()
        .flex()
        .flex_none()
        .items_start()
        .gap(px(6.))
        .when(count > 0, |s| {
            s.child(button(copy, Some(if copied { "check" } else { "copy" }), if copied { "Copied" } else { "Copy" }, place.look(false), cx, move |app, _, cx| {
                app.copy(copy_id.clone(), copy_text.clone(), cx)
            }))
        })
        .when(!live, |s| {
            let fixing = mending.is_some();
            s.child(
                button(id("fix"), Some(if fixing { "check" } else { "pencil" }), if fixing { "Done" } else { "Fix" }, place.look(fixing), cx, move |app, _, cx| {
                    app.mending = (!fixing).then(|| Mending { at, ..Mending::default() });
                    cx.notify();
                })
                .tooltip(tip(if fixing { "Leave the words as they are now" } else { "Put a word right that was misheard" })),
            )
            .child(
                button(id("forget"), Some("trash-2"), "", place.look(false), cx, move |app, _, _| {
                    app.mending.take_if(|m| m.at == at);
                    app.send(Request::SetPassage { at, text: String::new() })
                })
                .tooltip(tip("Forget this passage. What you already typed or pasted stays.")),
            )
        });
    let body = div().flex_1().min_w_0().text_size(px(size)).line_height(relative(1.45)).when(i.is_none(), |s| s.debug_selector(|| "last-words".into()));
    let body = match mending {
        Some(mending) => body.child(words_to_mend(app, &text, mending, place, window, cx)),
        None if text.is_empty() => body,
        None => {
            let highlight = HighlightStyle { background_color: Some(theme::paint(7).opacity(0.32)), ..Default::default() };
            let marked = StyledText::new(text).with_highlights(marks.iter().cloned().map(|r| (r, highlight)));
            body.child(marked)
        }
    };
    // Never wider than about 75 characters, a line that is easy to read.
    let body = body.max_w(px(size * 35.5)).when(live, |s| s.child(hearing_you(app, size)));
    let all = div()
        .debug_selector(move || row)
        .flex()
        .border_t_1()
        .border_color(if place == Place::Dark { theme::line() } else { theme::mix(theme::cream(), theme::ink(), 0.2) });
    if place == Place::Beside {
        let facts = div().flex().flex_none().flex_col().items_end().gap_3().w(px(260.)).child(time).child(tools);
        return all.justify_between().gap(px(40.)).pt(px(14.)).child(body).child(facts);
    }
    all.flex_col()
        .gap_2()
        .py(px(14.))
        // The buttons stand beside the time, so that they are near the words however short these are.
        .child(div().flex().flex_wrap().items_center().gap_4().child(time).child(tools))
        .child(body.flex_none())
}

/// Another passage started in the same minute, so the time needs its seconds.
fn same_minute(app: &MicApp, at: u64) -> bool {
    let words = &app.state.words;
    let others = words.earlier.iter().map(|p| p.at).chain([words.last_at]);
    others.filter(|other| *other / 60 == at / 60).count() > 1
}

/// Where the next words go, and whether anything is heard now.
fn hearing_you(app: &MicApp, size: f32) -> Div {
    let colour = theme::mix(theme::paint(7), theme::ink(), 0.55);
    let speaks = app.output.level > -45.0;
    let words = match app.state.words.dictation {
        Dictation::Starting => "Getting ready. You can speak already",
        Dictation::Finishing => "Writing down your last words",
        _ if speaks => "Hearing you",
        _ => "Go ahead, I am listening",
    };
    div()
        .flex()
        .items_center()
        .gap_2()
        .h(px(size * 1.45))
        .child(div().flex_none().w(px(4.)).h(px(size * 1.15)).rounded_full().bg(if speaks { colour } else { colour.opacity(0.4) }))
        .child(div().debug_selector(|| "hearing-you".into()).text_size(px(size * 0.8)).font_weight(FontWeight::SEMIBOLD)
            .text_color(if speaks { colour } else { soft() }).child(words))
}

/// The words of a passage one by one, to click on the one that is wrong.
fn words_to_mend(app: &MicApp, text: &str, mending: &Mending, on: Place, window: &Window, cx: &mut Context<MicApp>) -> Div {
    let mut line = div().flex().flex_wrap().items_center().gap_x(px(2.)).gap_y(px(2.));
    let mut end = 0;
    let marks = app.dictation.marks(mending.at, text);
    for (i, place) in places(text).into_iter().enumerate() {
        if text[end..place.start].contains('\n') {
            line = line.child(div().w_full().h(px(if text[end..place.start].matches('\n').count() > 1 { 14. } else { 0. })));
        }
        end = place.end;
        let chosen = mending.words.is_some_and(|(first, last)| (first..=last).contains(&i));
        let fixed = marks.iter().any(|r| place.start < r.end && place.end > r.start);
        let selector = format!("word-{i}");
        line = line.child(
            div()
                .id(gpui::SharedString::from(selector.clone()))
                .debug_selector(move || selector)
                .role(Role::Button)
                .tab_index(0)
                .px(px(3.))
                .rounded_sm()
                .cursor_pointer()
                .when(fixed, |s| s.bg(theme::paint(7).opacity(0.32)))
                .map(|s| if chosen { s.bg(theme::paint(7)).text_color(theme::ink()) } else { s.hover(|s| s.bg(theme::paint(7).opacity(0.4))) })
                .focus_visible(|s| s.bg(theme::paint(7).opacity(0.4)))
                .on_click(cx.listener(move |app, _, window, cx| app.pick_word(i, window, cx)))
                .child(text[place].to_owned()),
        );
    }
    let bar = div().flex().flex_wrap().items_center().gap_2().pt_3().text_size(px(15.));
    let Some(words) = mending.words else {
        return div().child(line).child(bar.text_color(on.soft()).child("Click on a word that is wrong."));
    };
    let from = span(text, words).map(|place| &text[place]).unwrap_or_default();
    let bar = bar
        .child("Write it as")
        .child(app.text_field("mend", InputField::Mend, "Nothing", px(260.), window, cx).text_color(theme::text()))
        .child(button("mend-yes", Some("check"), "Change", on.look(true), cx, |app, _, cx| app.mend(false, cx)));
    let bar = if is_spelling(from, mending.to.trim()) {
        bar.child(
            button("mend-always", Some("plus"), "Change, and always write it so", on.look(false), cx, |app, _, cx| app.mend(true, cx))
                .tooltip(tip("Puts it on your list of names, for everything you say from now on.")),
        )
    } else {
        bar.child(div().text_color(on.soft()).child("Click the word beside it to take both."))
    };
    div().child(line).child(bar)
}

/// What to do, for a page without words.
fn steps(types: bool, brief: bool, scale: f32) -> Div {
    let large = scale.max(0.9);
    let step = |n: &'static str, name: &'static str, story: &'static str| {
        div()
            .flex()
            .flex_1()
            .min_w(px(if brief { 180. } else { 280. * scale }))
            .when(brief, gpui::Styled::items_center)
            .gap_4()
            .child(title(n, if brief { 34. } else { 72. * scale }).flex_none().line_height(relative(0.9)).text_color(theme::mix(theme::paint(7), theme::ink(), 0.25)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .gap_1()
                    .min_w_0()
                    .child(title(name, 24. * large))
                    .when(!brief, |s| s.child(div().text_size(px(16. * large)).line_height(px(22. * large)).text_color(soft()).child(story))),
            )
    };
    let [second, third] = if types {
        [
            step("2", "Click where it goes", "Click in your message or document."),
            step("3", "Speak", "Pause to see the words. A minute of silence stops dictation."),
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
        .child(step("1", "Press Start", "Or use your shortcut if you set one."))
        .child(second)
        .child(third)
}

/// Something said, and what it becomes. The new lines are made by the code that writes a dictation down.
fn example(roomy: bool, scale: f32) -> Div {
    const SAID: &str = "Hi Sam, new paragraph the new scanner build is ready for you to try. New line call me if \
        anything looks wrong. New paragraph thanks, Alex";
    let phrase = if roomy { SAID } else { "Hi Sam, new paragraph the build is ready. New line thanks, Alex" };
    let written = spoken_lines(phrase);
    let side = |name: &'static str| {
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(260.))
            .gap_2()
            .child(div().font_weight(FontWeight::SEMIBOLD).text_color(theme::dim()).text_size(px((15. * scale).max(13.))).child(name))
    };
    let words = |text: String| div().text_size(px(if roomy { 21. * scale } else { 16. })).line_height(relative(1.45)).child(text);
    // The commands stand out in what is said.
    let mut said = div().flex().flex_wrap().gap_x(px(6. * scale)).text_size(px(if roomy { 21. * scale } else { 16. })).line_height(relative(1.45));
    let all: Vec<&str> = phrase.split_whitespace().collect();
    let mut i = 0;
    while i < all.len() {
        let command = all[i].eq_ignore_ascii_case("new") && all.get(i + 1).is_some_and(|w| ["line", "paragraph"].contains(w));
        said = said.child(if command {
            i += 1;
            div().px(px(7.)).rounded_md().bg(theme::paint(7)).text_color(theme::ink()).child(format!("{} {}", all[i - 1].to_lowercase(), all[i]))
        } else {
            div().child(all[i])
        });
        i += 1;
    }
    div()
        .flex()
        .flex_wrap()
        .max_w(px(1000.))
        .debug_selector(|| "dictate-example".into())
        .gap(px(24.))
        .child(side("You say").child(said))
        .child(
            side("It writes").child(
                words(written)
                    .p(px(18. * scale))
                    .rounded_md()
                    .bg(theme::cream())
                    .text_color(theme::ink()),
            ),
        )
}

/// What can be said for the shape of the text, beside the passages once these take the place of the example.
fn commands() -> Div {
    panel().child(title("Say it while you dictate", 22.)).child(sayings(false))
}

/// `across` has them beside each other.
fn sayings(across: bool) -> Div {
    let say = |words: &'static str, does: &'static str| {
        let chip = div().flex_none().w(px(128.)).px_2().py(px(2.)).rounded_sm().bg(theme::well()).font_weight(FontWeight::SEMIBOLD).child(words);
        div()
            .flex()
            .items_center()
            .gap_3()
            .child(chip)
            .child(div().flex_1().min_w_0().text_color(theme::dim()).child(does))
    };
    let both = div().flex().map(|s| if across { s.gap(px(32.)) } else { s.flex_col().gap_3() })
        .child(say("new line", "Goes to the next line"))
        .child(say("new paragraph", "Leaves an empty line"));
    div().flex().flex_none().flex_col().gap_3().child(both)
        .child(note("Punctuation and capitals are automatic in 25 languages. To take something back, press Fix or the bin beside it.").max_w_full())
}

/// A card of the side. It is open until something was dictated, and then a row that opens with a click.
fn card(app: &MicApp, id: &'static str, name: &'static str, count: usize, used: bool, cx: &mut Context<MicApp>) -> (Div, bool) {
    let open = !used || app.opened.borrow().contains(id);
    let head = div().id(id).debug_selector(move || id.into()).flex().items_center().gap_2()
        .child(title(name, if used { 19. } else { 22. }).flex_none())
        .when(count > 0, |s| s.child(note(count.to_string())))
        .child(div().flex_1())
        .when(used, |s| {
            s.role(Role::Button).aria_label(name).tab_index(0).cursor_pointer().rounded_sm()
                .hover(|s| s.text_color(theme::cream()))
                .focus_visible(|s| s.bg(theme::raised()))
                .on_click(cx.listener(move |app, _, _, cx| {
                    let mut opened = app.opened.borrow_mut();
                    if !opened.remove(id) {
                        opened.insert(id.to_owned());
                    }
                    cx.notify();
                }))
                .child(icon(if open { "chevron-up" } else { "chevron-down" }, 18., theme::dim()))
        });
    (panel().child(head), open)
}

/// `shown` has room for examples, and `used` folds it.
fn vocabulary(app: &MicApp, shown: bool, used: bool, window: &Window, cx: &mut Context<MicApp>) -> Div {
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
    let (card, open) = card(app, "names", "Names, written your way", terms.len(), used, cx);
    if !open {
        return card;
    }
    card
        .child(note("Add people, products and places the way they must be written."))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(app.text_field("term", InputField::Term, "Name or term", px(230.), window, cx))
                .child(button("add-term", Some("plus"), "Add", Look::Quiet, cx, |app, _, cx| app.accept(InputField::Term, cx))),
        )
        .child(chips)
        // Once there are some, they show it themselves.
        .when(terms.is_empty() && shown, |s| {
            let turns = |heard: &'static str, written: &'static str| {
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(div().w(px(110.)).text_color(theme::dim()).child(heard))
                    .child(div().text_color(theme::dim()).child("→"))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(written))
            };
            s.child(div().text_size(px(13.)).text_color(theme::dim()).child("For example"))
                .child(turns("pipe wire", "PipeWire")).child(turns("git hub", "GitHub"))
        })
}

fn shortcut(app: &MicApp, width: Width, used: bool, cx: &mut Context<MicApp>) -> Div {
    // Hyprland reads its settings from a Lua file where there is one.
    static BIND: LazyLock<Option<(&str, &str)>> = LazyLock::new(|| {
        std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE")?;
        let folder = std::env::home_dir()?.join(".config/hypr");
        Some(if folder.join("hyprland.lua").exists() { ("hyprland.lua", HYPRLAND_LUA) } else { ("hyprland.conf", HYPRLAND) })
    });
    let line = |shown: &'static str, copy: Stateful<Div>| {
        div()
            .flex()
            .items_center()
            .gap_2()
            .pl_3()
            .rounded_md()
            .bg(theme::well())
            .child(div().flex_1().min_w_0().py(px(6.)).font_family("monospace").text_size(px(11.5)).child(shown))
            .child(copy.tooltip(tip("Copy")))
    };
    let (card, open) = card(app, "shortcut", "Start without leaving your window", 0, used, cx);
    if !open {
        return card;
    }
    let page = card
        .debug_selector(|| "dictate-shortcut".into())
        .gap_2()
        .child(note("Give this command a key in your desktop's shortcut settings. It starts and stops dictation where you type."))
        .child(line(COMMAND, copy_button(app, "copy-command", "", Look::Quiet, cx, |_| COMMAND.into())));
    match *BIND {
        Some((file, text)) => {
            let shown = if text == HYPRLAND_LUA && width != Width::Large { HYPRLAND_LUA_SPLIT } else { text };
            page
                .child(note(format!("Or add this line to {file}, for Super and D.")))
                .child(line(shown, copy_button(app, "copy-hyprland", "", Look::Quiet, cx, move |_| text.into())))
        }
        None => page,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_are_put_right_and_the_marks_around_them_stay() {
        let text = "Ask Bred about \"mobile nav\".\n\nThanks, Alex";
        let fix = |words, to: &str| mended(text, span(text, words).unwrap(), to);
        assert_eq!(fix((1, 1), "Brad"), "Ask Brad about \"mobile nav\".\n\nThanks, Alex");
        assert_eq!(fix((3, 4), "MobileNAV"), "Ask Bred about \"MobileNAV\".\n\nThanks, Alex");
        assert_eq!(fix((5, 5), "Bye"), "Ask Bred about \"mobile nav\".\n\nBye, Alex");
        assert_eq!(fix((1, 1), ""), "Ask about \"mobile nav\".\n\nThanks, Alex");
        assert!(span(text, (4, 9)).is_none(), "the passage got shorter");
        assert_eq!(&"a ... b"[span("a ... b", (1, 1)).unwrap()], "...");
    }

    #[test]
    fn only_a_spelling_is_offered_as_a_name() {
        assert!(is_spelling("mobile nav", "MobileNAV"));
        assert!(!is_spelling("Bred", "Brad"), "the list knows words by their letters");
        assert!(!is_spelling("Brad", "Brad"));
    }
}
