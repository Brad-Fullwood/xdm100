//! Defects of the window that a review proved.
use super::*;

/// The mic with one module on, as a sound the user made.
fn mine(app: &Entity<MicApp>, cx: &mut VisualTestContext) -> Settings {
    app.update(cx, |app, cx| {
        let mut settings = Settings::default().complete();
        settings.sound.enabled = [Effect::Compressor].into();
        app.receive(Update::Service(Event::State(State { settings: settings.clone(), ..app.state.clone() })), cx);
        settings
    })
}

// REVIEW-PROOF plain
#[gpui::test]
fn review_proof_hearing_the_plain_mic_is_not_saved_as_the_sound(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, Firmware::CURRENT, Page::Mic);
    mine(&app, cx);
    cx.run_until_parked();
    click(cx, "compare-1");
    // The service saves every `Set`, and a window that dies now would leave the plain mic in settings.json for good.
    let sent = requests(&sent);
    assert!(sent.iter().any(|r| matches!(r, Request::Try(Some(plain)) if plain.sound.enabled.is_empty())), "{sent:?}");
    assert!(!sent.iter().any(|r| matches!(r, Request::Set(_) | Request::SetStudio(_))), "{sent:?}");
}

// REVIEW-PROOF old-sound
#[gpui::test]
fn review_proof_a_finished_set_up_in_a_call_stays_saved(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, Firmware::CURRENT, Page::Mic);
    mine(&app, cx);
    app.update(cx, |app, _| crate::tune_view::begin(app));
    requests(&sent);
    app.update(cx, |app, cx| {
        let mut settings = Settings::default().complete();
        settings.sound.enabled = [Effect::Exciter].into();
        let listeners = vec![Listener { id: 1, name: "Teams".into(), hears: Hears::Xdm100, plain: false }];
        let tune = Some(Tune::Done(TuneReport { findings: vec![], can_undo: true }));
        app.receive(Update::Service(Event::State(State { settings, listeners, tune, ..app.state.clone() })), cx);
    });
    cx.run_until_parked();
    // Nobody pressed anything.
    let sets: Vec<_> = requests(&sent).into_iter().filter_map(|r| if let Request::Set(s) = r { Some(s.sound.enabled) } else { None }).collect();
    assert!(sets.is_empty(), "the window put {sets:?} over the new sound by itself, and the service saves that");
}

// REVIEW-PROOF take-undo
#[gpui::test]
fn review_proof_nothing_changes_the_sound_while_a_take_is_made(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, Firmware::CURRENT, Page::Mic);
    click(cx, "compressor");
    click(cx, "compare-sounds");
    with_compare(&app, cx, CompareState { recording: Some(2.0), ..CompareState::default() });
    requests(&sent);
    cx.simulate_keystrokes("ctrl-z");
    cx.run_until_parked();
    let sets = requests(&sent).into_iter().filter(|r| matches!(r, Request::Set(_))).count();
    assert_eq!(sets, 0, "the service saves this and then puts the sound from before the take back over it");
}

/// Draw it on every page that shows recordings, at three sizes.
fn draws(app: &Entity<MicApp>, cx: &mut VisualTestContext) {
    for (width, height) in [(1896., 1000.), (1160., 860.), (760., 540.)] {
        cx.simulate_resize(size(px(width), px(height)));
        for page in [Page::Recordings, Page::Calls, Page::Voice, Page::Mic] {
            app.update(cx, |app, cx| app.open_page(page, cx));
            cx.run_until_parked();
        }
    }
}

#[gpui::test]
fn review_odd_recordings_are_drawn(cx: &mut TestAppContext) {
    let (app, _, cx) = open(cx, OLD, Page::Recordings);
    let names = ["", ".", "../../x", "a/b", "line\nbreak\r\n\ttab", "\u{0}\u{202e}", &"\u{1F600}".repeat(300), &"x".repeat(5000)];
    for (i, secs) in [0.0, -5.0, 1e300, f64::MAX, f64::NAN, 1e-9, 360_000.0, 60.0].into_iter().enumerate() {
        let mut odd = recording(names[i], i as u64);
        odd.dir = format!("/recordings/{i}").into();
        odd.duration_secs = secs;
        odd.created_unix = [0, 1, u64::MAX, i64::MAX as u64, 1 << 40, 5, 6, 7][i];
        odd.peaks = vec![f32::NAN, f32::INFINITY, -1.0, 1e30];
        odd.loudness = Some(f64::NAN);
        odd.markers = [f64::NAN, -1.0, 1e300].map(|time_secs| xdm100_core::recording::Marker { time_secs, label: names[i].into() }).into();
        tell(&app, cx, Event::Recordings(vec![odd]));
        draws(&app, cx);
    }
}

#[gpui::test]
fn review_proof_a_paragraph_without_words_can_be_chosen_over(cx: &mut TestAppContext) {
    let (app, _, cx) = open(cx, OLD, Page::Recordings);
    let mut odd = transcript();
    odd.said.insert(1, Said { who: None, words: vec![] });
    app.update(cx, |app, cx| {
        app.receive(Update::Service(Event::Recordings(vec![recording("one", 1)])), cx);
        app.receive(Update::Service(Event::Transcript { dir: "/recordings/one".into(), transcript: Some(odd) }), cx);
    });
    cx.run_until_parked();
    let (from, to) = (first_word(cx, "said-0"), first_word(cx, "said-2"));
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
}

#[gpui::test]
fn review_odd_letters_can_be_searched(cx: &mut TestAppContext) {
    let (app, _, cx) = open(cx, OLD, Page::Recordings);
    let mut odd = transcript();
    // One letter gets longer in lower case and the other shorter, so the whole keeps its length.
    for (word, text) in odd.said[0].words.iter_mut().zip(["\u{130}\u{e9}\u{e9}", "\u{1e9e}\u{e9}", "\u{1F600}", "stra\u{df}e"]) {
        word.text = text.into();
    }
    app.update(cx, |app, cx| {
        app.receive(Update::Service(Event::Recordings(vec![recording("one", 1)])), cx);
        app.receive(Update::Service(Event::Transcript { dir: "/recordings/one".into(), transcript: Some(odd) }), cx);
        for wanted in ["\u{e9}", "\u{e9}\u{e9}", "\u{df}", "\u{1F600}"] {
            app.reading.search = wanted.into();
            app.reading.find();
        }
        app.reading.search = "\u{e9}".into();
        app.reading.find();
        cx.notify();
    });
    cx.run_until_parked();
}

#[gpui::test]
fn a_recording_opened_while_one_is_made_is_shown(cx: &mut TestAppContext) {
    let (app, _sent, cx) = open(cx, OLD, Page::Recordings);
    tell(&app, cx, Event::Recordings(vec![recording("two", 2), recording("one", 1)]));
    let recorder = |app: &Entity<MicApp>, cx: &mut VisualTestContext, recording: bool| {
        let mut state = app.read_with(cx, |app, _| app.state.clone());
        state.recorder = xdm100_core::recording::RecorderState { recording, ..Default::default() };
        tell(app, cx, Event::State(state));
    };
    recorder(&app, cx, true);
    assert!(!on_screen(cx, "wave"), "the one being made is shown");
    click(cx, "recording-1");
    assert!(on_screen(cx, "wave"), "the click on another recording did nothing");
    assert!(on_screen(cx, "big-record"), "and the new one can still be stopped");
    requests(&_sent);
    click(cx, "play");
    click(cx, "wave");
    assert!(!requests(&_sent).iter().any(|r| matches!(r, Request::PlayRecording(Some(_)))), "the new recording would hear it");
    recorder(&app, cx, false);
    recorder(&app, cx, true);
    assert!(!on_screen(cx, "wave"), "the next recording is shown again");
}

#[gpui::test]
fn a_narrow_library_has_the_way_to_another_recording_at_the_top(cx: &mut TestAppContext) {
    let (app, _sent, cx) = open(cx, OLD, Page::Recordings);
    tell(&app, cx, Event::Recordings(vec![recording("two", 2), recording("one", 1)]));
    assert!(!on_screen(cx, "show-list"), "the list is beside it on a wide window");
    cx.simulate_resize(size(px(760.), px(540.)));
    cx.run_until_parked();
    assert!(!on_screen(cx, "library-search"));
    click(cx, "show-list");
    assert!(on_screen(cx, "library-search"), "the whole list, with its search");
    click(cx, "recording-1");
    assert!(!on_screen(cx, "library-search") && on_screen(cx, "show-list"));
}
