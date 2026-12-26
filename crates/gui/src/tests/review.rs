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

#[gpui::test]
fn the_room_and_result_fit_the_setup_sheet(cx: &mut TestAppContext) {
    let (app, _, cx) = open(cx, OLD, Page::Mic);
    for (width, height) in [(1896., 1000.), (1280., 800.)] {
        cx.simulate_resize(size(px(width), px(height)));
        cx.run_until_parked();
        let mut state = app.read_with(cx, |app, _| app.state.clone());
        state.tune = Some(Tune::Quiet { left: 2. });
        tell(&app, cx, Event::State(state.clone()));
        assert!(cx.debug_bounds("speak-guide").unwrap().bottom() <= px(height), "at {width}");
        let findings = ["Level", "Noise", "Echo", "Plosives", "Loudness", "Tone"].map(|what| Finding {
            grade: Grade::Good, what: what.into(), heard: "Clear".into(), advice: "Keep it.".into(),
        });
        state.tune = Some(Tune::Done(TuneReport { findings: findings.into(), can_undo: true }));
        tell(&app, cx, Event::State(state));
        assert_eq!(crate::bar::handle("tune-done").max_offset().y, px(0.), "at {width}");
    }
}

#[gpui::test]
fn the_private_button_changes_direction_in_place(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Mic);
    cx.simulate_resize(size(px(760.), px(540.)));
    cx.run_until_parked();
    let mut state = app.read_with(cx, |app, _| app.state.clone());
    state.listeners = vec![Listener { id: 1, name: "Teams".into(), hears: Hears::Xdm100, plain: true }];
    tell(&app, cx, Event::State(state.clone()));
    let place = centre(cx, "private-on");
    click(cx, "private-on");
    assert_eq!(requests(&sent).last(), Some(&Request::Aside(true)));
    state.listeners[0].plain = false;
    state.aside = Some(xdm100_core::ipc::Aside::On);
    tell(&app, cx, Event::State(state));
    assert_eq!(place, centre(cx, "private-on"));
    click(cx, "private-on");
    assert_eq!(requests(&sent).last(), Some(&Request::Aside(false)));
}

#[gpui::test]
fn the_minute_uses_the_space_before_the_menu(cx: &mut TestAppContext) {
    let (_, _, cx) = open(cx, OLD, Page::Mic);
    cx.simulate_resize(size(px(3052.), px(1648.)));
    cx.run_until_parked();
    assert!(cx.debug_bounds("minute").unwrap().size.width > px(620.));
}

#[gpui::test]
fn a_new_dropout_reads_the_log_only_on_settings(cx: &mut TestAppContext) {
    let (app, _, cx) = open(cx, OLD, Page::Firmware);
    let mut state = app.read_with(cx, |app, _| app.state.clone());
    let first = app.read_with(cx, |app, _| app.facts_generation);
    state.keeping_up.breaks += 1;
    tell(&app, cx, Event::State(state.clone()));
    tell(&app, cx, Event::State(state.clone()));
    assert_eq!(app.read_with(cx, |app, _| app.facts_generation), first + 1);
    app.update(cx, |app, cx| app.open_page(Page::Mic, cx));
    state.keeping_up.breaks += 1;
    tell(&app, cx, Event::State(state));
    assert_eq!(app.read_with(cx, |app, _| app.facts_generation), first + 1);
}

#[test]
fn a_passage_wraps_at_a_whole_word_under_the_landscape() {
    use crate::lab_view::wrap_at;
    assert_eq!(wrap_at(&[30., 45., 15., 25.], 4., 80.), Some(2));
    assert_eq!(wrap_at(&[30., 45.], 4., 79.), Some(2));
    assert_eq!(wrap_at(&[30., 45., 40.], 4., 50.), None);
}

#[gpui::test]
fn a_known_call_counts_until_the_routes_arrive(cx: &mut TestAppContext) {
    let (app, _, cx) = open(cx, OLD, Page::Dictation);
    cx.simulate_resize(size(px(760.), px(1500.)));
    cx.run_until_parked();
    words_state(&app, cx, |w| w.model = Model::Ready);
    let mut state = app.read_with(cx, |app, _| app.state.clone());
    let call = Call { app: "Teams".into(), ..Call::default() };
    tell(&app, cx, Event::Call(Some(call.clone())));
    assert!(on_screen(cx, "call-hears"));
    app.read_with(cx, |app, _| {
        assert_eq!(app.hearing(), ["Teams"]);
        assert_eq!(crate::sound_view::output_label(app, true), "Teams:");
        assert_eq!(crate::pads_view::who_hears(app), ("Checking who hears them".into(), crate::theme::dim()));
    });
    state.aside = Some(xdm100_core::ipc::Aside::On);
    tell(&app, cx, Event::State(state.clone()));
    assert!(!on_screen(cx, "call-hears"));
    app.read_with(cx, |app, _| assert_eq!(app.listening(), ["Teams"]));
    state.aside = None;
    state.listeners.push(Listener { id: 7, name: "Teams".into(), hears: Hears::Other("Laptop".into()), plain: false });
    tell(&app, cx, Event::State(state.clone()));
    app.read_with(cx, |app, _| {
        assert!(app.hearing().is_empty());
        assert_eq!(crate::sound_view::output_label(app, true), "Output");
        assert_ne!(crate::pads_view::who_hears(app).0, "Checking who hears them");
    });
    tell(&app, cx, Event::Call(Some(Call { other_mic: Some("Laptop".into()), ..call })));
    state.listeners.clear();
    tell(&app, cx, Event::State(state));
    assert!(!on_screen(cx, "call-hears") && on_screen(cx, "dictate-other-mic"));
}

#[gpui::test]
fn dictation_never_promises_silence_while_another_mic_is_live(cx: &mut TestAppContext) {
    use xdm100_core::ipc::{Aside, ListenerStatus};
    let (app, _, cx) = open(cx, OLD, Page::Dictation);
    words_state(&app, cx, |w| w.model = Model::Ready);
    let mut state = app.read_with(cx, |app, _| app.state.clone());
    let mic = state.mic.clone();
    state.aside = Some(Aside::On);
    state.listeners.push(Listener { id: 1, name: "Meet".into(), hears: Hears::Xdm100, plain: false });
    tell(&app, cx, Event::State(state.clone()));
    assert!(on_screen(cx, "dictate-private"));
    state.listeners.push(Listener { id: 2, name: "Teams".into(), hears: Hears::Other("Webcam".into()), plain: false });
    tell(&app, cx, Event::State(state.clone()));
    assert!(on_screen(cx, "dictate-other-mic") && !on_screen(cx, "dictate-private"));
    assert!(on_screen(cx, "private-dictation"), "Resume is still available for the XDM-100");
    state.mic.as_mut().unwrap().muted = true;
    tell(&app, cx, Event::State(state.clone()));
    assert!(on_screen(cx, "dictate-other-mic") && !on_screen(cx, "dictate-private"));
    state.mic = None;
    tell(&app, cx, Event::State(state.clone()));
    assert!(on_screen(cx, "dictate-other-mic") && !on_screen(cx, "dictate-private"));
    state.mic = mic;
    state.listeners.clear();
    state.listener_status = ListenerStatus::Unavailable;
    tell(&app, cx, Event::State(state));
    assert!(on_screen(cx, "dictate-checking") && !on_screen(cx, "dictate-private"));
}

#[gpui::test]
fn the_quietest_room_waits_for_the_last_result(cx: &mut TestAppContext) {
    let (app, _, cx) = open(cx, OLD, Page::Mic);
    app.update(cx, |app, cx| app.edit_sound(cx, |s| s.toggle(Effect::Gate)));
    cx.run_until_parked();
    click(cx, "compare-sounds");
    let mut take = a_take("RØDE factory");
    take.ready.get_mut("Clean").unwrap().room = -75.;
    let last = take.ready.remove("No typing noise").unwrap();
    with_compare(&app, cx, take.clone());
    assert!(on_screen(cx, "Cuts words") && !on_screen(cx, "Quietest room"));
    take.ready.insert("No typing noise".into(), last);
    with_compare(&app, cx, take);
    assert!(on_screen(cx, "Quietest room"));
}

#[gpui::test]
fn find_has_room_for_its_hint_until_typing_starts(cx: &mut TestAppContext) {
    let (_app, _, cx) = open(cx, OLD, Page::Mic);
    cx.simulate_resize(size(px(760.), px(540.)));
    cx.run_until_parked();
    cx.simulate_keystrokes("ctrl-k");
    cx.run_until_parked();
    assert!(cx.debug_bounds("find-hint").unwrap().size.width >= px(440.));
    cx.simulate_input("mute");
    cx.run_until_parked();
    assert!(!on_screen(cx, "find-hint"));
}

#[gpui::test]
fn short_history_panels_end_after_the_last_item(cx: &mut TestAppContext) {
    let (app, _, cx) = open(cx, OLD, Page::Calls);
    cx.simulate_resize(size(px(2196.), px(1648.)));
    let call = |started_unix| PastCall {
        app: "Teams".into(),
        name: format!("Review {started_unix}"),
        started_unix,
        secs: 75.,
        talk: talk(),
        ..PastCall::default()
    };
    tell(&app, cx, Event::PastCalls(vec![call(1)]));
    check_short_panel(cx, "past-calls-panel", "call-0");
    tell(&app, cx, Event::PastCalls((1..=48).map(call).collect()));
    app.update(cx, |app, cx| {
        app.all_calls = true;
        cx.notify();
    });
    cx.run_until_parked();
    app.read_with(cx, |app, _| assert!(app.finding.call_history.max_offset().y > px(0.)));
    click(cx, "call-search");
    cx.simulate_input("Review 48");
    cx.run_until_parked();
    check_short_panel(cx, "past-calls-panel", "call-47");
}

#[gpui::test]
fn short_recording_panels_end_after_the_last_item(cx: &mut TestAppContext) {
    let (app, _, cx) = open(cx, OLD, Page::Recordings);
    cx.simulate_resize(size(px(3052.), px(1648.)));
    tell(&app, cx, Event::Recordings(vec![recording("One", 1)]));
    check_short_panel(cx, "recordings-panel", "recording-0");
    let recordings = (1..=48).map(|n| recording(&format!("Recording {n}"), n)).collect();
    tell(&app, cx, Event::Recordings(recordings));
    assert!(cx.debug_bounds("recordings-panel").unwrap().bottom() > px(1648.));
    click(cx, "library-search");
    // Two characters filter titles without adding transcript results after the last row.
    cx.simulate_input("48");
    cx.run_until_parked();
    check_short_panel(cx, "recordings-panel", "recording-47");
}

fn check_short_panel(cx: &mut VisualTestContext, panel: &'static str, row: &'static str) {
    let card = cx.debug_bounds(panel).unwrap();
    let last = cx.debug_bounds(row).unwrap();
    let gap = card.bottom() - last.bottom();
    assert!(gap >= px(0.) && gap <= px(32.), "{panel} has {gap:?} after {row}");
}

#[gpui::test]
fn the_voice_fills_a_tall_call_without_history(cx: &mut TestAppContext) {
    let (app, _, cx) = open(cx, OLD, Page::Calls);
    for width in [2196., 3052.] {
        cx.simulate_resize(size(px(width), px(1648.)));
        cx.run_until_parked();
        for notes in [false, true] {
            tell(&app, cx, Event::Call(Some(Call { app: "Teams".into(), notes, secs: 60., ..Call::default() })));
            let voice = cx.debug_bounds("live-voice").unwrap();
            assert!(voice.size.height > px(800.) && voice.bottom() > px(1600.) && voice.bottom() <= px(1648.), "{voice:?}");
        }
    }
}

#[test]
fn silent_meters_describe_the_last_words() {
    use crate::calls_view::loudness;
    assert_eq!(loudness("Say something".into(), false), "Quiet now");
    for verdict in ["Nearly too loud", "Too loud", "A little quiet", "Very quiet", "Loud enough", "Loud"] {
        assert_eq!(loudness(verdict.into(), true), verdict);
        assert_eq!(loudness(verdict.into(), false), format!("Last: {}", verdict.to_lowercase()));
    }
}

#[gpui::test]
fn the_setup_description_takes_one_line_in_the_six_sound_list(cx: &mut TestAppContext) {
    let (app, _, cx) = open(cx, OLD, Page::Mic);
    cx.simulate_resize(size(px(1896.), px(1000.)));
    cx.run_until_parked();
    app.update(cx, |app, cx| {
        for name in ["Late night", "Meetings", "Podcast"] {
            app.presets.insert(name.into(), Preset::default());
        }
        app.base = Some("Meetings".into());
        crate::tune_view::begin(app);
        app.state.tune = Some(Tune::Done(TuneReport { findings: vec![], can_undo: true }));
        cx.notify();
    });
    cx.run_until_parked();
    for old in [false, true] {
        app.update(cx, |app, cx| {
            app.kept = old.then(|| app.whole());
            cx.notify();
        });
        cx.run_until_parked();
        assert_eq!(cx.debug_bounds("chosen-description").unwrap().size.height, px(18.));
    }
}
