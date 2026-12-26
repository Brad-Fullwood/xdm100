//! Ctrl+K: finding and doing anything from any page.
use super::*;
use std::time::Duration;
use xdm100_core::{
    recording::RecorderState,
    said::{Query, find, sentences},
};

fn a_call(notes: bool) -> Event {
    Event::Call(Some(Call { app: "Teams".into(), secs: 100.0, talk: talk(), notes, ..Call::default() }))
}

/// With two sounds of the user's own.
fn start(cx: &mut TestAppContext, page: Page) -> (Entity<MicApp>, Sent, &mut VisualTestContext) {
    let (app, sent, cx) = open(cx, Firmware::CURRENT, page);
    app.update(cx, |app, _| {
        for (name, effect) in [("Late night", Effect::Gate), ("Podcast", Effect::Exciter)] {
            let mut sound = Settings::default().complete().sound;
            sound.enabled = [effect].into();
            app.presets.insert(name.into(), Preset { sound, studio: Some(Studio::default()) });
        }
    });
    tell(&app, cx, Event::Recordings(vec![recording("Stand-up notes", 2), recording("one", 1)]));
    requests(&sent);
    (app, sent, cx)
}

fn is_open(app: &Entity<MicApp>, cx: &mut VisualTestContext) -> bool {
    app.read_with(cx, |app, _| app.find.is_some())
}

/// Ctrl+K, these letters, Enter.
fn quick(cx: &mut VisualTestContext, typed: &str) {
    cx.simulate_keystrokes("ctrl-k");
    cx.simulate_input(typed);
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
}

fn page(app: &Entity<MicApp>, cx: &mut VisualTestContext) -> Page {
    app.read_with(cx, |app, _| app.page)
}

#[gpui::test]
fn a_few_letters_and_enter_do_it(cx: &mut TestAppContext) {
    let (app, sent, cx) = start(cx, Page::Mixer);
    quick(cx, "lat ni");
    assert!(last_settings(&sent).sound.enabled.contains(&Effect::Gate));
    assert!(!is_open(&app, cx));
    assert_eq!(page(&app, cx), Page::Mixer, "the page stays");
    quick(cx, "mute");
    assert_eq!(requests(&sent), [Request::Mute(true)]);
    quick(cx, "rec");
    assert!(matches!(requests(&sent).as_slice(), [Request::RecordStart { name: None, .. }]));
    quick(cx, "pads");
    assert_eq!(page(&app, cx), Page::Pads);
    for (typed, step) in [("comp", Step::Compressor), ("denoise", Step::Clean), ("eq", Step::Equaliser)] {
        quick(cx, typed);
        app.read_with(cx, |app, _| assert_eq!((app.page, app.step), (Page::Mic, step)));
    }
    requests(&sent);
    quick(cx, "hear");
    assert!(requests(&sent).contains(&Request::MicCheck(true)));
    quick(cx, "stand");
    app.read_with(cx, |app, _| {
        assert_eq!((app.page, app.selected_recording.clone()), (Page::Recordings, Some("/recordings/Stand-up notes".into())));
    });
}

#[gpui::test]
fn only_what_can_be_done_now_is_offered(cx: &mut TestAppContext) {
    let (app, sent, cx) = start(cx, Page::Mic);
    let none = |cx: &mut VisualTestContext, typed: &str| {
        cx.simulate_keystrokes("ctrl-k");
        cx.simulate_input(typed);
        let none = !on_screen(cx, "find-0") && on_screen(cx, "find-nothing");
        cx.simulate_keystrokes("enter escape");
        none
    };
    for typed in ["stop", "take notes", "mark this", "start dict", "delete", "reset", "forget", "install", "clear"] {
        assert!(none(cx, typed), "{typed}");
    }
    assert_eq!(requests(&sent), []);
    tell(&app, cx, a_call(false));
    assert!(none(cx, "mark this"));
    quick(cx, "take");
    assert_eq!(requests(&sent)[0], Request::CallNotes(true));
    assert_eq!(page(&app, cx), Page::Calls);
    tell(&app, cx, a_call(true));
    assert!(none(cx, "take"));
    quick(cx, "mark");
    assert_eq!(requests(&sent)[0], Request::CallMark);
    let mut state = app.read_with(cx, |app, _| app.state.clone());
    state.recorder = RecorderState { recording: true, ..Default::default() };
    state.words.model = Model::Ready;
    tell(&app, cx, Event::State(state.clone()));
    assert!(none(cx, "start rec"));
    quick(cx, "stop rec");
    assert_eq!(requests(&sent), [Request::RecordStop]);
    quick(cx, "dictation");
    assert!(requests(&sent).contains(&Request::Dictate(true)));
    // Without the mic there is nothing to mute or to hear.
    state.mic = None;
    tell(&app, cx, Event::State(state));
    assert!(none(cx, "mute") && none(cx, "hear"));
}

#[gpui::test]
fn the_empty_box_shows_what_fits_now(cx: &mut TestAppContext) {
    let (app, sent, cx) = start(cx, Page::Calls);
    tell(&app, cx, a_call(false));
    click(cx, "find-open");
    assert!(is_open(&app, cx));
    let parts = ["Now", "Change your sound", "Start"].map(|part| cx.debug_bounds(Box::leak(format!("find-part-{part}").into_boxed_str())).unwrap().top());
    assert!(parts[0] < parts[1] && parts[1] < parts[2], "in a call the sounds come before what could be started: {parts:?}");
    assert!(on_screen(cx, "find-keys") && !on_screen(cx, "find-13"));
    // Mute, notes, and then the sounds.
    cx.simulate_keystrokes("down down down enter");
    assert_eq!(app.read_with(cx, |app, _| app.base.clone()).as_deref(), Some("Late night"));
    requests(&sent);
    // Enter alone does nothing: Ctrl+K and Enter by mistake must not mute the mic in a call.
    click(cx, "find-open");
    cx.simulate_keystrokes("enter");
    assert!(is_open(&app, cx));
    assert_eq!(requests(&sent), []);
    cx.simulate_keystrokes("down down up enter");
    assert_eq!(requests(&sent), [Request::Mute(true)]);
    // A call that ends takes its row away, and the choice stays on what it was.
    click(cx, "find-open");
    cx.simulate_keystrokes("down down down");
    tell(&app, cx, Event::Call(None));
    cx.simulate_keystrokes("enter");
    assert_eq!(app.read_with(cx, |app, _| app.base.clone()).as_deref(), Some("Podcast"));
}

#[gpui::test]
fn a_word_that_names_a_recording_and_a_sound_opens_the_recording(cx: &mut TestAppContext) {
    let (app, sent, cx) = start(cx, Page::Calls);
    tell(&app, cx, Event::Recordings(vec![recording("Podcast intro", 2)]));
    requests(&sent);
    quick(cx, "podcast");
    assert!(!requests(&sent).iter().any(|r| matches!(r, Request::Set(_))), "the sound of the voice changed");
    app.read_with(cx, |app, _| assert_eq!((app.page, app.base.as_deref() == Some("Podcast")), (Page::Recordings, false)));
    // The sound is the next row, and its full name still finds it first.
    quick(cx, "late");
    assert!(last_settings(&sent).sound.enabled.contains(&Effect::Gate));
}

#[gpui::test]
fn the_mouse_chooses_and_a_press_beside_it_closes(cx: &mut TestAppContext) {
    let (app, sent, cx) = start(cx, Page::Mic);
    click(cx, "find-open");
    let at = centre(cx, "find-1");
    cx.simulate_mouse_move(at, None, Modifiers::default());
    cx.simulate_keystrokes("enter");
    assert!(matches!(requests(&sent).as_slice(), [Request::RecordStart { .. }]));
    // It lies still where the rows change, and the keyboard keeps the first one.
    click(cx, "find-open");
    cx.simulate_mouse_move(at, None, Modifiers::default());
    cx.simulate_input("mi");
    cx.run_until_parked();
    assert!(on_screen(cx, "find-1"));
    cx.simulate_keystrokes("enter");
    assert_eq!(requests(&sent), [Request::Mute(true)]);
    click(cx, "find-open");
    click(cx, "find-0");
    assert_eq!(requests(&sent), [Request::Mute(true)]);
    click(cx, "find-open");
    let mute = centre(cx, "mute");
    cx.simulate_click(mute, Modifiers::default());
    cx.run_until_parked();
    assert!(!is_open(&app, cx));
    assert_eq!(requests(&sent), [], "the button under it was not pressed");
}

#[gpui::test]
fn no_key_reaches_the_page_behind(cx: &mut TestAppContext) {
    let (app, sent, cx) = start(cx, Page::Calls);
    tell(&app, cx, a_call(true));
    cx.simulate_keystrokes("m");
    assert_eq!(requests(&sent), [Request::CallMark]);
    cx.simulate_keystrokes("ctrl-k");
    cx.simulate_input(&"m".repeat(90));
    // A press inside the panel does not take the keys away from the box.
    click(cx, "find-nothing");
    cx.simulate_keystrokes("m tab shift-tab m ctrl-z");
    assert!(requests(&sent).iter().all(|r| matches!(r, Request::FindSaid(_))));
    cx.simulate_keystrokes("escape m");
    assert_eq!(requests(&sent), [Request::CallMark], "and then they do again");
    app.update(cx, |app, cx| {
        app.open_page(Page::Mic, cx);
        app.open_compare(cx);
    });
    with_compare(&app, cx, a_take("Clean"));
    requests(&sent);
    cx.simulate_keystrokes("ctrl-k down up left right 1 2 space");
    cx.simulate_input(&"9".repeat(90));
    cx.simulate_keystrokes("1 escape");
    assert_eq!(requests(&sent), []);
    app.read_with(cx, |app, _| assert!(app.comparing.is_some(), "Escape closes the panel alone"));
    // A place by its key opens it, and the panel is gone.
    cx.simulate_keystrokes("ctrl-k ctrl-5");
    assert!(!is_open(&app, cx));
    assert_eq!(page(&app, cx), Page::Mixer);
}

#[gpui::test]
fn another_text_field_keeps_its_letters(cx: &mut TestAppContext) {
    let (app, sent, cx) = start(cx, Page::Calls);
    click(cx, "call-app-name");
    cx.simulate_input("kik");
    assert!(!is_open(&app, cx));
    cx.simulate_keystrokes("ctrl-k x ctrl-k");
    assert!(!is_open(&app, cx));
    cx.simulate_input("k");
    cx.simulate_keystrokes("enter");
    assert!(last_calls(&sent).apps.contains("kikk"), "typing goes on where it was");
}

#[gpui::test]
fn it_opens_whatever_had_the_keyboard(cx: &mut TestAppContext) {
    let (app, sent, cx) = start(cx, Page::Recordings);
    cx.simulate_keystrokes("ctrl-k");
    assert!(is_open(&app, cx), "nothing was pressed yet");
    cx.simulate_keystrokes("escape");
    // A field that is left, and one that is gone with its page.
    click(cx, "library-search");
    cx.simulate_keystrokes("escape ctrl-k");
    assert!(is_open(&app, cx));
    cx.simulate_keystrokes("escape");
    click(cx, "library-search");
    cx.simulate_keystrokes("ctrl-5");
    cx.run_until_parked();
    cx.simulate_keystrokes("ctrl-k");
    assert!(is_open(&app, cx));
    cx.simulate_keystrokes("escape");
    // A field that just opened keeps the keyboard.
    app.update(cx, |app, cx| app.open_page(Page::Mic, cx));
    cx.run_until_parked();
    click(cx, "save-preset");
    cx.simulate_input("Mine");
    app.read_with(cx, |app, _| assert_eq!(app.naming.as_deref(), Some("Mine")));
    drop(sent);
}

#[gpui::test]
fn quick_find_drops_removed_results_even_when_the_last_recording_goes(cx: &mut TestAppContext) {
    let (app, sent, cx) = start(cx, Page::Mixer);
    cx.simulate_keystrokes("ctrl-k");
    cx.simulate_input("point");
    cx.executor().advance_clock(Duration::from_millis(300));
    cx.run_until_parked();
    let query = requests(&sent).into_iter().find_map(|r| match r { Request::FindSaid(q) => Some(q), _ => None }).unwrap();
    let result = Event::FoundSaid(find(query, |dir| dir.ends_with("one").then(|| sentences(&transcript()).into())));
    tell(&app, cx, result.clone());
    assert!(on_screen(cx, "find-0"));
    cx.simulate_keystrokes("down");
    tell(&app, cx, Event::Recordings(vec![]));
    tell(&app, cx, result);
    assert!(!on_screen(cx, "find-0"));
    cx.simulate_keystrokes("enter");
    assert!(!requests(&sent).iter().any(|r| matches!(r, Request::PlayRecording(_))));
}

#[gpui::test]
fn words_that_were_said_open_the_recording_there(cx: &mut TestAppContext) {
    let (app, sent, cx) = start(cx, Page::Mixer);
    cx.simulate_keystrokes("ctrl-k");
    let wait = |cx: &mut VisualTestContext| {
        cx.executor().advance_clock(Duration::from_millis(300));
        cx.run_until_parked();
    };
    let queries = |sent: &Sent| -> Vec<Query> {
        let all = requests(sent).into_iter();
        all.filter_map(|r| if let Request::FindSaid(query) = r { Some(query) } else { None }).collect()
    };
    cx.simulate_input("po");
    wait(cx);
    assert_eq!(queries(&sent), [], "two letters are in nearly everything");
    cx.simulate_input("int");
    wait(cx);
    let query = queries(&sent).pop().expect("a search");
    assert_eq!((query.words.as_str(), query.within.len()), ("point", 2));
    let answer = |query| Event::FoundSaid(find(query, |dir| dir.ends_with("one").then(|| sentences(&transcript()).into())));
    tell(&app, cx, answer(Query { words: "poi".into(), ..query.clone() }));
    assert!(!on_screen(cx, "find-0"), "an older answer");
    tell(&app, cx, answer(query));
    app.read_with(cx, |app, _| assert!(app.library_search.is_empty(), "the Library keeps its own search"));
    assert!(on_screen(cx, "find-1") && !on_screen(cx, "find-2"));
    // More letters keep what is there until the answer comes, other letters do not.
    cx.simulate_input("s");
    assert!(on_screen(cx, "find-1"));
    cx.simulate_keystrokes("backspace down enter");
    assert!(!is_open(&app, cx));
    app.read_with(cx, |app, _| assert_eq!((app.page, app.selected_recording.clone()), (Page::Recordings, Some("/recordings/one".into()))));
    assert!(requests(&sent).contains(&Request::PlayRecording(Some("/recordings/one/mix.wav".into()))));
    tell(&app, cx, Event::Transcript { dir: "/recordings/one".into(), transcript: Some(transcript()) });
    click(cx, "copy-words");
    assert_eq!(cx.read_from_clipboard().and_then(|c| c.text()).as_deref(), Some("second point"));
}

#[gpui::test]
fn it_fits_at_every_size(cx: &mut TestAppContext) {
    let (_, _, cx) = start(cx, Page::Mic);
    for (width, height, entry) in [(2442., 1318., true), (1896., 1000., true), (1280., 760., true), (1160., 560., false), (760., 540., true)] {
        cx.simulate_resize(size(px(width), px(height)));
        cx.run_until_parked();
        assert_eq!(on_screen(cx, "find-open"), entry, "{width} x {height}");
        if entry {
            let [pads, find, settings] = ["tab-pads", "find-open", "tab-firmware"].map(|id| cx.debug_bounds(id).unwrap());
            assert!(pads.bottom() < find.top() && find.bottom() < settings.top(), "{pads:?} {find:?} {settings:?}");
            assert_eq!(find.size, settings.size);
            assert_eq!(find.left(), settings.left());
        }
        cx.simulate_keystrokes("ctrl-k");
        cx.run_until_parked();
        let panel = cx.debug_bounds("find-panel").unwrap();
        assert!(panel.left() > px(0.) && panel.right() < px(width) && panel.size.width <= px(640.), "{panel:?}");
        assert!(panel.size.height <= px(height * 0.77) && panel.bottom() < px(height), "{panel:?}");
        // The last row can be reached with the keys.
        cx.simulate_keystrokes("up");
        cx.run_until_parked();
        let rows = (0..12).take_while(|i| on_screen(cx, Box::leak(format!("find-{i}").into_boxed_str()))).count();
        assert!(rows >= if height < 600. { 6 } else { 7 }, "{rows} rows at {width} x {height}");
        let list = cx.debug_bounds("find-list").unwrap();
        let [first, last] = [0, rows - 1].map(|i| cx.debug_bounds(Box::leak(format!("find-{i}").into_boxed_str())).unwrap());
        assert!(first.top() >= list.top() && last.bottom() <= list.bottom(), "a row is cut at {width} x {height}: {first:?} {last:?} {list:?}");
        assert!(last.bottom() <= panel.bottom(), "{last:?} in {panel:?}");
        cx.simulate_keystrokes("escape");
    }
}
