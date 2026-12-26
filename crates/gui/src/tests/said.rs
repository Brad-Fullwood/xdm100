//! The search box of the Library, for things that were said.
use super::*;
use std::time::Duration;
use xdm100_core::said::{Found, Query, find, sentences};

/// "one" has the text of [`transcript`], "two" has none, "three" is a call with another text.
fn library(cx: &mut TestAppContext) -> (Entity<MicApp>, Sent, &mut VisualTestContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Recordings);
    let call = PastCall { recording: Some("/recordings/three".into()), ..serde_json::from_str(r#"{"app":"Teams","started_unix":3,"secs":60}"#).unwrap() };
    tell(&app, cx, Event::PastCalls(vec![call]));
    tell(&app, cx, Event::Recordings(vec![recording("three", 3), recording("two", 2), recording("one", 1)]));
    requests(&sent);
    (app, sent, cx)
}

fn other() -> Transcript {
    let words = "The other point is new.".split(' ').enumerate();
    let words = words.map(|(i, text)| Word { start: 20.0 + i as f64, end: 20.5 + i as f64, text: text.into() }).collect();
    Transcript { said: vec![Said { who: Some(Who::Them), words }], cuts: vec![] }
}

/// What the service would answer.
fn answer(query: Query) -> Event {
    Event::FoundSaid(find(query, |dir| match dir.to_str() {
        Some("/recordings/one") => Some(sentences(&transcript()).into()),
        Some("/recordings/three") => Some(sentences(&other()).into()),
        _ => None,
    }))
}

fn asked(sent: &Sent) -> Vec<Query> {
    let all = requests(sent).into_iter();
    all.filter_map(|r| if let Request::FindSaid(query) = r { Some(query) } else { None }).collect()
}

fn wait(cx: &mut VisualTestContext, millis: u64) {
    cx.executor().advance_clock(Duration::from_millis(millis));
    cx.run_until_parked();
}

fn dirs(names: &[&str]) -> Vec<PathBuf> {
    names.iter().map(|name| format!("/recordings/{name}").into()).collect()
}

/// Type "point" and give the answer.
fn search(app: &Entity<MicApp>, sent: &Sent, cx: &mut VisualTestContext) {
    click(cx, "library-search");
    cx.simulate_input("point");
    wait(cx, 300);
    let query = asked(sent).pop().expect("a search");
    tell(app, cx, answer(query));
}

#[gpui::test]
fn a_late_search_cannot_bring_a_trashed_sentence_back(cx: &mut TestAppContext) {
    let (app, sent, cx) = library(cx);
    search(&app, &sent, cx);
    assert!(on_screen(cx, "found-0"));
    tell(&app, cx, Event::Recordings(vec![recording("two", 2)]));
    assert!(!on_screen(cx, "found-0"));
    tell(&app, cx, answer(Query { words: "point".into(), within: dirs(&["three", "two", "one"]) }));
    assert!(!on_screen(cx, "found-0"));
    assert_eq!(asked(&sent).pop().unwrap().within, dirs(&["two"]));
}

#[gpui::test]
fn it_asks_once_after_a_pause_and_not_for_two_letters(cx: &mut TestAppContext) {
    let (app, sent, cx) = library(cx);
    click(cx, "library-search");
    cx.simulate_input("po");
    wait(cx, 1000);
    assert!(asked(&sent).is_empty());
    for letter in ["i", "n", "t"] {
        cx.simulate_input(letter);
        wait(cx, 100);
    }
    assert!(asked(&sent).is_empty(), "still typing");
    wait(cx, 300);
    let query = Query { words: "point".into(), within: dirs(&["three", "two", "one"]) };
    assert_eq!(asked(&sent), std::slice::from_ref(&query));
    // The answer to an older question is not shown.
    tell(&app, cx, answer(Query { words: "poi".into(), ..query.clone() }));
    assert!(!on_screen(cx, "found-0"));
    tell(&app, cx, answer(query));
    assert!(on_screen(cx, "found-0") && on_screen(cx, "found-2") && !on_screen(cx, "found-3"));
    assert!(on_screen(cx, "said-in") && on_screen(cx, "no-text"));
    assert!(!on_screen(cx, "recording-0"), "no name has it");
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(on_screen(cx, "recording-0") && !on_screen(cx, "found-0") && !on_screen(cx, "said-in"));
}

#[gpui::test]
fn the_filter_and_new_texts_ask_again(cx: &mut TestAppContext) {
    let (app, sent, cx) = library(cx);
    search(&app, &sent, cx);
    click(cx, "library-kind-2");
    assert_eq!(asked(&sent), [Query { words: "point".into(), within: dirs(&["three"]) }]);
    click(cx, "library-kind-1");
    let query = asked(&sent).pop().unwrap();
    assert_eq!(query.within, dirs(&["two", "one"]));
    tell(&app, cx, answer(query));
    tell(&app, cx, Event::Transcript { dir: "/recordings/one".into(), transcript: Some(transcript()) });
    assert!(asked(&sent).is_empty(), "that text was searched");
    tell(&app, cx, Event::Transcript { dir: "/recordings/two".into(), transcript: Some(other()) });
    assert_eq!(asked(&sent).len(), 1);
}

#[gpui::test]
fn a_found_sentence_opens_and_plays_where_it_was_said(cx: &mut TestAppContext) {
    let (app, sent, cx) = library(cx);
    search(&app, &sent, cx);
    // From the Voice page, which has the same list.
    app.update(cx, |app, cx| app.open_page(Page::Voice, cx));
    cx.run_until_parked();
    requests(&sent);
    // The first is in the call, the others are "first point here" and "second point" of "one".
    click(cx, "found-2");
    app.read_with(cx, |app, _| assert_eq!((app.page, app.selected_recording.clone()), (Page::Recordings, dirs(&["one"]).pop())));
    let all = requests(&sent);
    assert!(all.contains(&Request::PlayRecording(Some("/recordings/one/mix.wav".into()))), "{all:?}");
    tell(&app, cx, Event::Transcript { dir: "/recordings/one".into(), transcript: Some(transcript()) });
    let mut state = app.read_with(cx, |app, _| app.state.clone());
    state.recorder.playing = Some("/recordings/one/mix.wav".into());
    state.recorder.play_duration_secs = 60.0;
    tell(&app, cx, Event::State(state));
    assert_eq!(requests(&sent), [Request::SeekRecording(10.0)]);
    click(cx, "copy-words");
    assert_eq!(cx.read_from_clipboard().and_then(|c| c.text()).as_deref(), Some("second point"));
    // Another one in the recording that is open and plays already.
    click(cx, "found-1");
    assert_eq!(requests(&sent), [Request::SeekRecording(1.0)]);
    click(cx, "copy-words");
    assert_eq!(cx.read_from_clipboard().and_then(|c| c.text()).as_deref(), Some("Um, first point here"));
}

#[gpui::test]
fn a_found_sentence_is_not_played_into_a_call(cx: &mut TestAppContext) {
    let (app, sent, cx) = library(cx);
    search(&app, &sent, cx);
    tell(&app, cx, Event::Call(Some(Call { app: "Teams".into(), secs: 100.0, talk: talk(), ..Call::default() })));
    requests(&sent);
    click(cx, "found-2");
    app.read_with(cx, |app, _| assert_eq!(app.selected_recording, dirs(&["one"]).pop()));
    let all = requests(&sent);
    assert!(!all.iter().any(|r| matches!(r, Request::PlayRecording(Some(_)))), "the others in the call would hear it: {all:?}");
}

#[gpui::test]
fn a_sentence_that_was_left_out_is_shown_and_not_played(cx: &mut TestAppContext) {
    let (app, sent, cx) = library(cx);
    let cut = || Transcript { cuts: vec![[9.0, 11.45]], ..transcript() };
    click(cx, "library-search");
    cx.simulate_input("second");
    wait(cx, 300);
    let query = asked(&sent).pop().unwrap();
    tell(&app, cx, Event::FoundSaid(find(query, |dir| dir.ends_with("one").then(|| sentences(&cut()).into()))));
    click(cx, "found-0");
    tell(&app, cx, Event::Transcript { dir: "/recordings/one".into(), transcript: Some(cut()) });
    assert!(!requests(&sent).iter().any(|r| matches!(r, Request::PlayRecording(_) | Request::SeekRecording(_))));
    assert!(on_screen(cx, "keep-words"), "it can be brought back");
}

#[gpui::test]
fn found_sentences_fit_at_every_size(cx: &mut TestAppContext) {
    let (app, sent, cx) = library(cx);
    search(&app, &sent, cx);
    for (width, height) in [(2196., 1648.), (1896., 1000.), (1280., 760.), (760., 540.)] {
        cx.simulate_resize(size(px(width), px(height)));
        cx.run_until_parked();
        if width < 1000. {
            click(cx, "show-list");
        }
        let row = cx.debug_bounds("found-0").unwrap();
        assert!(row.right() < px(width) && row.size.height < px(50.), "{row:?} at {width}");
    }
    tell(&app, cx, Event::FoundSaid(Found::default()));
    assert!(on_screen(cx, "found-0"), "an answer to another window changes nothing");
}

#[gpui::test]
fn a_small_window_goes_up_to_the_text(cx: &mut TestAppContext) {
    let (app, sent, cx) = library(cx);
    search(&app, &sent, cx);
    tell(&app, cx, Event::Transcript { dir: "/recordings/three".into(), transcript: Some(other()) });
    cx.simulate_resize(size(px(760.), px(540.)));
    cx.run_until_parked();
    click(cx, "show-list");
    let wheel = |cx: &mut VisualTestContext, by: f32| {
        cx.simulate_event(gpui::ScrollEvent {
            position: point(px(754.), px(400.)),
            delta: gpui::ScrollDelta::Pixels(point(px(0.), px(by))),
            ..Default::default()
        });
        cx.run_until_parked();
    };
    wheel(cx, -5000.);
    click(cx, "found-0");
    app.update_in(cx, |_, window, cx| {
        window.simulate_next_frame(cx);
        cx.notify();
    });
    cx.run_until_parked();
    let text = cx.debug_bounds("transcript").unwrap();
    assert!(text.top() > px(60.) && text.bottom() < px(540.), "{text:?}");
    // The other pages keep their own place.
    app.update(cx, |app, cx| app.open_page(Page::Calls, cx));
    cx.run_until_parked();
    assert!(app.read_with(cx, |app, _| app.finding.page.offset().y) < px(0.));
}
