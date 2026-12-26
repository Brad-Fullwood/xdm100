//! After a call: the sentences to come back to, above the transcript.
use super::*;

fn said(who: Option<Who>, from: f64, text: &str) -> Said {
    let word = |(i, text): (usize, &str)| Word { start: from + i as f64 * 0.5, end: from + i as f64 * 0.5 + 0.4, text: text.into() };
    Said { who, words: text.split(' ').enumerate().map(word).collect() }
}

fn call() -> Transcript {
    Transcript {
        said: vec![
            said(Some(Who::Them), 1.0, "Good. Who tells the baker?"),
            said(Some(Who::You), 10.0, "The oven is fine. I will ring the baker today."),
            said(Some(Who::Them), 20.0, "Can you bring the cake?"),
        ],
        cuts: vec![],
    }
}

fn open_with(cx: &mut TestAppContext, transcript: Transcript) -> (Entity<MicApp>, Sent, &mut VisualTestContext) {
    let (app, sent, cx) = open_transcript(cx);
    app.update(cx, |app, cx| {
        let answer = Event::Transcript { dir: "/recordings/one".into(), transcript: Some(transcript) };
        app.receive(Update::Service(answer), cx);
    });
    cx.run_until_parked();
    requests(&sent);
    (app, sent, cx)
}

fn copied(cx: &mut VisualTestContext) -> Vec<String> {
    let text = cx.read_from_clipboard().and_then(|c| c.text()).expect("text on the clipboard");
    text.lines().map(String::from).collect()
}

#[gpui::test]
fn a_choice_shows_only_those_sentences_and_copies_them(cx: &mut TestAppContext) {
    let (app, _, cx) = open_with(cx, call());
    assert!(!on_screen(cx, "said-copy-list"), "Copy all is there for everything");
    click(cx, "said-asked");
    assert!(on_screen(cx, "said-0") && !on_screen(cx, "said-1"));
    click(cx, "said-copy-list");
    let lines = copied(cx);
    assert!(lines[0].starts_with("one, ") && lines[0].ends_with(" 1970"), "{lines:?}");
    assert_eq!(lines[1..], ["0:01 Who tells the baker?"]);
    click(cx, "said-requested");
    click(cx, "said-copy-list");
    assert_eq!(copied(cx)[1..], ["0:20 Can you bring the cake?"]);
    click(cx, "said-promised");
    assert!(on_screen(cx, "said-0") && !on_screen(cx, "said-1"));
    click(cx, "said-copy-list");
    assert_eq!(copied(cx)[1..], ["0:12 I will ring the baker today."]);
    click(cx, "said-all");
    assert!(on_screen(cx, "said-2"));
    app.read_with(cx, |app, _| assert_eq!(app.reading.transcript, Some(call())));
}

#[gpui::test]
fn a_click_on_a_sentence_plays_it_and_chooses_nothing(cx: &mut TestAppContext) {
    let (app, sent, cx) = open_with(cx, call());
    let at = first_word(cx, "said-0");
    double_click(cx, at);
    assert!(on_screen(cx, "cut-words") && on_screen(cx, "cut-pauses"));
    requests(&sent);
    click(cx, "said-promised");
    assert!(!on_screen(cx, "cut-words") && !on_screen(cx, "cut-pauses"));
    let at = first_word(cx, "said-0");
    cx.simulate_click(at, Modifiers::default());
    cx.run_until_parked();
    assert!(!on_screen(cx, "cut-words"));
    assert_eq!(requests(&sent), [Request::PlayRecording(Some("/recordings/one/mix.wav".into()))]);
    app.update(cx, |app, cx| {
        let mut state = app.state.clone();
        state.recorder.playing = Some("/recordings/one/mix.wav".into());
        state.recorder.play_duration_secs = 60.0;
        app.receive(Update::Service(Event::State(state)), cx);
        app.follow(cx);
    });
    assert_eq!(requests(&sent), [Request::SeekRecording(12.0)]);
    // Words can be chosen again, and the right ones.
    click(cx, "said-all");
    let at = first_word(cx, "said-2");
    double_click(cx, at);
    click(cx, "copy-words");
    assert_eq!(copied(cx), ["Can"]);
}

#[gpui::test]
fn the_search_looks_in_what_is_shown(cx: &mut TestAppContext) {
    let (app, _, cx) = open_with(cx, call());
    let hits = |cx: &mut VisualTestContext| app.read_with(cx, |app, _| app.reading.place_in_hits().1);
    click(cx, "search-words");
    cx.simulate_input("baker");
    cx.run_until_parked();
    assert_eq!(hits(cx), 2);
    click(cx, "said-asked");
    assert_eq!(hits(cx), 1);
    click(cx, "said-all");
    assert_eq!(hits(cx), 2);
}

#[gpui::test]
fn a_choice_with_nothing_in_it_is_not_there(cx: &mut TestAppContext) {
    let (app, _, cx) = open_transcript(cx);
    assert!(!on_screen(cx, "said-all"), "nothing was promised or asked");
    let mut transcript = call();
    transcript.said.truncate(2);
    transcript.said.remove(0);
    let receive = |cx: &mut VisualTestContext, transcript: &Transcript| {
        app.update(cx, |app, cx| {
            let answer = Event::Transcript { dir: "/recordings/one".into(), transcript: Some(transcript.clone()) };
            app.receive(Update::Service(answer), cx);
        });
        cx.run_until_parked();
    };
    receive(cx, &transcript);
    assert!(on_screen(cx, "said-promised") && !on_screen(cx, "said-asked"));
    click(cx, "said-promised");
    // The same text again, now with a cut over the whole list: the choice stays, and there is nothing to copy.
    transcript.cuts = vec![[0.0, 60.0]];
    receive(cx, &transcript);
    app.read_with(cx, |app, _| assert_eq!(app.reading.shown, crate::followup_view::Shown::Promised));
    assert!(on_screen(cx, "said-promised") && !on_screen(cx, "said-copy-list"));
    receive(cx, &Transcript::default());
    assert!(!on_screen(cx, "said-all"));
}

#[gpui::test]
fn everything_comes_back_where_it_was(cx: &mut TestAppContext) {
    let mut long = call();
    long.said.extend((0..80).map(|i| said(Some(Who::You), 30.0 + 10.0 * f64::from(i), "The tent is up.")));
    let (_, _, cx) = open_with(cx, long);
    cx.simulate_resize(size(px(1280.), px(800.)));
    cx.run_until_parked();
    let over = centre(cx, "transcript");
    cx.simulate_event(gpui::ScrollEvent {
        position: over,
        delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-900.))),
        ..Default::default()
    });
    cx.run_until_parked();
    assert!(on_screen(cx, "said-25") && !on_screen(cx, "said-1"));
    click(cx, "said-promised");
    assert!(on_screen(cx, "said-0") && !on_screen(cx, "said-25"));
    click(cx, "said-all");
    assert!(on_screen(cx, "said-25") && !on_screen(cx, "said-1"));
}

#[gpui::test]
fn the_choices_and_the_text_fit_a_small_window_together(cx: &mut TestAppContext) {
    let mut long = call();
    long.said.extend((0..80).map(|i| said(Some(Who::You), 30.0 + 10.0 * f64::from(i), "The tent is up.")));
    let (_, _, cx) = open_with(cx, long);
    cx.simulate_resize(size(px(760.), px(540.)));
    cx.run_until_parked();
    let area = |cx: &mut VisualTestContext, id| cx.debug_bounds(id).unwrap_or_else(|| panic!("{id} is not there"));
    // The header takes 60 of the 540.
    let before = (area(cx, "said-all"), area(cx, "transcript"));
    assert!(before.1.bottom() - before.0.top() < px(480.), "{before:?}");
    assert!(area(cx, "said-asked").right() < px(750.));
    // Taller, so that the choices are in view to be clicked.
    cx.simulate_resize(size(px(760.), px(1000.)));
    cx.run_until_parked();
    let before = (area(cx, "said-all").origin, area(cx, "transcript"));
    click(cx, "said-promised");
    assert_eq!((area(cx, "said-all").origin, area(cx, "transcript")), before, "nothing jumps");
    assert!(area(cx, "said-copy-list").right() < px(750.));
}

#[gpui::test]
fn a_short_promise_shows_copies_and_plays_what_it_answers(cx: &mut TestAppContext) {
    let mut asked = call();
    asked.said.push(said(Some(Who::You), 24.0, "Will do."));
    let (app, sent, cx) = open_with(cx, asked);
    click(cx, "said-promised");
    click(cx, "said-copy-list");
    assert_eq!(copied(cx)[1..], ["0:12 I will ring the baker today."]);
    click(cx, "said-requested");
    click(cx, "said-copy-list");
    assert_eq!(copied(cx)[1..], ["0:24 Can you bring the cake? (You said: Will do)"]);
    let at = first_word(cx, "said-0");
    cx.simulate_click(at, Modifiers::default());
    cx.run_until_parked();
    app.update(cx, |app, cx| {
        let mut state = app.state.clone();
        state.recorder.playing = Some("/recordings/one/mix.wav".into());
        state.recorder.play_duration_secs = 60.0;
        app.receive(Update::Service(Event::State(state)), cx);
    });
    assert_eq!(requests(&sent).last(), Some(&Request::SeekRecording(20.0)), "the question first");
    click(cx, "search-words");
    cx.simulate_input("cake");
    cx.run_until_parked();
    assert_eq!(app.read_with(cx, |app, _| app.reading.place_in_hits().1), 1);
}

#[gpui::test]
fn a_large_monitor_lists_both_kinds_beside_the_text(cx: &mut TestAppContext) {
    let (app, sent, cx) = open_with(cx, call());
    assert!(!on_screen(cx, "back-promised-0"));
    for width in [2196., 3052.] {
        cx.simulate_resize(size(px(width), px(1648.)));
        cx.run_until_parked();
        assert!(on_screen(cx, "back-promised-0") && on_screen(cx, "back-asked-0") && on_screen(cx, "back-requested-0"), "at {width}");
        assert!(on_screen(cx, "said-2") && !on_screen(cx, "said-promised"), "one place for the same list");
    }
    click(cx, "back-copy");
    let lines = copied(cx);
    assert!(lines[0].starts_with("You promised, one, "), "{lines:?}");
    assert_eq!(lines[1], "0:12 I will ring the baker today.");
    assert!(lines[3].starts_with("Asked of you, one, "), "{lines:?}");
    assert_eq!(lines[4], "0:20 Can you bring the cake?");
    assert!(lines[6].starts_with("Questions, one, "), "{lines:?}");
    assert_eq!(lines[7..], ["0:01 Who tells the baker?"]);
    // The words are chosen in the text, and heard.
    requests(&sent);
    click(cx, "back-promised-0");
    assert_eq!(requests(&sent), [Request::PlayRecording(Some("/recordings/one/mix.wav".into()))]);
    app.read_with(cx, |app, _| assert_eq!(app.reading.chosen, Some(((1, 4), (1, 9)))));
    // A list that was chosen in a smaller window can be left again.
    cx.simulate_resize(size(px(1280.), px(3600.)));
    click(cx, "said-asked");
    cx.simulate_resize(size(px(3052.), px(1648.)));
    click(cx, "said-all");
    assert!(on_screen(cx, "back-asked-0") && !on_screen(cx, "said-all"));
}

#[gpui::test]
fn words_are_chosen_in_the_text_of_a_large_monitor(cx: &mut TestAppContext) {
    let (app, _, cx) = open_with(cx, call());
    cx.simulate_resize(size(px(3052.), px(1648.)));
    cx.run_until_parked();
    let (them, you) = (cx.debug_bounds("said-0").unwrap(), cx.debug_bounds("said-1").unwrap());
    assert_eq!(them.left(), you.left() + px(28.), "one list, with the others a little further in");
    double_click(cx, point(you.left() + px(24.), you.top() + px(16.)));
    app.read_with(cx, |app, _| assert_eq!(app.reading.chosen, Some(((1, 0), (1, 0)))));
}

#[gpui::test]
fn a_call_in_the_library_shows_what_it_left_to_do(cx: &mut TestAppContext) {
    let (_, _, cx) = open_with(cx, call());
    cx.simulate_resize(size(px(1896.), px(1000.)));
    cx.run_until_parked();
    let (card, share) = (cx.debug_bounds("back-promised-0").unwrap(), cx.debug_bounds("said-0").unwrap());
    assert!(card.left() > share.right(), "{card:?} beside {share:?}");
    assert!(card.bottom() < cx.debug_bounds("share-details").unwrap().top());
    assert!(!on_screen(cx, "export-for") && on_screen(cx, "export"));
    click(cx, "share-details");
    assert!(on_screen(cx, "export-for") && on_screen(cx, "export-as"));
}

#[gpui::test]
fn what_recent_calls_left_to_do_stands_under_a_call(cx: &mut TestAppContext) {
    let (app, sent, cx) = open_with(cx, call());
    app.update(cx, |app, cx| app.open_page(Page::Calls, cx));
    tell(&app, cx, Event::PastCalls(vec![PastCall { app: "Teams".into(), started_unix: 5, recording: Some("/recordings/one".into()), ..PastCall::default() }]));
    tell(&app, cx, Event::Call(Some(Call { app: "Teams".into(), secs: 60.0, ..Call::default() })));
    cx.simulate_resize(size(px(2196.), px(1648.)));
    cx.run_until_parked();
    assert!(on_screen(cx, "recent-0") && on_screen(cx, "recent-1") && !on_screen(cx, "recent-2"), "a promise and a request");
    click(cx, "recent-hide");
    assert!(!on_screen(cx, "recent-0"));
    click(cx, "recent-show");
    requests(&sent);
    click(cx, "recent-0");
    app.read_with(cx, |app, _| {
        assert_eq!(app.selected_call, Some(5));
        assert_eq!(app.reading.chosen, Some(((1, 4), (1, 9))));
    });
    assert!(!requests(&sent).iter().any(|r| matches!(r, Request::PlayRecording(_))), "nothing plays into the call");
}

#[test]
fn a_unit_keeps_its_capital_in_a_sentence() {
    assert_eq!(crate::sound_view::small_first("Cuts 5 dB"), "cuts 5 dB");
    assert_eq!(crate::sound_view::small_first(""), "");
}

#[gpui::test]
fn every_place_that_hears_the_pads_is_in_sight(cx: &mut TestAppContext) {
    let (_, _, cx) = open(cx, OLD, Page::Pads);
    let ids = ["pads-in-call-switch", "pads-in-stream-switch", "pads-in-recording-switch", "pads-in-speakers-switch"];
    for (width, height) in [(3052., 1648.), (2196., 1648.), (1896., 1000.), (1518., 1648.), (1280., 800.), (760., 1500.)] {
        cx.simulate_resize(size(px(width), px(height)));
        cx.run_until_parked();
        let places: Vec<_> = ids.iter().map(|id| cx.debug_bounds(id).unwrap_or_else(|| panic!("no {id} at {width}"))).collect();
        for (i, one) in places.iter().enumerate() {
            assert!(f32::from(one.right()) <= width, "{} ends at {:?} of {width}", ids[i], one.right());
            assert!(places[i + 1..].iter().all(|other| !one.intersects(other)), "{} lies on another at {width}", ids[i]);
        }
        let how_loud = cx.debug_bounds("pads-to-mixer").expect("the way to the mixer");
        assert!(places.iter().all(|one| !one.intersects(&how_loud)), "a switch lies under How loud at {width}");
    }
}

#[gpui::test]
fn the_calls_stand_side_by_side_in_a_tall_window(cx: &mut TestAppContext) {
    let (app, _, cx) = open(cx, OLD, Page::Calls);
    let past = |started_unix| PastCall { app: "Teams".into(), started_unix, secs: 600.0, ..PastCall::default() };
    tell(&app, cx, Event::PastCalls(vec![past(9), past(5)]));
    for (width, height, there) in [(3052., 1648., true), (2196., 1648., true), (1518., 1648., true), (1896., 1000., true), (760., 1500., false)] {
        cx.simulate_resize(size(px(width), px(height)));
        cx.run_until_parked();
        assert_eq!(on_screen(cx, "call-column-1"), there, "at {width} by {height}");
    }
    cx.simulate_resize(size(px(3052.), px(1648.)));
    click(cx, "call-column-1");
    app.read_with(cx, |app, _| assert_eq!(app.selected_call, Some(5)));
    // During a call the last ones stand under it where there is room.
    tell(&app, cx, Event::Call(Some(Call { app: "Teams".into(), secs: 60.0, ..Call::default() })));
    cx.run_until_parked();
    app.update(cx, |app, cx| app.choose_call(None, cx));
    cx.run_until_parked();
    assert!(on_screen(cx, "call-column-1") && on_screen(cx, "call-settings"));
    cx.simulate_resize(size(px(1896.), px(1000.)));
    cx.run_until_parked();
    assert!(!on_screen(cx, "call-column-1"));
}

#[gpui::test]
fn an_accepted_request_counts_once_in_the_same_order_everywhere(cx: &mut TestAppContext) {
    use crate::followup_view::{Shown, open_ones};
    let mut words = call();
    words.said.push(said(Some(Who::You), 24., "Will do."));
    words.said.push(said(Some(Who::Them), 30., "I will bring the candles tomorrow."));
    let recent = open_ones(&words);
    assert_eq!(recent.iter().map(|o| o.kind).collect::<Vec<_>>(), [Shown::Promised, Shown::Requested, Shown::Offered]);
    assert_eq!(recent[1].answer.as_deref(), Some("Will do."));
    let (_, _, cx) = open_with(cx, words);
    let chips = ["said-promised", "said-requested", "said-offered", "said-asked"].map(|id| centre(cx, id));
    assert!(chips.windows(2).all(|p| p[0].x < p[1].x || p[0].y < p[1].y));
    cx.simulate_resize(size(px(2196.), px(1648.)));
    cx.run_until_parked();
    assert!(!on_screen(cx, "back-promised-1") && !on_screen(cx, "back-requested-1"));
    click(cx, "back-copy");
    let lines = copied(cx);
    let heads: Vec<_> = lines.iter().filter_map(|line| line.split_once(", one, ").map(|p| p.0)).collect();
    assert_eq!(heads, ["You promised", "Asked of you", "They promised", "Questions"]);
    assert_eq!(lines.iter().filter(|line| line.contains("cake")).count(), 1);
    assert!(lines[4].contains("You said: Will do"));
}

#[gpui::test]
fn the_chart_fits_beside_recent_tasks_and_below_past_ones(cx: &mut TestAppContext) {
    let (app, _, cx) = open(cx, OLD, Page::Calls);
    let dir = std::env::temp_dir();
    let entry = RecordingEntry { dir: dir.clone(), ..recording("call", 25) };
    tell(&app, cx, Event::Recordings(vec![entry]));
    let past = PastCall { app: "Teams".into(), started_unix: 5, secs: 100., recording: Some(dir.clone()), ..PastCall::default() };
    tell(&app, cx, Event::PastCalls(vec![past, PastCall { started_unix: 1, ..PastCall::default() }]));
    tell(&app, cx, Event::Transcript { dir, transcript: Some(call()) });
    cx.simulate_resize(size(px(1280.), px(800.)));
    cx.run_until_parked();
    assert!(cx.debug_bounds("recorded-span").unwrap().size.width > px(200.));
    for width in [2196., 3052.] {
        cx.simulate_resize(size(px(width), px(1648.)));
        cx.run_until_parked();
        let last = cx.debug_bounds("last-calls").unwrap();
        assert!(last.top() > centre(cx, "back-requested-0").y);
        let wave = cx.debug_bounds("wave").unwrap();
        if width > 2500. {
            assert!(last.bottom() > px(1600.) && wave.right() > last.center().x);
            assert!(wave.bottom() < centre(cx, "back-requested-0").y);
        } else {
            assert!(last.size.height <= px(340.) && wave.right() < last.left());
        }
    }
    tell(&app, cx, Event::Call(Some(Call { app: "Teams".into(), secs: 60., ..Call::default() })));
    assert!(cx.debug_bounds("last-calls").unwrap().left() >= cx.debug_bounds("recent-calls").unwrap().right());
}
