//! Feed the ordinary window events, without opening a microphone, changing gain or starting playback.
use super::*;
use xdm100_core::ipc::{Aside, CallActivity, ListenerStatus};

fn idle(app: &Entity<MicApp>, cx: &mut VisualTestContext) -> State {
    let mut state = app.read_with(cx, |app, _| app.state.clone());
    state.call_activity = CallActivity::Idle;
    tell(app, cx, Event::State(state.clone()));
    state
}

fn past(app: &Entity<MicApp>, cx: &mut VisualTestContext) {
    tell(
        app,
        cx,
        Event::PastCalls(vec![PastCall {
            app: "Teams".into(),
            started_unix: 42,
            name: "Monday catch-up".into(),
            secs: 100.,
            talk: talk(),
            ..PastCall::default()
        }]),
    );
}

fn readings(app: &Entity<MicApp>, cx: &mut VisualTestContext, start: Instant, ticks: std::ops::RangeInclusive<u64>) {
    speak(app, cx, start, ticks, 0.16);
}

fn speak(
    app: &Entity<MicApp>,
    cx: &mut VisualTestContext,
    start: Instant,
    ticks: std::ops::RangeInclusive<u64>,
    high: f32,
) {
    feed(app, cx, start, ticks, high, |_| [0.; 2]);
}

fn feed(
    app: &Entity<MicApp>,
    cx: &mut VisualTestContext,
    start: Instant,
    ticks: std::ops::RangeInclusive<u64>,
    high: f32,
    pair: impl Fn(f32) -> [f32; 2],
) {
    app.update(cx, |app, cx| {
        for i in ticks {
            let output = if i < 40 {
                0.001
            } else if i % 12 < 4 {
                0.01
            } else if i % 30 >= 4 {
                high * 0.7
            } else {
                high
            };
            let at = start + Duration::from_millis(i * 50);
            let mut meters = Meters {
                output,
                ..Meters::default()
            };
            meters.studio.peaks = pair(output);
            app.receive(Update::Meters(Box::new(meters), at), cx);
        }
    });
    cx.run_until_parked();
}

fn labels(cx: &mut VisualTestContext) -> String {
    cx.update(|window, _| window.debug_a11y_tree_json().expect("screen reader tree"))
}

// AT-SPI gets a Label's accessible name from its value. A search of all the
// fields in the debug tree also matches text a screen reader cannot read.
fn assert_readable_label(cx: &mut VisualTestContext, expected: &str) {
    let tree: serde_json::Value = serde_json::from_str(&labels(cx)).unwrap();
    let found = tree["nodes"].as_object().unwrap().values().any(|node| {
        let aria = &node["aria"];
        aria["role"] == "Label" && aria["value"].as_str().is_some_and(|text| text.contains(expected))
    });
    assert!(found, "missing accessible label for {expected}");
}

#[gpui::test]
fn a_quiet_ending_has_a_time_range_and_a_read_only_route_to_studio(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Calls);
    cx.simulate_accessibility_activation();
    let mut state = idle(&app, cx);
    state.studio.on = true;
    state.studio.steady.on = true;
    state.calls.preset = Some("Clean".into());
    tell(&app, cx, Event::State(state.clone()));
    past(&app, cx);
    assert!(on_screen(cx, "ready-preset"));
    let summary = "Your call preset “Clean”. Studio turns off.";
    assert_readable_label(cx, summary);
    click(cx, "level-check");
    assert_readable_label(cx, summary);
    click(cx, "level-start");
    let start = Instant::now();
    feed(&app, cx, start, 1..=115, 0.16, |v| [v, v]);
    feed(&app, cx, start, 116..=161, 0.16, |v| [v, v * 0.25]);
    let tree = labels(cx);
    for text in [
        "Quieter at the end",
        "After Studio, the end was about 12 dB quieter than the start",
        "Ending highlighted from",
        "Before Studio, room",
        "ending -19 dB",
        "ending -31 dB",
        "Studio turns off",
    ] {
        assert!(tree.contains(text), "missing {text}");
    }
    assert!(!tree.contains("Good level after Studio"));
    click(cx, "level-review");
    assert!(on_screen(cx, "call-sound"));
    click(cx, "call-settings-close");
    assert!(labels(cx).contains("Quieter at the end"));
    assert!(requests(&sent).is_empty());
    click(cx, "level-sound");
    app.read_with(cx, |app, _| {
        assert_eq!(app.state, state);
        assert_eq!(app.step, Step::Steady);
    });
    assert!(requests(&sent).iter().all(|r| matches!(r, Request::Spectrum(_))));
    assert!(sent.gain.try_iter().next().is_none());
}

#[gpui::test]
fn call_presets_follow_the_saved_settings_and_never_apply_them(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Calls);
    cx.simulate_accessibility_activation();
    let mut state = idle(&app, cx);
    assert!(!on_screen(cx, "level-preset"));
    state.calls.preset = Some("Clean".into());
    tell(&app, cx, Event::State(state.clone()));
    assert!(labels(cx).contains("Matches current settings"));
    state.calls.preset = Some("No typing noise".into());
    tell(&app, cx, Event::State(state.clone()));
    assert!(labels(cx).contains("Mic settings change and Studio turns on"));
    state.calls.preset = Some("Work calls".into());
    tell(&app, cx, Event::State(state.clone()));
    assert!(labels(cx).contains("Your call preset “Work calls”. Preset missing."));

    // An older preset that only stores the mic leaves Studio alone.
    app.update(cx, |app, _| {
        app.presets.insert("Work calls".into(), Preset::default());
    });
    state.studio.on = true;
    state.studio.clean.on = true;
    tell(&app, cx, Event::State(state.clone()));
    assert!(labels(cx).contains("Matches current settings"));
    state.settings.sound.toggle(Effect::Compressor);
    tell(&app, cx, Event::State(state.clone()));
    assert!(labels(cx).contains("Mic settings change"));
    state.own = Some(Preset::default());
    tell(&app, cx, Event::State(state.clone()));
    assert!(labels(cx).contains("The call ends this preview"));
    state.calls.apps.clear();
    tell(&app, cx, Event::State(state.clone()));
    assert!(labels(cx).contains("Your call preset “Work calls”. No call apps selected."));
    assert_eq!(app.read_with(cx, |app, _| app.state.clone()), state);
    assert!(requests(&sent).is_empty());
    assert!(sent.gain.try_iter().next().is_none());
}

#[gpui::test]
fn studio_comparison_uses_one_line_and_opens_the_active_step_without_writes(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Calls);
    cx.simulate_accessibility_activation();
    let mut state = idle(&app, cx);
    state.studio.on = true;
    state.studio.steady.on = true;
    state.aside = Some(Aside::On);
    tell(&app, cx, Event::State(state.clone()));
    past(&app, cx);
    click(cx, "level-check");
    assert!(labels(cx).contains("The mic stays private"));
    click(cx, "level-start");
    feed(&app, cx, Instant::now(), 1..=161, 0.16, |v| [v * 0.5, v * 0.05]);
    let tree = labels(cx);
    for text in [
        "Quiet after Studio",
        "20 dB quieter",
        "Before Studio, room < -66 dB, your line -25 dB, peak -22 dB",
        "After Studio, room < -66 dB, your line -45 dB, peak -42 dB",
        "Mic peak  -16 dB",
    ] {
        assert!(tree.contains(text), "missing {text}");
    }
    assert!(!tree.contains("Good mic level"));
    click(cx, "level-sound");
    app.read_with(cx, |app, _| {
        assert_eq!(app.state, state);
        assert_eq!(app.page, Page::Mic);
        assert_eq!(app.step, Step::Steady);
    });
    assert!(requests(&sent).iter().all(|r| matches!(r, Request::Spectrum(_))));
    assert!(sent.gain.try_iter().next().is_none());
}

#[gpui::test]
fn studio_changes_invalidate_the_measurement_and_missing_readings_are_not_silence(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Calls);
    cx.simulate_accessibility_activation();
    let mut state = idle(&app, cx);
    state.studio.on = true;
    tell(&app, cx, Event::State(state.clone()));
    // The master switch alone leaves the plain check in place.
    assert!(labels(cx).contains("before Studio sound"));
    click(cx, "level-start");
    readings(&app, cx, Instant::now(), 1..=60);
    state.studio.clean.on = true;
    tell(&app, cx, Event::State(state.clone()));
    assert!(labels(cx).contains("Studio changed"));
    click(cx, "level-start");
    readings(&app, cx, Instant::now(), 1..=161);
    assert!(labels(cx).contains("Studio level unavailable") && !on_screen(cx, "level-studio"));
    click(cx, "level-start");
    feed(&app, cx, Instant::now(), 1..=161, 0.16, |v| [v, 0.]);
    let tree = labels(cx);
    assert!(tree.contains("fell below -66 dB") && !tree.contains("dB quieter"));
    state.studio.clean.amount = 32.;
    tell(&app, cx, Event::State(state.clone()));
    assert!(!on_screen(cx, "level-result") && !on_screen(cx, "level-studio"));
    click(cx, "level-start");
    feed(&app, cx, Instant::now(), 1..=161, 0.16, |v| [v, v]);
    assert!(labels(cx).contains("Good level after Studio") && on_screen(cx, "level-studio"));
    click(cx, "level-start");
    assert!(!on_screen(cx, "level-studio"));
    state.aside = Some(Aside::On);
    tell(&app, cx, Event::State(state.clone()));
    assert!(labels(cx).contains("Mic privacy changed") && !on_screen(cx, "level-room"));
    click(cx, "level-start");
    state.studio.on = false;
    tell(&app, cx, Event::State(state));
    assert!(labels(cx).contains("Studio changed") && !on_screen(cx, "level-room"));
    assert_eq!(requests(&sent), []);
    assert!(sent.gain.try_iter().next().is_none());
}

#[gpui::test]
fn level_check_status_and_advice_are_accessible(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Calls);
    cx.simulate_accessibility_activation();
    let state = idle(&app, cx);
    past(&app, cx);
    let mut muted = state.clone();
    muted.mic.as_mut().unwrap().muted = true;
    tell(&app, cx, Event::State(muted));
    let tree = labels(cx);
    assert!(tree.contains("Mic muted") && !tree.contains("Ready for a call"));
    click(cx, "level-check");
    assert!(labels(cx).contains("Unmute it when"));
    let mut joining = state.clone();
    joining.mic.as_mut().unwrap().muted = true;
    joining.call_activity = CallActivity::Pending;
    tell(&app, cx, Event::State(joining));
    let tree = labels(cx);
    assert!(tree.contains("A call may be using the mic") && !tree.contains("Unmute it when"));
    click(cx, "level-close");
    tell(
        &app,
        cx,
        Event::State(State {
            mic: None,
            ..state.clone()
        }),
    );
    assert!(labels(cx).contains("No XDM-100"));
    tell(&app, cx, Event::State(state));
    click(cx, "level-check");
    assert_readable_label(cx, "before Studio sound");
    click(cx, "level-start");
    assert!(labels(cx).contains("Stay quiet"));
    let start = Instant::now();
    speak(&app, cx, start, 1..=70, 0.96);
    assert!(labels(cx).contains("Can you hear me clearly"));
    speak(&app, cx, start, 71..=161, 0.96);
    let tree = labels(cx);
    assert!(tree.contains("Peaks near the limit") && tree.contains("Room  -60 dB") && tree.contains("Open Sound"));
    assert!(tree.contains("Peak  0 dB"));
    click(cx, "level-sound");
    app.read_with(cx, |app, _| {
        assert!(app.level_check.is_none());
        assert_eq!(app.page, Page::Mic);
        assert_eq!(app.sound_of, Source::Xdm100);
    });
    assert!(requests(&sent).iter().all(|r| matches!(r, Request::Spectrum(_))));
    assert!(sent.gain.try_iter().next().is_none());
}

#[gpui::test]
fn level_check_uses_the_meter_only_and_retries_from_silence(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Calls);
    let state = idle(&app, cx);
    past(&app, cx);
    click(cx, "level-check");
    assert!(on_screen(cx, "level-start") && !on_screen(cx, "level-room"));
    click(cx, "level-start");
    let start = Instant::now();
    readings(&app, cx, start, 1..=22);
    assert!(on_screen(cx, "level-room"));
    readings(&app, cx, start, 23..=100);
    assert!(on_screen(cx, "level-read") && !on_screen(cx, "level-room"));
    readings(&app, cx, start, 101..=161);
    assert!(on_screen(cx, "level-result") && on_screen(cx, "level-start"));
    click(cx, "level-start");
    assert!(on_screen(cx, "level-room") && !on_screen(cx, "level-result"));
    click(cx, "level-close");
    assert!(!on_screen(cx, "level-check-panel") && on_screen(cx, "level-check"));
    assert_eq!(requests(&sent), []);
    assert!(sent.gain.try_iter().next().is_none());
    app.read_with(cx, |app, _| assert_eq!(app.state, state));
}

#[gpui::test]
fn level_check_waits_for_call_and_listener_checks_and_never_unmutes(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Calls);
    let safe = idle(&app, cx);
    let listener = Listener {
        id: 3,
        name: "Browser".into(),
        hears: Hears::Xdm100,
        plain: false,
    };
    for bad in [
        State {
            mic: None,
            ..safe.clone()
        },
        State {
            mic: Some(MicState {
                firmware: OLD,
                muted: true,
            }),
            ..safe.clone()
        },
        State {
            call_activity: CallActivity::Unavailable,
            ..safe.clone()
        },
        State {
            call_activity: CallActivity::Pending,
            ..safe.clone()
        },
        State {
            call_activity: CallActivity::Active,
            ..safe.clone()
        },
        State {
            listener_status: ListenerStatus::Checking,
            ..safe.clone()
        },
        State {
            listener_status: ListenerStatus::Unavailable,
            ..safe.clone()
        },
        State {
            listeners: vec![listener.clone()],
            ..safe.clone()
        },
        State {
            aside: Some(Aside::Starting),
            ..safe.clone()
        },
        State {
            aside: Some(Aside::On),
            listeners: vec![Listener {
                plain: true,
                ..listener.clone()
            }],
            ..safe.clone()
        },
        State {
            aside: Some(Aside::On),
            listeners: vec![Listener {
                hears: Hears::Other("Webcam".into()),
                ..listener.clone()
            }],
            ..safe.clone()
        },
        State {
            words: WordsState {
                dictation: Dictation::Starting,
                ..WordsState::default()
            },
            ..safe.clone()
        },
        State {
            recorder: xdm100_core::recording::RecorderState {
                recording: true,
                ..Default::default()
            },
            ..safe.clone()
        },
        State {
            recorder: xdm100_core::recording::RecorderState {
                playing: Some("Library clip".into()),
                ..Default::default()
            },
            ..safe.clone()
        },
        State {
            check: Some(CheckState::default()),
            ..safe.clone()
        },
        State {
            tune: Some(Tune::Quiet { left: 3. }),
            ..safe.clone()
        },
        State {
            tune: Some(Tune::Speak { heard: 0.2 }),
            ..safe.clone()
        },
        State {
            pad_status: [(
                1,
                xdm100_core::mixer::PadStatus {
                    preview: true,
                    ..Default::default()
                },
            )]
            .into(),
            ..safe.clone()
        },
        State {
            compare: CompareState {
                recording: Some(1.0),
                ..Default::default()
            },
            ..safe.clone()
        },
    ] {
        tell(&app, cx, Event::State(bad));
        assert!(!on_screen(cx, "level-start"));
        click(cx, "level-blocked");
        assert!(!on_screen(cx, "level-room"));
    }
    tell(
        &app,
        cx,
        Event::State(State {
            aside: Some(Aside::On),
            listeners: vec![listener],
            ..safe
        }),
    );
    click(cx, "level-start");
    assert!(on_screen(cx, "level-room"));
    click(cx, "level-close");
    app.read_with(cx, |app, _| assert!(app.private()));
    assert_eq!(requests(&sent), []);
}

#[gpui::test]
fn level_check_drops_the_prompt_before_a_call_is_confirmed(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Calls);
    let state = idle(&app, cx);
    click(cx, "level-start");
    readings(&app, cx, Instant::now(), 1..=65);
    assert!(on_screen(cx, "level-read"));
    tell(
        &app,
        cx,
        Event::State(State {
            call_activity: CallActivity::Pending,
            ..state.clone()
        }),
    );
    assert!(on_screen(cx, "level-blocked") && !on_screen(cx, "level-read"));
    tell(&app, cx, Event::State(state));
    assert!(on_screen(cx, "level-start") && !on_screen(cx, "level-read"));
    click(cx, "level-start");
    tell(
        &app,
        cx,
        Event::Call(Some(Call {
            app: "Teams".into(),
            ..Call::default()
        })),
    );
    assert!(on_screen(cx, "call-timeline") && !on_screen(cx, "level-check-panel"));
    tell(&app, cx, Event::Call(None));
    assert!(!on_screen(cx, "level-room"));
    assert_eq!(requests(&sent), []);
}

#[gpui::test]
fn playback_between_frames_invalidates_the_level_check(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Calls);
    idle(&app, cx);
    for meters in [
        Meters {
            compare: Some(0.1),
            ..Meters::default()
        },
        Meters {
            check: Some(0.1),
            ..Meters::default()
        },
        Meters {
            taste: Some(0.1),
            ..Meters::default()
        },
    ] {
        click(cx, "level-start");
        let start = Instant::now();
        readings(&app, cx, start, 1..=58);
        app.update(cx, |app, cx| {
            app.receive(Update::Meters(Box::new(meters), start + Duration::from_secs(3)), cx);
            app.receive(Update::Meters(Box::default(), start + Duration::from_millis(3050)), cx);
        });
        readings(&app, cx, start, 62..=161);
        assert!(on_screen(cx, "level-start") && !on_screen(cx, "level-result"));
    }
    assert_eq!(requests(&sent), []);
}

#[gpui::test]
fn level_check_requires_a_fresh_run_after_interruptions(cx: &mut TestAppContext) {
    let (app, _, cx) = open(cx, OLD, Page::Calls);
    let state = idle(&app, cx);
    click(cx, "level-start");
    readings(&app, cx, Instant::now(), 1..=55);
    tell(
        &app,
        cx,
        Event::State(State {
            mic: None,
            ..state.clone()
        }),
    );
    tell(&app, cx, Event::State(state.clone()));
    assert!(!on_screen(cx, "level-read"));
    click(cx, "level-start");
    readings(&app, cx, Instant::now(), 40..=161);
    assert!(!on_screen(cx, "level-result") && on_screen(cx, "level-start"));
    click(cx, "level-start");
    let mut changed = state.clone();
    if !changed.settings.sound.enabled.remove(&Effect::Gate) {
        changed.settings.sound.enabled.insert(Effect::Gate);
    }
    tell(&app, cx, Event::State(changed));
    assert!(!on_screen(cx, "level-room"));
    click(cx, "level-start");
    readings(&app, cx, Instant::now(), 1..=161);
    assert!(on_screen(cx, "level-result"));
    app.update(cx, |app, cx| app.receive(Update::Gain(Some(33.)), cx));
    cx.run_until_parked();
    assert!(!on_screen(cx, "level-result"));
    click(cx, "level-start");
    app.update(cx, |app, cx| app.open_page(Page::Mic, cx));
    app.update(cx, |app, cx| app.open_page(Page::Calls, cx));
    cx.run_until_parked();
    assert!(!on_screen(cx, "level-room"));
    click(cx, "level-start");
    app.update(cx, |app, cx| app.receive(Update::Connected(false), cx));
    cx.run_until_parked();
    assert!(on_screen(cx, "calls-waiting") && !on_screen(cx, "level-room"));
    app.read_with(cx, |app, _| assert!(app.level_check.is_none()));
}

#[gpui::test]
fn level_check_is_reachable_with_or_without_call_history(cx: &mut TestAppContext) {
    let (app, _, cx) = open(cx, OLD, Page::Calls);
    let plain = idle(&app, cx);
    let mut studio = plain.clone();
    studio.studio.on = true;
    studio.studio.clean.on = true;
    studio.calls.preset = Some("Meetings 🎧 ".repeat(12));
    for (width, height) in [
        (760., 540.),
        (1100., 650.),
        (1280., 800.),
        (1896., 1000.),
        (2196., 1648.),
        (3052., 1648.),
    ] {
        cx.simulate_resize(size(px(width), px(height)));
        let visible = |cx: &mut VisualTestContext, id| {
            let bounds = cx.debug_bounds(id).expect(id);
            assert!(
                bounds.top() >= px(0.)
                    && bounds.bottom() <= px(height)
                    && bounds.left() >= px(0.)
                    && bounds.right() <= px(width),
                "{id} at {width} by {height}: {bounds:?}"
            );
        };
        tell(&app, cx, Event::PastCalls(Vec::new()));
        visible(cx, "level-start");
        past(&app, cx);
        visible(cx, "level-check");
        click(cx, "level-check");
        visible(cx, "level-start");
        click(cx, "level-start");
        let start = Instant::now();
        readings(&app, cx, start, 1..=70);
        visible(cx, "level-read");
        visible(cx, "level-graph");
        visible(cx, "level-close");
        readings(&app, cx, start, 71..=161);
        visible(cx, "level-result");
        visible(cx, "level-graph");
        visible(cx, "level-start");
        tell(&app, cx, Event::State(studio.clone()));
        click(cx, "level-start");
        feed(&app, cx, Instant::now(), 1..=161, 0.16, |v| [v, v * 0.1]);
        for id in [
            "level-result",
            "level-graph",
            "level-studio",
            "level-scope",
            "level-preset",
            "level-sound",
            "level-start",
            "level-close",
        ] {
            visible(cx, id);
        }
        click(cx, "level-start");
        let start = Instant::now();
        feed(&app, cx, start, 1..=115, 0.16, |v| [v, v]);
        feed(&app, cx, start, 116..=161, 0.16, |v| [v, v * 0.25]);
        for id in [
            "level-result",
            "level-graph",
            "level-preset",
            "level-review",
            "level-scope",
            "level-sound",
        ] {
            visible(cx, id);
        }
        click(cx, "level-review");
        visible(cx, "call-sound");
        visible(cx, "call-settings-close");
        // The selector can be inside the window but clipped by the history column.
        let selector = cx.debug_bounds("call-sound").unwrap();
        let close = cx.debug_bounds("call-settings-close").unwrap();
        assert!(
            selector.right() <= close.right(),
            "clipped preset at {width}: {selector:?} {close:?}"
        );
        click(cx, "call-settings-close");
        visible(cx, "level-result");
        click(cx, "level-close");
        visible(cx, "ready-preset");
        tell(&app, cx, Event::State(plain.clone()));
        assert!(!on_screen(cx, "ready-preset"));
    }
}

#[gpui::test]
fn level_check_is_searchable_but_find_does_not_start_it(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Mixer);
    idle(&app, cx);
    past(&app, cx);
    cx.simulate_keystrokes("ctrl-k");
    cx.simulate_input("check my level");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(on_screen(cx, "level-start") && !on_screen(cx, "level-room"));
    app.read_with(cx, |app, _| assert_eq!(app.page, Page::Calls));
    assert!(requests(&sent).iter().all(|r| matches!(
        r,
        Request::ListCalls | Request::ListRecordings | Request::Spectrum(_) | Request::FindSaid(_)
    )));
}

fn desk_sound(app: &Entity<MicApp>, cx: &mut VisualTestContext, peak: f32) {
    desk_sound_with_studio(app, cx, peak, 0.1);
}

fn desk_sound_with_studio(app: &Entity<MicApp>, cx: &mut VisualTestContext, peak: f32, factor: f32) {
    click(cx, "desk-measure");
    assert!(on_screen(cx, "desk-progress"));
    app.update(cx, |app, cx| {
        let start = Instant::now();
        for i in 1u64..=101 {
            let output = if i.is_multiple_of(5) { peak } else { 0.001 };
            let at = start + Duration::from_millis(i * 50);
            let mut meters = Meters {
                output,
                ..Meters::default()
            };
            meters.studio.peaks = [output, output * factor];
            app.receive(Update::Meters(Box::new(meters), at), cx);
        }
    });
    cx.run_until_parked();
}

#[gpui::test]
fn desk_test_compares_two_sounds_and_two_positions_without_audio_or_edits(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Calls);
    cx.simulate_accessibility_activation();
    let mut state = idle(&app, cx);
    state.studio.on = true;
    state.studio.clean.on = true;
    tell(&app, cx, Event::State(state.clone()));
    past(&app, cx);
    click(cx, "level-check");
    click(cx, "level-start");
    feed(&app, cx, Instant::now(), 1..=161, 0.16, |v| [v, v]);
    click(cx, "desk-open");
    assert!(on_screen(cx, "desk-measure") && !on_screen(cx, "desk-start"));
    // The typing exercise must not append its keys to an unfinished call name.
    click(cx, "call-name-edit");
    cx.simulate_input("Friday review");
    click(cx, "desk-measure");
    cx.simulate_keystrokes("a s d f space j k l 1 2 m");
    assert!(on_screen(cx, "desk-progress"));
    app.read_with(cx, |app, _| {
        assert_eq!(app.naming_call, Some((42, "Friday review".into())))
    });
    click(cx, "desk-cancel");
    assert!(!on_screen(cx, "desk-plot"));

    desk_sound(&app, cx, 0.02);
    let tree = labels(cx);
    assert!(tree.contains("Position A, Mic. Typing -34.0 dB") && tree.contains("Position A, Studio. Typing -54.0 dB"));
    assert!(tree.contains("15 dB above typing"));
    assert!(tree.contains("test speakers here first"));
    click(cx, "desk-source-1");
    assert!(labels(cx).contains("Play some speech"));
    assert!(!on_screen(cx, "desk-plot") && !on_screen(cx, "desk-move"));
    desk_sound(&app, cx, 0.04);
    assert!(labels(cx).contains("Speakers -28.0 dB"));
    assert!(!labels(cx).contains("here first"));
    click(cx, "desk-move");
    assert!(labels(cx).contains("Move the boom"));
    click(cx, "desk-start");
    feed(&app, cx, Instant::now(), 1..=161, 0.16, |v| [v, v]);
    assert!(labels(cx).contains("Replay the same clip"));
    desk_sound(&app, cx, 0.02);
    let tree = labels(cx);
    assert!(
        tree.contains("B improved the voice gap by 6 dB") && tree.contains("Position B, Studio. Speakers -54.0 dB")
    );
    assert!(tree.contains("speaker sound was 6 dB quieter") && tree.contains("test typing at B too"));
    assert_readable_label(cx, "After Studio, B’s voice gap was 6 dB larger");
    click(cx, "desk-source-0");
    assert!(!labels(cx).contains("Position B, Studio."));
    desk_sound(&app, cx, 0.02);
    assert!(labels(cx).contains("within 2 dB"));
    desk_sound(&app, cx, 0.01);
    assert!(labels(cx).contains("B for both typing and speakers"));
    assert!(!labels(cx).contains("at B too"));
    desk_sound(&app, cx, 0.04);
    assert!(labels(cx).contains("A for typing, B for speakers"));
    assert_readable_label(cx, "After Studio, A’s voice gap was 6 dB larger");
    click(cx, "desk-source-1");
    assert!(labels(cx).contains("A for typing, B for speakers"));
    desk_sound(&app, cx, 0.08);
    assert!(labels(cx).contains("A for both typing and speakers"));
    // A five-decibel change in the processed column can be meter timing alone.
    desk_sound_with_studio(&app, cx, 0.02, 0.112);
    assert_readable_label(cx, "Too close to call");
    assert!(!labels(cx).contains("dB larger"));
    desk_sound_with_studio(&app, cx, 0.02, 1.);
    assert_readable_label(cx, "After Studio, A’s voice gap was 14 dB larger");
    desk_sound_with_studio(&app, cx, 0.02, 0.);
    assert_readable_label(cx, "the Studio gap is a minimum");
    let tree = labels(cx);
    assert!(tree.contains("voice gap ≥ 47 dB") && !tree.contains("dB larger"));
    desk_sound(&app, cx, 0.001);
    assert!(labels(cx).contains("previous result is still shown"));
    click(cx, "desk-back");
    assert!(!labels(cx).contains("Position B"));
    click(cx, "desk-close");
    assert!(on_screen(cx, "desk-open") && !on_screen(cx, "desk-test"));
    assert_eq!(requests(&sent), []);
    assert!(sent.gain.try_iter().next().is_none());
    app.read_with(cx, |app, _| assert_eq!(app.state, state));
}

#[gpui::test]
fn desk_test_can_compare_clear_mic_readings_when_studio_has_a_problem(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Calls);
    cx.simulate_accessibility_activation();
    let mut state = idle(&app, cx);
    state.studio.on = true;
    state.studio.clean.on = true;
    tell(&app, cx, Event::State(state));
    past(&app, cx);
    click(cx, "desk-open");
    click(cx, "desk-start");
    feed(&app, cx, Instant::now(), 1..=161, 0.04, |v| [v, v]);
    assert!(on_screen(cx, "desk-start") && !on_screen(cx, "desk-measure"));
    click(cx, "desk-start");
    feed(&app, cx, Instant::now(), 1..=161, 0.16, |v| [v, v]);
    desk_sound(&app, cx, 0.04);
    click(cx, "desk-move");
    for (factor, floor, warning) in [
        (4., 0., "Loud after Studio at B"),
        (0.1, 0., "Quiet after Studio at B"),
        (1., 0.06, "Room too loud after Studio at B"),
    ] {
        click(cx, "desk-start");
        feed(&app, cx, Instant::now(), 1..=161, 0.16, |v| {
            [v, (v * factor).max(floor)]
        });
        assert_readable_label(cx, warning);
        desk_sound(&app, cx, 0.02);
        assert_readable_label(cx, warning);
        let tree = labels(cx);
        assert!(tree.contains("B improved the voice gap by 6 dB") && tree.contains("Position A, Studio."));
        assert!(tree.contains("Position B, Mic.") && !tree.contains("Position B, Studio."));
        assert!(!tree.contains("dB larger") && !tree.contains("unavailable"));
        click(cx, "desk-move");
    }
    assert_eq!(requests(&sent), []);
    assert!(sent.gain.try_iter().next().is_none());
}

#[gpui::test]
fn desk_test_drops_both_positions_on_an_interruption(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Calls);
    cx.simulate_accessibility_activation();
    let state = idle(&app, cx);
    let pending = State {
        call_activity: CallActivity::Pending,
        ..state.clone()
    };
    tell(&app, cx, Event::State(pending.clone()));
    past(&app, cx);
    click(cx, "desk-open");
    assert!(!on_screen(cx, "desk-start") && labels(cx).contains("A call may be using the mic"));
    tell(&app, cx, Event::State(state.clone()));
    click(cx, "desk-start");
    readings(&app, cx, Instant::now(), 1..=161);
    desk_sound(&app, cx, 0.02);
    click(cx, "desk-move");
    click(cx, "desk-start");
    readings(&app, cx, Instant::now(), 1..=161);
    click(cx, "desk-measure");
    tell(&app, cx, Event::State(pending));
    assert!(!on_screen(cx, "desk-progress") && !on_screen(cx, "desk-start"));
    tell(&app, cx, Event::State(state.clone()));
    assert!(on_screen(cx, "desk-start") && !on_screen(cx, "desk-plot") && !on_screen(cx, "desk-back"));
    click(cx, "desk-start");
    readings(&app, cx, Instant::now(), 1..=161);
    desk_sound(&app, cx, 0.02);
    app.update(cx, |app, cx| app.receive(Update::Gain(Some(31.)), cx));
    cx.run_until_parked();
    assert!(!on_screen(cx, "desk-plot") && labels(cx).contains("gain changed"));
    click(cx, "desk-start");
    readings(&app, cx, Instant::now(), 1..=161);
    click(cx, "desk-measure");
    let mut changed = state;
    changed.studio.on = true;
    changed.studio.clean.on = true;
    tell(&app, cx, Event::State(changed));
    assert!(on_screen(cx, "desk-start") && !on_screen(cx, "desk-progress"));
    assert!(labels(cx).contains("Studio changed"));
    tell(&app, cx, Event::Call(Some(Call::default())));
    assert!(!on_screen(cx, "desk-test"));
    assert_eq!(requests(&sent), []);
}

#[gpui::test]
fn desk_test_opens_from_find_and_keeps_the_comparison_visible(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Mixer);
    let mut state = idle(&app, cx);
    state.studio.on = true;
    state.studio.clean.on = true;
    state.calls.preset = Some("A long work meetings sound 🎧 ".repeat(6));
    tell(&app, cx, Event::State(state));
    cx.simulate_keystrokes("ctrl-k");
    cx.simulate_input("desk test");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(on_screen(cx, "desk-start") && !on_screen(cx, "level-room"));
    assert!(on_screen(cx, "desk-placement"));
    cx.simulate_resize(size(px(1100.), px(650.)));
    let selector = cx.debug_bounds("call-sound").unwrap();
    assert!(
        selector.bottom() <= px(634.),
        "clipped preset in empty history: {selector:?}"
    );
    click(cx, "desk-start");
    feed(&app, cx, Instant::now(), 1..=161, 0.16, |v| [v, v]);
    desk_sound(&app, cx, 0.02);
    click(cx, "desk-move");
    click(cx, "desk-start");
    feed(&app, cx, Instant::now(), 1..=161, 0.16, |v| [v, v]);
    desk_sound(&app, cx, 0.01);
    for history in [false, true] {
        if history {
            past(&app, cx);
        }
        for (width, height) in [
            (760., 540.),
            (1100., 650.),
            (1280., 800.),
            (1896., 1000.),
            (2196., 1648.),
            (3052., 1648.),
        ] {
            cx.simulate_resize(size(px(width), px(height)));
            for id in [
                "desk-measure",
                "desk-result",
                "desk-plot",
                "desk-back",
                "desk-move",
                "desk-close",
                "level-preset",
                "level-scope",
            ] {
                let bounds = cx.debug_bounds(id).expect(id);
                assert!(
                    bounds.top() >= px(0.)
                        && bounds.bottom() <= px(height)
                        && bounds.left() >= px(0.)
                        && bounds.right() <= px(width),
                    "{id} at {width} by {height}: {bounds:?}"
                );
            }
        }
    }
    assert!(requests(&sent).iter().all(|r| matches!(
        r,
        Request::ListCalls | Request::ListRecordings | Request::Spectrum(_) | Request::FindSaid(_)
    )));
}
