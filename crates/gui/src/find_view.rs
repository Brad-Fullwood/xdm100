//! Ctrl+K: type a few letters, press Enter, and it is done, from any page.
use crate::{
    bar::Scrolls,
    app::{Confirm, Find, GoTo, InputField, MicApp, Page, Tab, TabBack},
    controls::{duration, icon, note, tip},
    header, said_view,
    sound_view::{self, Step},
    theme, tune_view, when,
};
use gpui::{
    Context, Div, FocusHandle, FontWeight, Hsla, KeyDownEvent, MouseButton, Role, ScrollHandle, SharedString, Stateful,
    Task, Window, div, prelude::*, px,
};
use std::path::PathBuf;
use xdm100_core::{
    ipc::Request,
    mixer::Source,
    recording::RecordingEntry,
    said::{Found, Hit, Query, Sentence},
    transcript::clock,
    words::{Dictation, Model},
};

/// With an empty box: what fits now, and no more than can be taken in at a glance.
const FEW: usize = 13;
/// How high a row of one line is, and the edge around all of them.
const ROW: f32 = 40.0;
const EDGE: f32 = 6.0;
/// The name over a part of the list, and the keys under it. A low window has neither.
const PART: f32 = 28.0;
const KEYS: f32 = 34.0;
/// The sounds among those.
const SOUNDS: usize = 6;
/// With fewer rows than this the pages follow.
const BARE: usize = 5;
/// Recordings are found by a word of their name, and the Library lists them all.
const RECORDINGS: usize = 12;
/// The newest ones that show before anything is typed.
const RECENT: usize = 3;

#[derive(Clone, Debug, PartialEq)]
enum Act {
    Mute(bool),
    Hear(bool),
    LevelCheck,
    DeskTest,
    Record(bool),
    Dictate(bool),
    Notes,
    Mark,
    SetUp,
    Compare,
    Sound(String),
    Page(Page),
    Step(Step),
    Recording(PathBuf),
    Said(PathBuf, Sentence),
}

impl Act {
    /// What fits the moment comes first, and what was said last. The four in the middle are told apart by how well
    /// they fit the words.
    fn group(&self) -> u8 {
        match self {
            // What only opens something comes before what changes the voice in a call that is going on.
            Self::Compare | Self::Page(_) => 1,
            Self::SetUp | Self::Step(_) => 2,
            Self::Sound(_) => 3,
            Self::Recording(_) => 4,
            Self::Said(..) => 5,
            _ => 0,
        }
    }
}

/// Whether the window has the height for more than the box and the rows.
fn high(window: &Window) -> bool {
    f32::from(window.viewport_size().height) >= 700.0
}

/// The highest the list gets. With the box over it and the keys under it that is 0.76 of the window, or 0.6 of a low one.
fn list_height(window: &Window) -> f32 {
    let tall = f32::from(window.viewport_size().height);
    if high(window) { tall * 0.76 - 56.0 - KEYS } else { tall * 0.6 - 56.0 }
}

/// How many rows are shown at once with an empty box, so that none is cut in half.
fn few(window: &Window) -> usize {
    let parts = if high(window) { 4.0 * PART } else { 0.0 };
    FEW.min(((list_height(window) - 2.0 * EDGE - parts) / ROW) as usize)
}

struct Row {
    act: Act,
    glyph: &'static str,
    colour: Hsla,
    /// Said before the name, and quieter: "Open", "Use the sound".
    lead: &'static str,
    name: String,
    detail: String,
    kind: &'static str,
    key: String,
    /// Other words it answers to.
    also: &'static str,
    /// Shown in place of the name.
    hit: Option<Hit>,
    /// The name of the part of the list that starts with this row.
    part: Option<&'static str>,
}

impl Row {
    fn new(act: Act, glyph: &'static str, name: impl Into<String>, kind: &'static str, also: &'static str) -> Self {
        let (name, colour) = (name.into(), theme::text());
        Self { act, glyph, colour, lead: "", name, detail: String::new(), kind, key: String::new(), also, hit: None, part: None }
    }

    fn lead(self, lead: &'static str) -> Self {
        Self { lead, ..self }
    }

    fn detail(self, detail: impl Into<String>) -> Self {
        Self { detail: detail.into(), ..self }
    }
}

fn split(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase).collect()
}

/// Every typed word must begin a word of the name or of the other words. Then: whether the name alone has them all.
fn fits(typed: &str, name: &str, also: &str) -> Option<bool> {
    let (name, also) = (split(name), split(also));
    let typed = split(typed);
    let within = |words: &[String], start: &String| words.iter().any(|word| word.starts_with(start));
    if typed.iter().all(|start| within(&name, start)) {
        return Some(true);
    }
    typed.iter().all(|start| within(&name, start) || within(&also, start)).then_some(false)
}

/// The panel while it is open.
pub struct Finder {
    typed: String,
    few: usize,
    /// `None` is the first row.
    chosen: Option<Act>,
    asked: Option<Query>,
    found: Option<Found>,
    pause: Option<Task<()>>,
    list: ScrollHandle,
    /// Where typing goes on when it is closed without doing anything.
    before: (Option<InputField>, Option<FocusHandle>),
}

impl Finder {
    /// Nothing typed and no row chosen: no row is lit, and Enter does nothing.
    fn unarmed(&self) -> bool {
        self.chosen.is_none() && split(&self.typed).is_empty()
    }
}

impl MicApp {
    /// Ctrl+K, and again.
    pub(crate) fn flip_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.find.is_some() {
            return self.leave_find(window, cx);
        }
        self.menu = None;
        self.find = Some(Finder {
            typed: String::new(),
            few: few(window),
            chosen: None,
            asked: None,
            found: None,
            pause: None,
            list: ScrollHandle::new(),
            before: (self.active_input, window.focused(cx)),
        });
        self.type_into(InputField::Find, window, cx);
    }

    /// Close it as if it had never been there.
    fn leave_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(find) = self.find.take() else { return };
        self.active_input = find.before.0;
        window.focus(find.before.1.as_ref().unwrap_or(&self.ground), cx);
        cx.notify();
    }

    pub(crate) fn find_typed(&self) -> String {
        self.find.as_ref().map(|find| find.typed.clone()).unwrap_or_default()
    }

    pub(crate) fn find_type(&mut self, typed: String, cx: &mut Context<Self>) {
        let Some(find) = &mut self.find else { return };
        // Sentences for fewer letters hold those for more, so they can stay until the answer is there.
        if !find.asked.as_ref().is_some_and(|old| typed.trim().starts_with(&old.words)) {
            (find.asked, find.found) = (None, None);
        }
        (find.typed, find.chosen, find.pause) = (typed, None, None);
        find.list.scroll_to_item(0);
        if said_view::enough(&find.typed) {
            find.pause = Some(cx.spawn(async |this, cx| {
                cx.background_executor().timer(said_view::PAUSE).await;
                let _ = this.update(cx, |app, _| app.find_said());
            }));
        }
    }

    /// Do not keep a removed recording's sentences or action selected while a new search runs.
    pub(crate) fn find_library_changed(&mut self) {
        let Some(find) = &mut self.find else { return };
        let changed = find.asked.as_ref().is_none_or(|asked| {
            asked.within.iter().ne(self.recordings.iter().map(|r| &r.dir))
        });
        if changed {
            (find.asked, find.found, find.chosen) = (None, None, None);
            if said_view::enough(&find.typed) {
                find.pause = None;
                self.find_said();
            }
        }
    }

    fn find_said(&mut self) {
        let within: Vec<_> = self.recordings.iter().map(|entry| entry.dir.clone()).collect();
        let Some(find) = self.find.as_mut().filter(|_| !within.is_empty()) else { return };
        let query = Query { words: find.typed.trim().to_owned(), within };
        find.asked = Some(query.clone());
        self.send(Request::FindSaid(query));
    }

    /// The Library asks too, so this may be its answer.
    pub(crate) fn find_hears(&mut self, found: &Found) {
        if let Some(find) = self.find.as_mut().filter(|find| find.asked.as_ref() == Some(&found.query)) {
            find.found = Some(found.clone());
        }
    }

    fn find_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event.keystroke.key.as_str() {
            "escape" => self.leave_find(window, cx),
            "up" => self.find_move(-1, cx),
            "down" => self.find_move(1, cx),
            // With nothing typed and nothing chosen Enter does nothing: the first row mutes the mic or stops a
            // recording, and Ctrl+K and Enter are easy to press by mistake in a call.
            "enter" if self.find.as_ref().is_some_and(Finder::unarmed) => {}
            "enter" if !event.is_held => {
                if let Some((rows, at)) = self.find_rows()
                    && let Some(row) = rows.into_iter().nth(at)
                {
                    self.act(row.act, window, cx);
                }
            }
            "enter" => {}
            _ => return,
        }
        cx.stop_propagation();
    }

    fn find_move(&mut self, by: isize, cx: &mut Context<Self>) {
        let Some((mut rows, at)) = self.find_rows().filter(|(rows, _)| !rows.is_empty()) else { return };
        // The first press of an arrow chooses the first row, or the last.
        let from = if self.find.as_ref().is_some_and(Finder::unarmed) { if by > 0 { -1 } else { 0 } } else { at as isize };
        let to = (from + by).rem_euclid(rows.len() as isize) as usize;
        if let Some(find) = &mut self.find {
            find.chosen = Some(rows.swap_remove(to).act);
            find.list.scroll_to_item(to);
        }
        cx.notify();
    }

    /// What is listed now, and the place of the choice in it.
    fn find_rows(&self) -> Option<(Vec<Row>, usize)> {
        let find = self.find.as_ref()?;
        let rows = if split(&find.typed).is_empty() { at_once(self, find.few) } else { fitting(self, find) };
        // By what it does and not by its place: a call that starts puts rows above it.
        let at = find.chosen.as_ref().and_then(|act| rows.iter().position(|row| row.act == *act));
        Some((rows, at.unwrap_or_default()))
    }

    fn act(&mut self, act: Act, window: &mut Window, cx: &mut Context<Self>) {
        self.find = None;
        self.active_input = None;
        window.focus(&self.ground, cx);
        match act {
            Act::Mute(on) => self.send(Request::Mute(on)),
            Act::Record(true) => self.start_recording(self.tracks, None),
            Act::Record(false) => _ = self.stop_recording(),
            Act::Hear(on) => {
                self.open_sound(cx);
                self.send(Request::MicCheck(on));
            }
            Act::LevelCheck => self.open_level_check(cx),
            Act::DeskTest => self.open_desk_test(cx),
            Act::SetUp => {
                self.open_sound(cx);
                tune_view::start(self, window, cx);
            }
            Act::Compare => {
                self.open_sound(cx);
                self.open_compare(cx);
            }
            Act::Dictate(on) => {
                self.open_page(Page::Dictation, cx);
                self.send(Request::Dictate(on));
            }
            // The page of the call shows that it runs, and how many marks there are.
            Act::Notes | Act::Mark => {
                self.send(if act == Act::Mark { Request::CallMark } else { Request::CallNotes(true) });
                self.open_page(Page::Calls, cx);
                self.choose_call(None, cx);
            }
            Act::Sound(name) => self.use_sound(&name, cx),
            Act::Page(Page::Mic) => {
                self.close_compare(cx);
                self.open_page(Page::Mic, cx);
            }
            Act::Page(page) => self.open_page(page, cx),
            Act::Step(step) => {
                self.open_sound(cx);
                self.step = step;
            }
            Act::Recording(dir) => {
                self.select_recording(Some(dir), cx);
                if self.lab.live {
                    self.go_live(false, cx);
                }
                self.open_page(Page::Recordings, cx);
                if header::narrow(window) {
                    self.finding.text.scroll_to(window, cx);
                }
            }
            Act::Said(dir, sentence) => self.open_said(dir, &sentence, window, cx),
        }
        cx.notify();
    }

    /// The Sound page with the steps of the XDM-100 on it.
    pub(crate) fn open_sound(&mut self, cx: &mut Context<Self>) {
        self.close_compare(cx);
        self.sound_of = Source::Xdm100;
        self.open_page(Page::Mic, cx);
    }
}

/// What can be done with the mic and the call now. First what runs or belongs to a call, then what could be started.
fn deeds(app: &MicApp) -> [Vec<Row>; 2] {
    let (mut first, mut later) = (vec![], vec![]);
    let state = &app.state;
    let there = app.connected && state.mic.is_some();
    let heard = there && !app.muted();
    if there {
        let row = if app.muted() {
            Row::new(Act::Mute(false), "mic", "Unmute", "Mic", "mute microphone live talk").detail("Unmute the XDM-100")
        } else {
            Row::new(Act::Mute(true), "mic-off", "Mute", "Mic", "microphone silent quiet").detail("Mute the XDM-100 only")
        };
        first.push(Row { key: "Ctrl+M".into(), ..row });
    }
    if state.check.is_some() {
        first.push(Row::new(Act::Hear(false), "square", "Stop hearing yourself", "Mic", "end mic check"));
    } else if heard && state.tune.is_none() {
        later.push(
            Row::new(Act::Hear(true), "headphones", "Hear yourself back", "Mic", "mic check listen test play")
                .detail("Say something, and it plays it to you"),
        );
    }
    if app.call.is_none() && app.connected {
        later.push(
            Row::new(Act::LevelCheck, "audio-lines", "Check my level", "Calls", "before meeting test room noise soundcheck preflight")
                .detail("Check the room and your voice in 8 seconds, without recording"),
        );
        later.push(
            Row::new(Act::DeskTest, "monitor", "Desk test", "Calls", "keyboard typing speakers noise boom position placement")
                .detail("Compare your voice with typing or speaker sound at two mic positions"),
        );
    }
    match state.words.dictation {
        Dictation::Starting | Dictation::Listening => {
            first.push(Row::new(Act::Dictate(false), "square", "Stop dictation", "Dictate", "typing speech words"));
        }
        Dictation::Off if state.words.model == Model::Ready => later.push(
            Row::new(Act::Dictate(true), "keyboard", "Start dictation", "Dictate", "typing speech words write text")
                .detail("Talk instead of typing"),
        ),
        _ => {}
    }
    if app.connected {
        if state.recorder.recording {
            first.push(Row { colour: theme::red(), ..Row::new(Act::Record(false), "square", "Stop recording", "Recording", "end save") });
        } else {
            later.insert(
                0,
                Row { colour: theme::red(), ..Row::new(Act::Record(true), "circle", "Start recording", "Recording", "record new") },
            );
        }
    }
    match &app.call {
        Some(call) if !call.notes => first.push(
            Row::new(Act::Notes, "file-text", "Take notes of this call", "Call", "record transcript minutes")
                .detail("Keeps everyone's voice, so tell them first"),
        ),
        Some(_) if app.confirm != Some(Confirm::DropNotes) => {
            first.push(Row::new(Act::Mark, "flag", "Mark this moment", "Call", "bookmark note remember"));
        }
        _ => {}
    }
    [first, later]
}

fn sounds(app: &MicApp, all: bool) -> Vec<Row> {
    // The page does not let the sound be changed then either.
    if sound_view::setting_up(app) || app.state.compare.recording.is_some() {
        return vec![];
    }
    let (now, changed) = app.sound_name();
    let mut rows: Vec<Row> = vec![];
    for name in app.sound_names() {
        let act = Act::Sound(name.clone());
        // A sound of your own can have the name of a built-in one, and is the one that is used.
        if rows.iter().any(|row| row.act == act) || (!all && name == now) {
            continue;
        }
        let detail = match (name == now, changed) {
            (true, true) => "As it was saved, without your changes".into(),
            (true, false) => "In use now".into(),
            _ => sound_view::purpose(app, &name),
        };
        let also = if name.starts_with("RØDE") { "rode preset voice" } else { "preset voice" };
        rows.push(Row::new(act, "audio-waveform", name, "Sound", also).lead("Use").detail(detail));
    }
    rows
}

fn pages(app: &MicApp) -> Vec<Row> {
    let pages = [
        (Page::Mic, "mic", "Sound", "How you sound, step by step", "voice chain mic"),
        (Page::Calls, "phone", "Calls", "This call and the past ones", "teams zoom meeting history"),
        (Page::Recordings, "audio-lines", "Library", "All recordings, to hear and to read", "recordings transcripts"),
        (Page::Dictation, "keyboard", "Dictate", "Talk instead of typing", "dictation speech words names"),
        (Page::Mixer, "sliders-vertical", "Mixer", "Music, calls and who hears what", "volume headphones channels"),
        (Page::Pads, "layout-grid", "Pads", "Sounds and effects on a button", "jingles smart"),
        (Page::Voice, "audio-waveform", "Voice", "See your voice in a recording", "study lab spectrum"),
        (Page::Firmware, "settings", "Settings", "The mic and its software", "firmware version"),
    ];
    let open = |page| app.page == page && !(page == Page::Mic && app.comparing.is_some());
    let row = |(page, glyph, name, detail, also)| {
        // Only the first six places have a key.
        let place = (0..6).find(|i| header::page_at(app, *i) == Some(page));
        let key = place.map(|i| format!("Ctrl+{}", i + 1)).unwrap_or_default();
        Row { key, ..Row::new(Act::Page(page), glyph, name, "Page", also).lead("Open").detail(detail) }
    };
    pages.into_iter().filter(|(page, ..)| !open(*page)).map(row).collect()
}

fn steps(app: &MicApp) -> Vec<Row> {
    let mut rows: Vec<Row> = Step::ALL
        .into_iter()
        .map(|step| {
            let (detail, also) = match step {
                Step::Gate => ("Silence between your words", "noise background"),
                Step::Compressor => ("Quiet and loud words closer together", "level volume"),
                Step::Exciter => ("Crisper words", "crisp treble bright aural"),
                Step::BigBottom => ("A warmer, deeper voice", "bass low"),
                Step::Clean => ("Takes fans and hiss away", "denoise noise clean background hiss"),
                Step::Deess => ("Softer S sounds", "deesser sharp sibilance"),
                Step::Equaliser => ("Tone, from bass to treble", "eq equalizer bass treble"),
                Step::Steady => ("One loudness, near or far", "level volume loudness"),
                Step::Effects => ("Robot, echo and other fun", "pedals reverb voice"),
                Step::Out => ("Who hears you, and what they get", "programs listeners output"),
            };
            let row = Row::new(Act::Step(step), "sliders-vertical", step.name(), "Step", also);
            Row { colour: step.colour(), ..row.lead("Open").detail(detail) }
        })
        .collect();
    if app.connected && app.state.mic.is_some() && !app.muted() && app.state.tune.is_none() {
        if app.state.check.is_none() {
            let row = Row::new(Act::SetUp, "wand", "Set up my voice", "Sound", "tune automatic gain wizard");
            rows.push(row.detail("Read a few lines, and it sets the rest"));
        }
        if app.comparing.is_none() {
            let row = Row::new(Act::Compare, "repeat", "Compare sounds", "Sound", "a b test difference");
            rows.push(row.detail("Talk once, hear them all"));
        }
    }
    rows
}

fn open_recording(app: &MicApp, entry: &RecordingEntry) -> Row {
    // Calls of one day differ by the minute only, so how long it is and how the talk begins tell them apart.
    let mut detail = format!("{}, {}", when::short_date(entry.created_unix), duration(entry.duration_secs));
    if let Some(words) = app.openings.get(&entry.dir) {
        detail = format!("{detail}: {words}");
    }
    Row::new(Act::Recording(entry.dir.clone()), "audio-lines", entry.name.clone(), "Recording", "").lead("Open").detail(detail)
}

/// With an empty box.
fn at_once(app: &MicApp, few: usize) -> Vec<Row> {
    let [first, later] = deeds(app);
    let recent: Vec<Row> = app.recordings.iter().take(RECENT).map(|entry| open_recording(app, entry)).collect();
    let mut sounds = sounds(app, false);
    // The deeds and the recordings are fewer, and all of them show.
    sounds.truncate(few.saturating_sub(first.len() + later.len() + recent.len()).clamp(2, SOUNDS));
    let (now, sounds, later) = (("Now", first), ("Change your sound", sounds), ("Start", later));
    let mut parts = if app.call.is_some() { vec![now, sounds, later] } else { vec![now, later, sounds] };
    parts.push(("Newest recordings", recent));
    if parts.iter().map(|(_, rows)| rows.len()).sum::<usize>() < BARE {
        parts.push(("Go to", pages(app)));
    }
    let mut all = vec![];
    for (part, mut rows) in parts {
        if let Some(row) = rows.first_mut() {
            row.part = Some(part);
        }
        all.extend(rows);
    }
    all.truncate(few);
    all
}

/// With words in the box.
fn fitting(app: &MicApp, find: &Finder) -> Vec<Row> {
    let [first, later] = deeds(app);
    let ours = first.into_iter().chain(later).chain(sounds(app, true)).chain(pages(app)).chain(steps(app));
    let mut rows: Vec<((u8, bool, u8), Row)> = ours
        .filter_map(|row| {
            let in_name = fits(&find.typed, &row.name, &format!("{} {} {}", row.lead, row.kind, row.also))?;
            let group = row.act.group();
            Some(((group.min(1), !in_name, group), row))
        })
        .collect();
    rows.sort_by_key(|(place, _)| *place);
    let mut rows: Vec<Row> = rows.into_iter().map(|(_, row)| row).collect();
    let named = |name: &str| fits(&find.typed, name, "open recording");
    let recordings = app.recordings.iter().filter(|entry| named(&entry.name).is_some()).take(RECORDINGS).map(|entry| open_recording(app, entry));
    // Before the sounds: Enter on a word that names both must open something, not change the voice in a call.
    let sounds = rows.iter().position(|row| matches!(row.act, Act::Sound(_))).unwrap_or(rows.len());
    rows.splice(sounds..sounds, recordings);
    for place in find.found.iter().flat_map(|found| &found.places) {
        // It may just have been deleted.
        let Some(entry) = app.recordings.iter().find(|entry| entry.dir == place.dir) else { continue };
        rows.extend(place.hits.iter().map(|hit| {
            let act = Act::Said(place.dir.clone(), hit.sentence.clone());
            let row = Row::new(act, "captions", hit.sentence.text.clone(), "Said", "");
            Row { hit: Some(hit.clone()), ..row }
                .detail(format!("{}, at {}", entry.name, clock(hit.sentence.start)))
        }));
    }
    rows
}

/// Keys go to what has the keyboard, and to nobody when that is not in the window: at the start, or after a button or a
/// field is gone. Ctrl+K must work then too, so the page takes the keyboard. Looked at after the picture is drawn, when a
/// field that was just opened is in it.
fn stay_reachable(app: &MicApp, window: &Window, cx: &mut Context<MicApp>) {
    let ground = app.ground.clone();
    window.defer(cx, move |window, cx| {
        if !window.is_action_available(&Find, cx) {
            window.focus(&ground, cx);
        }
    });
}

/// The dimmed page and the panel over it.
pub fn layer(app: &mut MicApp, window: &mut Window, cx: &mut Context<MicApp>) -> Option<Div> {
    stay_reachable(app, window, cx);
    if let Some(find) = &mut app.find {
        find.few = few(window);
    }
    let (rows, at) = app.find_rows()?;
    // A press beside the box must not take the keys away from it.
    if app.active_input != Some(InputField::Find) || !app.input_focus.is_focused(window) {
        app.type_into(InputField::Find, window, cx);
    }
    let tall = f32::from(window.viewport_size().height);
    let (small, high) = (header::narrow(window), high(window));
    let find = app.find.as_ref()?;
    let typed = !split(&find.typed).is_empty();
    let armed = !find.unarmed();
    let looks = said_view::enough(&find.typed) && find.found.is_none() && app.connected && !app.recordings.is_empty();
    let more = find.found.as_ref().is_some_and(|found| found.others > 0 || found.places.iter().any(|place| place.more > 0));
    let nothing = rows.is_empty().then_some(if looks { "Looking in what was said" } else { "Nothing fits. Try fewer letters, or another word." });
    // With an empty box only the first sounds show.
    let listed = rows.iter().filter(|row| matches!(row.act, Act::Sound(_))).count();
    let sounds_left = !typed && sounds(app, false).len() > listed;
    let quiet = |words: &'static str| note(words).flex_none().px_3().py(px(8.));
    let list = div()
        .id("find-list")
        .debug_selector(|| "find-list".into())
        .flex()
        .flex_col()
        .p(px(EDGE))
        .max_h(px(list_height(window)))
        .children(rows.into_iter().enumerate().map(|(i, row)| {
            // In one piece with the row under it, so that the list still scrolls to a row by its place.
            let part = row.part.filter(|_| high).map(|part| {
                let words = div().flex().flex_none().items_end().h(px(PART)).px_3().pb(px(3.)).child(part);
                words.debug_selector(move || format!("find-part-{part}")).text_size(px(13.)).text_color(theme::dim())
            });
            div().flex().flex_col().flex_none().w_full().children(part).child(line(i, row, armed && i == at, typed, cx))
        }))
        .children(nothing.map(|words| quiet(words).debug_selector(|| "find-nothing".into())))
        .when(more, |s| s.child(quiet("There is more. Type more words to see fewer.")))
        .scrolls_with("find-list", &find.list);
    let empty = find.typed.is_empty();
    let field = app
        .text_field("find-box", InputField::Find, "Find or do anything", px(0.), window, cx)
        .w_full()
        .h(px(40.))
        .px_0()
        .border_0()
        .bg(gpui::transparent_black())
        .text_size(px(19.));
    let panel = div()
        .id("find-panel")
        .debug_selector(|| "find-panel".into())
        .role(Role::Dialog)
        .aria_label("Find or do anything")
        .occlude()
        .flex()
        .flex_col()
        .w(px(640.))
        .max_w_full()
        .rounded_lg()
        .overflow_hidden()
        .bg(theme::panel())
        .border_1()
        .border_color(theme::line())
        .shadow_lg()
        .capture_key_down(cx.listener(|app, event: &KeyDownEvent, window, cx| app.find_key(event, window, cx)))
        // What the box has no use for, such as a letter when it is full, is not for the page behind it either.
        .on_key_down(|_, _, cx| cx.stop_propagation())
        .on_action(cx.listener(|app, _: &Tab, _, cx| app.find_move(1, cx)))
        .on_action(cx.listener(|app, _: &TabBack, _, cx| app.find_move(-1, cx)))
        .on_action(cx.listener(|app, _: &GoTo, window, cx| {
            app.leave_find(window, cx);
            cx.propagate();
        }))
        .on_mouse_down_out(cx.listener(|app, _, window, cx| app.leave_find(window, cx)))
        .child(
            div()
                .relative()
                .flex()
                .flex_none()
                .items_center()
                .gap_3()
                .h(px(55.))
                .px(px(18.))
                .border_b_1()
                .border_color(theme::line())
                .child(icon("search", 20., theme::amber()))
                .child(div().flex_1().min_w_0().child(field))
                // The field shows its own only while it does not have the keyboard.
                .when(empty, |s| {
                    let words = "Find a sound, page, recording, words said or an action";
                    s.child(div().debug_selector(|| "find-hint".into()).absolute().left(px(58.)).right(px(18.)).truncate().text_size(px(17.)).text_color(theme::dim()).child(words))
                }),
        )
        .child(list)
        .when(high, |s| s.child(keys(armed).when(sounds_left, |s| s.child(div().flex_1()).child("Type to find more sounds"))));
    Some(
        div()
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .justify_center()
            .items_start()
            .px(px(if small { 24. } else { 40. }))
            .pt(px((tall * 0.13).round()))
            .bg(theme::well().opacity(0.66))
            .child(panel),
    )
}

/// A key as it is printed on the keyboard.
fn cap(key: impl Into<SharedString>) -> Div {
    div()
        .flex_none()
        .px(px(6.))
        .rounded_sm()
        .border_1()
        .border_color(theme::dim().opacity(0.4))
        .text_size(px(12.5))
        .line_height(px(17.))
        .text_color(theme::dim())
        .child(key.into())
}

/// What the keys do, under the list.
fn keys(armed: bool) -> Div {
    let key = |keys: &'static [&'static str], does: &'static str| {
        div().flex().items_center().gap(px(5.)).children(keys.iter().map(|key| cap(*key))).child(does)
    };
    div()
        .debug_selector(|| "find-keys".into())
        .flex()
        .flex_none()
        .items_center()
        .gap(px(18.))
        .h(px(KEYS))
        .px(px(18.))
        .border_t_1()
        .border_color(theme::line())
        .text_size(px(13.))
        .text_color(theme::dim())
        .child(key(&["\u{2191}", "\u{2193}"], "move"))
        // Nothing is chosen in a box that just opened, and there Enter does nothing.
        .when(armed, |s| s.child(key(&["Enter"], "choose")))
        .child(key(&["Esc"], "close"))
}

fn line(i: usize, row: Row, on: bool, typed: bool, cx: &mut Context<MicApp>) -> Stateful<Div> {
    let Row { act, glyph, colour, lead, name, detail, kind, key, hit, .. } = row;
    let (hovered, pressed) = (act.clone(), act.clone());
    let quiet = |words: String| div().text_size(px(13.5)).line_height(px(18.)).text_color(theme::dim()).child(words);
    let body = if let Some(hit) = &hit {
        div()
            .child(div().line_clamp(2).text_ellipsis().line_height(px(20.)).child(said_view::words(hit)))
            .child(quiet(detail).truncate())
    } else {
        div()
            .flex()
            .items_center()
            .gap_3()
            .child(
                div()
                    .flex()
                    .min_w_0()
                    .gap(px(5.))
                    .when(!lead.is_empty(), |s| s.child(div().flex_none().text_color(theme::dim()).child(lead)))
                    .child(div().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).child(name.clone())),
            )
            // It gets what the name leaves.
            .child(quiet(detail).flex_1().min_w_0().truncate())
    };
    div()
        .id(("find", i))
        .debug_selector(move || format!("find-{i}"))
        .role(Role::ListItem)
        .aria_label(SharedString::from(if lead.is_empty() { name } else { format!("{lead} {name}") }))
        .w_full()
        .flex()
        .flex_none()
        .items_center()
        .gap_3()
        .min_h(px(ROW))
        .px_3()
        .py(px(6.))
        .rounded_md()
        .cursor_pointer()
        .when(on, |s| s.bg(theme::mix(theme::raised(), theme::amber(), 0.22)))
        // Not when rows move under a mouse that lies still: that would take the choice from the keyboard.
        .on_mouse_move(cx.listener(move |app, _, _, cx| {
            if let Some(find) = app.find.as_mut().filter(|find| find.chosen.as_ref() != Some(&hovered)) {
                find.chosen = Some(hovered.clone());
                cx.notify();
            }
        }))
        .on_click(cx.listener(move |app, _, window, cx| app.act(pressed.clone(), window, cx)))
        .child(icon(glyph, 19., colour))
        .child(body.flex_1().min_w_0())
        .when(!key.is_empty(), |s| s.child(cap(key)))
        // The names over an empty box's parts say it already.
        .when(typed, |s| s.child(quiet(kind.to_owned()).flex_none()))
}

/// Where the entry stands over Settings. The rail is a finished column that takes no other entry, so this one lies over
/// the free part of it, and these are the numbers of its own entries.
fn entry_place(small: bool) -> [f32; 3] {
    let [edge, tall] = if small { [6., 54.] } else { [8., 68.] };
    [edge, tall, edge + tall + 4.]
}

/// The rail with "Find" in it. `None` where a low window has no room between Pads and Settings.
pub fn entry(app: &MicApp, window: &Window, cx: &mut Context<MicApp>) -> Option<Stateful<Div>> {
    let small = header::narrow(window);
    let [edge, tall, up] = entry_place(small);
    let entries = 8.0;
    if f32::from(window.viewport_size().height) < 2.0 * edge + entries * tall + entries * 4.0 {
        return None;
    }
    let ink = theme::text();
    Some(
        div()
            .id("find-open")
            .debug_selector(|| "find-open".into())
            .role(Role::Button)
            .aria_label("Find")
            .tab_index(0)
            .absolute()
            .left(px(edge))
            .right(px(edge))
            .bottom(px(up))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(if small { 1. } else { 2. }))
            .h(px(tall))
            .rounded_md()
            .cursor_pointer()
            .when(app.find.is_some(), |s| s.bg(theme::raised()))
            .hover(|s| s.bg(theme::raised()))
            .focus_visible(|s| s.border_2().border_color(theme::amber()))
            // Not over the panel, while the mouse is still here.
            .when(app.find.is_none(), |s| {
                s.tooltip(tip("Find a sound, page, recording, words said or an action. Ctrl+K"))
            })
            // Pressed with the mouse, it does not keep the keyboard afterwards.
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .on_click(cx.listener(|app, _, window, cx| app.flip_find(window, cx)))
            .child(icon("search", if small { 22. } else { 25. }, ink))
            .child(
                div()
                    .font_family(theme::LABEL)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(if small { 13.5 } else { 16. }))
                    .line_height(px(if small { 15. } else { 18. }))
                    .child("Find"),
            )
            .when(!small, |s| s.child(div().text_size(px(12.)).line_height(px(13.)).text_color(theme::dim()).child("Ctrl+K"))),
    )
}

#[test]
fn every_typed_word_begins_a_word_of_the_name_or_of_the_others() {
    let sound = |typed| fits(typed, "Late night", "Use the sound preset");
    assert_eq!(sound("lat ni"), Some(true));
    assert_eq!(sound("NIGHT late"), Some(true), "in any order");
    assert_eq!(sound("use lat"), Some(false), "not by the name alone");
    assert_eq!(sound("ate"), None, "not from the middle of a word");
    assert_eq!(sound("late morning"), None);
    assert_eq!(sound("  "), Some(true));
    assert_eq!(fits("rec", "Start recording", ""), Some(true));
    assert_eq!(fits("de-no", "De-noise", ""), Some(true));
    assert_eq!(fits("denoise", "De-noise", "denoise"), Some(false));
    assert_eq!(fits("22 dec", "Teams call, 22 Dec 10:02", ""), Some(true));
    assert_eq!(fits("ém", "Émile", ""), Some(true));
}
