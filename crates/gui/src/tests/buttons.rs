//! The buttons no other test presses, so that each is known to reach the service or the page.
use super::*;
use xdm100_core::{
    ipc::AudioDevice,
    mixer::{Play, PadSound, Voice},
    recording::{ExportFormat, Marker},
    words::{Passage, TextFormat},
};

/// What pad A1 does now.
fn first_pad(app: &Entity<MicApp>, cx: &mut VisualTestContext) -> PadAction {
    app.read_with(cx, |app, _| app.pads[&0].action.clone())
}

fn library<'a>(cx: &'a mut TestAppContext, names: &[&str]) -> (Entity<MicApp>, Sent, &'a mut VisualTestContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Recordings);
    tell(&app, cx, Event::Recordings(names.iter().zip(1..).map(|(name, at)| recording(name, at)).collect()));
    requests(&sent);
    (app, sent, cx)
}

fn copied(cx: &mut VisualTestContext) -> String {
    cx.read_from_clipboard().and_then(|c| c.text()).unwrap_or_default()
}

#[gpui::test]
fn everything_said_is_cleared_and_the_commands_are_copied(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Dictation);
    words_state(&app, cx, |w| {
        w.model = Model::Ready;
        (w.last_at, w.last_words) = (50, "One wrod here.".into());
        w.earlier = vec![Passage { at: 20, text: "Earlier.".into() }];
    });
    assert!(on_screen(cx, "copy-command") && on_screen(cx, "term"), "a page with room to spare keeps them open");
    words_state(&app, cx, |w| w.earlier = (20..24).map(|at| Passage { at, text: "Earlier.".into() }).collect());
    assert!(!on_screen(cx, "copy-command") && !on_screen(cx, "term"), "folded once much was dictated");
    click(cx, "shortcut");
    click(cx, "copy-command");
    assert_eq!(copied(cx), "xdm100d dictate toggle");
    click(cx, "fix-last");
    click(cx, "word-1");
    cx.simulate_input("word");
    click(cx, "mend-yes");
    assert_eq!(requests(&sent), [Request::SetPassage { at: 50, text: "One word here.".into() }]);
    click(cx, "clear-words");
    assert_eq!(requests(&sent), [Request::ClearWords]);
    click(cx, "names");
    click(cx, "term");
    cx.simulate_input("GPUI");
    click(cx, "add-term");
    assert!(matches!(&requests(&sent)[..], [Request::SetWords(s)] if s.vocabulary == ["GPUI"]));
}

#[gpui::test]
fn the_choices_of_a_sound_pad_are_kept(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Pads);
    app.update(cx, |app, cx| app.load_pad(0, "/music/Intro.wav".into(), cx));
    let sound = PadSound { secs: 10.0, peaks: vec![0.5; 100], failed: None };
    tell(&app, cx, Event::PadSounds([("/music/Intro.wav".into(), sound)].into()));
    click(cx, "pad-play-1");
    click(cx, "pad-repeat");
    click(cx, "pad-resume");
    let PadAction::Sound(sample) = first_pad(&app, cx) else { panic!("a sound") };
    assert_eq!((sample.play, sample.repeat, sample.resume), (Play::Toggle, true, true));
    assert!(matches!(requests(&sent).last(), Some(Request::SetPads(_))));
    click(cx, "clear-pad");
    click(cx, "clear-no");
    app.read_with(cx, |app, _| assert!(app.confirm.is_none() && app.pads.contains_key(&0)));
    click(cx, "stop-pads");
    assert_eq!(requests(&sent), [Request::PadStopAll]);
    click(cx, "pads-to-mixer");
    app.read_with(cx, |app, _| assert!(app.page == Page::Mixer));
}

#[gpui::test]
fn a_pad_becomes_each_kind_and_keeps_its_choices(cx: &mut TestAppContext) {
    let (app, _, cx) = open(cx, OLD, Page::Pads);
    click(cx, "ready-0");
    click(cx, "pad-latch-1");
    assert!(matches!(first_pad(&app, cx), PadAction::Voice { latch: false, .. }));
    click(cx, "pad-kind-2");
    click(cx, "pad-action-2");
    click(cx, "fade-host");
    let PadAction::Mixer { action: MixerAction::Fade { exclude_host, .. }, .. } = first_pad(&app, cx) else {
        panic!("a fade")
    };
    assert!(exclude_host);
    click(cx, "pad-kind-3");
    click(cx, "midi-kind-0");
    click(cx, "midi-channel-more");
    click(cx, "midi-number-less");
    let before = first_pad(&app, cx);
    click(cx, "midi-press");
    click(cx, "midi-release");
    let (PadAction::Midi(before), PadAction::Midi(now)) = (before, first_pad(&app, cx)) else { panic!("MIDI") };
    assert_eq!((now.note, now.channel, now.number), (true, 2, 0));
    assert_eq!((now.on_press, now.on_release), (!before.on_press, !before.on_release));
}

#[gpui::test]
fn a_file_takes_the_place_of_the_bleep_and_the_bleep_comes_back(cx: &mut TestAppContext) {
    let (app, _, cx) = open(cx, OLD, Page::Pads);
    click(cx, "make-sliders-vertical");
    assert!(!on_screen(cx, "censor-bleep"));
    app.update(cx, |app, cx| {
        app.edit_pad(cx, |p| {
            p.action = PadAction::Mixer { action: MixerAction::Censor { file: Some("/music/duck.wav".into()) }, latch: false }
        })
    });
    cx.run_until_parked();
    click(cx, "censor-bleep");
    assert!(matches!(first_pad(&app, cx), PadAction::Mixer { action: MixerAction::Censor { file: None }, .. }));
}

#[gpui::test]
fn the_switches_of_the_mixer_are_kept(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Mixer);
    let before = Mixer::default();
    click(cx, "low-latency");
    assert_eq!(last_mixer(&sent).ultra_low_latency, !before.ultra_low_latency);
    click(cx, "mixer-power");
    assert!(!last_mixer(&sent).enabled);
    click(cx, "mixer-on");
    assert!(last_mixer(&sent).enabled);
    click(cx, "mixer-more");
    click(cx, "mixer-more-0");
    click(cx, "reset-no");
    app.read_with(cx, |app, _| assert!(app.confirm.is_none()));
    assert_eq!(requests(&sent), []);
    click(cx, "mix-recording");
    click(cx, "auto-level");
    assert_eq!(last_mixer(&sent).auto_level, !before.auto_level);
}

#[gpui::test]
fn the_speakers_play_another_mix_on_another_device(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Mixer);
    let device = |name: &str| AudioDevice { name: name.into(), description: format!("The {name}") };
    let mut state = app.read_with(cx, |app, _| app.state.clone());
    state.devices.outputs = vec![device("desk"), device("tv")];
    tell(&app, cx, Event::State(state));
    click(cx, "mix-speakers");
    click(cx, "mix-device");
    click(cx, "mix-device-2");
    assert_eq!(last_mixer(&sent).output(Mix::Monitor).device.as_deref(), Some("tv"));
    click(cx, "mix-hears");
    click(cx, "mix-hears-1");
    let other = last_mixer(&sent).hears.get(&Mix::Monitor).copied();
    assert!(other.is_some_and(|mix| mix != Mix::Monitor), "{other:?}");
}

#[gpui::test]
fn the_library_is_narrowed_by_kind_and_by_name(cx: &mut TestAppContext) {
    let (app, sent, cx) = library(cx, &["Meeting", "Song"]);
    let call = PastCall {
        app: "Teams".into(),
        started_unix: 1,
        secs: 60.0,
        talk: talk(),
        recording: Some("/recordings/Meeting".into()),
        ..PastCall::default()
    };
    tell(&app, cx, Event::PastCalls(vec![call]));
    // The rows of the list, whatever else is on the page.
    let shown = |cx: &mut VisualTestContext| ["recording-0", "recording-1"].map(|id| on_screen(cx, id));
    assert_eq!(shown(cx), [true, true]);
    // "Yours", then "Calls".
    click(cx, "library-kind-1");
    assert_eq!(shown(cx), [false, true]);
    click(cx, "library-kind-2");
    assert_eq!(shown(cx), [true, false]);
    click(cx, "library-kind-0");
    click(cx, "library-search");
    cx.simulate_input("meet");
    cx.run_until_parked();
    assert_eq!(shown(cx), [true, false]);
    requests(&sent);
    click(cx, "library-view-1");
    app.read_with(cx, |app, _| assert!(app.page == Page::Voice));
}

#[gpui::test]
fn a_recording_is_renamed_kept_and_copied_another_way(cx: &mut TestAppContext) {
    let (app, sent, cx) = library(cx, &["one"]);
    cx.simulate_resize(size(px(1896.), px(1600.)));
    cx.run_until_parked();
    click(cx, "rename");
    cx.simulate_input("Two");
    click(cx, "rename-save");
    assert!(matches!(&requests(&sent)[..], [Request::RenameRecording { name, .. }] if name == "Two"));
    click(cx, "delete");
    click(cx, "delete-no");
    app.read_with(cx, |app, _| assert!(app.confirm.is_none()));
    assert_eq!(requests(&sent), []);
    let now = app.read_with(cx, |app, _| app.export_preset);
    click(cx, "export-for");
    click(cx, "export-for-3");
    click(cx, "export-as");
    click(cx, "export-as-2");
    app.read_with(cx, |app, _| {
        assert!(app.export_preset != now);
        assert_eq!(app.export_format, ExportFormat::Wav16);
    });
    // Only a recording that kept the plain voice can be heard with another sound.
    assert!(!on_screen(cx, "try-sound"));
    tell(&app, cx, Event::Recordings(vec![RecordingEntry { voice_file: Some("voice.wav".into()), ..recording("one", 1) }]));
    click(cx, "try-sound");
    app.read_with(cx, |app, _| assert!(app.page == Page::Voice));
}

#[gpui::test]
fn a_moment_is_marked_and_played_from(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Recordings);
    let tracks = app.read_with(cx, |app, _| app.tracks);
    click(cx, "tracks-1");
    app.read_with(cx, |app, _| assert!(app.tracks != tracks));
    let mut state = app.read_with(cx, |app, _| app.state.clone());
    state.recorder.recording = true;
    tell(&app, cx, Event::State(state.clone()));
    requests(&sent);
    click(cx, "marker");
    cx.simulate_input("Good part");
    click(cx, "add-marker");
    assert_eq!(requests(&sent), [Request::RecordMarker("Good part".into())]);
    state.recorder.recording = false;
    tell(&app, cx, Event::State(state));
    let marked = RecordingEntry { markers: vec![Marker { time_secs: 30.0, label: "Good part".into() }], ..recording("one", 1) };
    tell(&app, cx, Event::Recordings(vec![marked]));
    requests(&sent);
    click(cx, "marker-0");
    let made = requests(&sent);
    assert!(made.iter().any(|r| matches!(r, Request::PlayRecording(Some(_)))), "{made:?}");
}

#[gpui::test]
fn a_transcript_is_copied_and_saved(cx: &mut TestAppContext) {
    let (app, sent, cx) = open_transcript(cx);
    click(cx, "copy-transcript");
    assert!(copied(cx).contains("second point"));
    click(cx, "save-transcript");
    click(cx, "save-transcript-1");
    cx.simulate_new_path_selection(|_| Some("/notes/one.srt".into()));
    cx.run_until_parked();
    let made = requests(&sent);
    assert!(
        matches!(&made[..], [Request::SaveCopy { output, source: xdm100_core::ipc::CopySource::Text { format: TextFormat::Srt, .. }, .. }] if output.ends_with("one.srt")),
        "{made:?}"
    );
    click(cx, "cut-pauses");
    let as_edited = app.read_with(cx, |app, _| app.reading.as_edited);
    click(cx, "as-edited");
    app.read_with(cx, |app, _| assert!(app.reading.as_edited != as_edited));
}

#[gpui::test]
fn settings_open_the_update_tool_and_ask_before_the_model_goes(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, Firmware::CURRENT, Page::Firmware);
    app.update(cx, |app, cx| app.receive(checked(true, true), cx));
    words_state(&app, cx, |w| w.model = Model::Ready);
    click(cx, "delete-model");
    click(cx, "delete-model-no");
    app.read_with(cx, |app, _| assert!(app.confirm.is_none()));
    assert_eq!(requests(&sent), []);
    click(cx, "update-tool");
    app.read_with(cx, |app, _| assert!(app.update_tool));
    click(cx, "update-tool");
    app.read_with(cx, |app, _| assert!(!app.update_tool));
    // The path is asked for, and nothing is written when no place is chosen.
    click(cx, "save-log");
    cx.simulate_new_path_selection(|_| None);
    cx.run_until_parked();
    app.read_with(cx, |app, _| assert!(app.problem.is_none()));
}

#[gpui::test]
fn the_top_leads_to_the_mic_and_its_listeners(cx: &mut TestAppContext) {
    let (app, _, cx) = open(cx, OLD, Page::Pads);
    cx.simulate_resize(size(px(1896.), px(3600.)));
    cx.run_until_parked();
    click(cx, "device");
    app.read_with(cx, |app, _| assert!(app.page == Page::Firmware));
    click(cx, "who");
    app.read_with(cx, |app, _| assert!(app.page == Page::Mic && app.step == Step::Out));
    app.update(cx, |app, cx| {
        app.problem = Some("It did not work.".into());
        cx.notify();
    });
    cx.run_until_parked();
    click(cx, "dismiss");
    app.read_with(cx, |app, _| assert!(app.problem.is_none()));
}

#[gpui::test]
fn the_mic_check_plays_the_other_ways(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Mic);
    let mut state = app.read_with(cx, |app, _| app.state.clone());
    state.check = Some(CheckState { phase: CheckPhase::Playing, peaks: vec![90; 40], level_db: Some(-20), ..CheckState::default() });
    tell(&app, cx, Event::State(state));
    click(cx, "check-wave");
    click(cx, "mic-check-again");
    assert_eq!(requests(&sent), [Request::MicCheckReplay, Request::MicCheckReplay]);
    click(cx, "check-call-1");
    assert_eq!(requests(&sent), [Request::MicCheckAsCall(true)]);
}

#[gpui::test]
fn a_set_up_in_a_call_waits_for_a_yes(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Mic);
    let mut state = app.read_with(cx, |app, _| app.state.clone());
    state.listeners = vec![Listener { id: 1, name: "Teams".into(), hears: Hears::Xdm100, plain: false }];
    tell(&app, cx, Event::State(state));
    click(cx, "tune");
    assert_eq!(requests(&sent), [], "it asks first");
    click(cx, "tune-no");
    app.read_with(cx, |app, _| assert!(app.confirm.is_none()));
    click(cx, "tune");
    click(cx, "tune-yes");
    assert!(requests(&sent).contains(&Request::Tune(TuneStep::Start)));
}

#[gpui::test]
fn the_old_sound_is_still_there_after_the_set_up(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Mic);
    let show = |cx: &mut VisualTestContext, tune: Tune| {
        let state = State { tune: Some(tune), ..app.read_with(cx, |app, _| app.state.clone()) };
        tell(&app, cx, Event::State(state));
    };
    click(cx, "tune");
    let old = app.read_with(cx, |app, _| app.studio.clone());
    show(cx, Tune::Speak { heard: 0.3 });
    let fitted = Studio { on: true, ..old.clone() };
    // The service reports the fitted sound with the result, even after the local edit has expired.
    let tune = Some(Tune::Done(TuneReport { findings: vec![], can_undo: true }));
    let state = State { studio: fitted.clone(), tune, ..app.read_with(cx, |app, _| app.state.clone()) };
    tell(&app, cx, Event::State(state));
    // It starts on the old sound, also when nobody listens, and the steps over it say whose they are.
    assert_eq!(last_try(&sent).unwrap().studio.unwrap().on, old.on);
    assert!(on_screen(cx, "which-steps"));
    click(cx, "tune-compare-1");
    assert_eq!(last_try(&sent), None);
    click(cx, "tune-compare-0");
    app.read_with(cx, |app, _| assert!(app.kept.is_some(), "the new sound waits"));
    assert_eq!(last_try(&sent).unwrap().studio.unwrap().on, old.on);
    click(cx, "tune-compare-1");
    app.read_with(cx, |app, _| assert!(app.kept.is_none()));
    assert_eq!(last_try(&sent), None);
    app.read_with(cx, |app, _| assert_eq!(app.studio, fitted));
}

#[gpui::test]
fn a_point_of_the_equaliser_is_picked_by_name_and_its_picture_is_widened(cx: &mut TestAppContext) {
    let (app, _, cx) = open(cx, OLD, Page::Mic);
    app.update(cx, |app, cx| app.edit_studio(cx, |s| (s.on, s.eq.on) = (true, true)));
    show(&app, cx, Step::Equaliser);
    click(cx, "pick-band-3");
    app.read_with(cx, |app, _| assert_eq!(app.band, 3));
    let far = app.read_with(cx, |app, _| app.eq_far);
    click(cx, if far { "eq-reach-0" } else { "eq-reach-1" });
    app.read_with(cx, |app, _| assert!(app.eq_far != far));
}

#[gpui::test]
fn a_second_mic_gets_its_own_steps(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Mic);
    assert!(!on_screen(cx, "which-mic-1"));
    app.update(cx, |app, cx| {
        app.edit_mixer(cx, |m| {
            let mut second = m.channels[0].clone();
            second.source = Source::Mic("alsa_input.laptop".into());
            m.channels.push(second);
        })
    });
    cx.run_until_parked();
    click(cx, "which-mic-1");
    app.read_with(cx, |app, _| assert!(app.sound_of != Source::Xdm100));
    requests(&sent);
    click(cx, "which-mic-0");
    app.read_with(cx, |app, _| assert!(app.sound_of == Source::Xdm100));
}

#[gpui::test]
fn the_effects_are_heard_back_from_their_own_step(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Mic);
    app.update(cx, |app, cx| app.edit_mixer(cx, |m| m.voice = Voice { reverb: Some(Default::default()), ..Voice::default() }));
    show(&app, cx, Step::Effects);
    requests(&sent);
    click(cx, "effects-hear");
    assert_eq!(requests(&sent), [Request::MicCheck(true)]);
}

#[gpui::test]
fn a_column_of_the_trend_opens_its_call(cx: &mut TestAppContext) {
    let (app, _, cx) = open(cx, OLD, Page::Calls);
    let past = |started_unix| PastCall { app: "Teams".into(), started_unix, secs: 600.0, talk: talk(), ..PastCall::default() };
    tell(&app, cx, Event::PastCalls(vec![past(300), past(200), past(100)]));
    let opened = |cx: &mut VisualTestContext| app.read_with(cx, |app, _| app.selected_call);
    click(cx, "call-column-0");
    let first = opened(cx);
    click(cx, "call-column-2");
    assert!(first.is_some() && opened(cx).is_some() && opened(cx) != first);
}

#[gpui::test]
fn the_voice_page_goes_live_shows_words_and_tries_saved_sounds(cx: &mut TestAppContext) {
    let (app, sent, cx) = voice_page(cx);
    words_state(&app, cx, |w| w.model = Model::Ready);
    app.update(cx, |app, cx| {
        let quiet = Studio { clean: xdm100_core::studio::Amount { on: true, amount: 60.0 }, ..Studio::default() };
        app.presets.insert("Quiet".into(), xdm100_core::settings::Preset { studio: Some(quiet), ..Default::default() });
        cx.notify();
    });
    cx.run_until_parked();
    requests(&sent);
    click(cx, "lab-words");
    assert!(requests(&sent).contains(&Request::Transcribe("/recordings/one".into())));
    let origin = |cx: &mut VisualTestContext| app.read_with(cx, |app, _| app.lab.origin.clone());
    let first = origin(cx);
    click(cx, "try-preset-0");
    assert!(origin(cx) != first);
    click(cx, "try-mine");
    assert!(origin(cx) == first);
    assert!(!requests(&sent).iter().any(|r| matches!(r, Request::SetStudio(_))), "others hear none of it");
    click(cx, "lab-source-0");
    let live = app.read_with(cx, |app, _| app.lab.live);
    click(cx, "lab-source-1");
    assert!(app.read_with(cx, |app, _| app.lab.live) != live);
}

#[gpui::test]
fn a_take_ends_with_its_own_button_and_plays_by_its_own(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Mic);
    click(cx, "compare-sounds");
    with_compare(&app, cx, CompareState { recording: Some(3.0), ..CompareState::default() });
    click(cx, "take-stop");
    assert!(requests(&sent).contains(&Request::Take(false)));
    with_compare(&app, cx, a_take(""));
    requests(&sent);
    click(cx, "compare-play");
    let first = last_comparing(&sent);
    click(cx, "compare-through-1");
    let second = last_comparing(&sent);
    assert!(first != second, "{first:?}");
}

#[gpui::test]
fn any_past_call_can_be_named(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Calls);
    let past = PastCall { app: "Teams".into(), started_unix: 5, secs: 600.0, talk: talk(), ..PastCall::default() };
    tell(&app, cx, Event::PastCalls(vec![past]));
    requests(&sent);
    click(cx, "call-name-edit");
    cx.simulate_input("Go live");
    click(cx, "call-name-save");
    assert_eq!(requests(&sent), [Request::NameCall { started: 5, name: "Go live".into() }]);
    // Escape leaves the name as it was.
    click(cx, "call-name-edit");
    cx.simulate_input("No");
    cx.simulate_keystrokes("escape");
    assert!(on_screen(cx, "call-name-edit"));
    assert_eq!(requests(&sent), []);
}
