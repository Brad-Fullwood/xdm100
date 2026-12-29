//! Drives the window with a pretend mouse and keyboard, and checks what it asks the service for.
use crate::{
    app::{Confirm, MicApp, Page},
    controls::Control,
    sound_view::Step,
    voice::VoiceParam,
    workers::{
        Check, FirmwareCheck, FirmwareRequest, FirmwareTask, GainRequest, Progress, Update, Workers,
    },
};
use gpui::{
    Entity, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, Pixels, Point, TestAppContext, VisualTestContext, point, px,
    size,
};
use std::{
    path::PathBuf,
    sync::mpsc::{Receiver, channel},
    time::{Duration, Instant},
};
use xdm100_core::{
    calls::{Call, CallSettings, PastCall, Talk},
    compare::{CompareState, Comparing, Heard, Take},
    ipc::{AppStream, CheckPhase, CheckState, Event, Hears, KeepingUp, Listener, Meters, MicState, Request, State},
    mixer::{Mix, Mixer, MixerAction, PadAction, Send, Source, Virtual},
    protocol::{Effect, Firmware},
    recording::RecordingEntry,
    settings::{Param, Preset, Settings},
    studio::{Finding, Grade, SPECTRUM, Studio, Tune, TuneReport, TuneStep},
    study::{Change, Portrait, Study, StudyRequest, Taste, Through},
    words::{Dictation, Model, Said, Transcript, Who, Word, WordsSettings, WordsState},
};

mod buttons;
mod call_check;
mod chapters;
mod clips;
mod dictate_settings;
mod find;
mod followup;
mod library;
mod marks;
mod other_mic;
mod pads;
mod review;
mod said;

struct Sent {
    service: Receiver<Request>,
    gain: Receiver<GainRequest>,
    firmware: Receiver<FirmwareRequest>,
}

const OLD: Firmware = Firmware(0x0100);

fn open(
    cx: &mut TestAppContext,
    firmware: Firmware,
    page: Page,
) -> (Entity<MicApp>, Sent, &mut VisualTestContext) {
    let (service, service_rx) = channel();
    let (gain, gain_rx) = channel();
    let (firmware_tx, firmware_rx) = channel();
    let (app, cx) = cx.add_window_view(|_, cx| {
        let workers = Workers {
            service,
            gain,
            firmware: firmware_tx,
        };
        let mut app = MicApp::with(workers, cx);
        app.presets.clear();
        app
    });
    cx.update(|_, cx| crate::app::bind_keys(cx));
    cx.simulate_resize(size(px(1280.), px(3600.)));
    app.update(cx, |app, cx| {
        app.receive(Update::Connected(true), cx);
        let state = State {
            library_version: xdm100_core::ipc::CLIP_VERSION,
            listener_status: xdm100_core::ipc::ListenerStatus::Ready,
            mic: Some(MicState {
                firmware,
                muted: false,
            }),
            ..State::default()
        };
        app.receive(Update::Service(Event::State(state)), cx);
        app.receive(Update::Service(Event::Call(None)), cx);
        app.receive(Update::Service(Event::PastCalls(Vec::new())), cx);
        app.receive(Update::Gain(Some(30.0)), cx);
        app.open_page(page, cx);
    });
    cx.run_until_parked();
    let sent = Sent {
        service: service_rx,
        gain: gain_rx,
        firmware: firmware_rx,
    };
    sent.service.try_iter().for_each(drop);
    sent.firmware.try_iter().for_each(drop);
    (app, sent, cx)
}

fn centre(cx: &mut VisualTestContext, id: &str) -> Point<Pixels> {
    let id: &'static str = Box::leak(id.to_owned().into_boxed_str());
    cx.debug_bounds(id)
        .unwrap_or_else(|| panic!("{id} is not on screen"))
        .center()
}

fn click(cx: &mut VisualTestContext, id: &str) {
    let at = centre(cx, id);
    cx.simulate_click(at, Modifiers::default());
    cx.run_until_parked();
}

fn show(app: &Entity<MicApp>, cx: &mut VisualTestContext, step: Step) {
    app.update(cx, |app, cx| {
        app.step = step;
        cx.notify();
    });
    cx.run_until_parked();
}

fn on_screen(cx: &mut VisualTestContext, id: &'static str) -> bool {
    cx.debug_bounds(id).is_some()
}

/// Press on a control, move the mouse `up` pixels in steps, and let go.
fn drag(cx: &mut VisualTestContext, control: Control, up: f32, modifiers: Modifiers) {
    let start = centre(cx, &format!("{control:?}"));
    cx.simulate_mouse_down(start, MouseButton::Left, modifiers);
    for step in 1..=10 {
        let to = point(start.x, start.y - px(up * step as f32 / 10.0));
        cx.simulate_mouse_move(to, MouseButton::Left, modifiers);
    }
    cx.simulate_mouse_up(point(start.x, start.y - px(up)), MouseButton::Left, modifiers);
    cx.run_until_parked();
}

fn last_settings(sent: &Sent) -> Settings {
    let sets = sent.service.try_iter().filter_map(|r| match r {
        Request::Set(settings) => Some(settings),
        _ => None,
    });
    sets.last().expect("a Set request")
}

/// What everyone hears for a while, or `None` for the user's own again.
fn last_try(sent: &Sent) -> Option<Preset> {
    let tries = sent.service.try_iter().filter_map(|r| if let Request::Try(other) = r { Some(other) } else { None });
    tries.last().expect("a Try request")
}

fn last_mixer(sent: &Sent) -> Mixer {
    let sets = sent.service.try_iter().filter_map(|r| match r {
        Request::SetMixer(mixer) => Some(mixer),
        _ => None,
    });
    sets.last().expect("a SetMixer request")
}

fn requests(sent: &Sent) -> Vec<Request> {
    sent.service.try_iter().collect()
}

#[gpui::test]
fn every_page_draws_at_every_size(cx: &mut TestAppContext) {
    let (app, _, cx) = open(cx, OLD, Page::Mic);
    for (width, height) in [(2196., 1648.), (1896., 1000.), (1280., 1648.), (1160., 860.), (760., 540.)] {
        cx.simulate_resize(size(px(width), px(height)));
        for step in Step::ALL {
            show(&app, cx, step);
        }
        app.update(cx, |app, cx| {
            app.open_page(Page::Mic, cx);
            app.open_compare(cx);
        });
        for compare in [CompareState::default(), CompareState { recording: Some(3.0), ..CompareState::default() }, a_take("Clean")] {
            with_compare(&app, cx, compare);
            let done = centre(cx, "compare-close");
            assert!(done.x < px(width), "compare-close is off the edge at {width}");
        }
        app.update(cx, |app, cx| app.close_compare(cx));
        for page in Page::ALL {
            app.update(cx, |app, cx| app.open_page(page, cx));
            cx.run_until_parked();
            let mute = centre(cx, "mute");
            assert!(mute.x < px(width), "mute is off the edge on {page:?} at {width}");
        }
    }
}

#[gpui::test]
fn a_module_switch_turns_the_effect_on_and_off(cx: &mut TestAppContext) {
    let (_, sent, cx) = open(cx, Firmware::CURRENT, Page::Mic);
    click(cx, "compressor");
    assert!(last_settings(&sent).sound.enabled.contains(&Effect::Compressor));
    click(cx, "compressor");
    assert!(last_settings(&sent).sound.enabled.is_empty());
}

#[gpui::test]
fn dragging_a_dial_turns_it_from_where_it_was(cx: &mut TestAppContext) {
    let (_, sent, cx) = open(cx, Firmware::CURRENT, Page::Mic);
    let param = Param::CompressorGain;
    // From 3 dB on a dial that runs from 0 to 9 dB over 200 pixels.
    drag(cx, Control::Param(param), 60.0, Modifiers::default());
    let value = last_settings(&sent).sound.get(param);
    assert!((value - 5.7).abs() < 0.3, "{value}");
    drag(cx, Control::Param(param), 1000.0, Modifiers::default());
    assert_eq!(last_settings(&sent).sound.get(param), 9.0);
}

#[gpui::test]
fn shift_makes_a_drag_fine(cx: &mut TestAppContext) {
    let (_, sent, cx) = open(cx, Firmware::CURRENT, Page::Mic);
    let param = Param::CompressorGain;
    drag(cx, Control::Param(param), 100.0, Modifiers::shift());
    let value = last_settings(&sent).sound.get(param);
    assert!(value > 3.3 && value < 3.8, "{value}");
}

#[gpui::test]
fn a_double_click_resets_a_dial(cx: &mut TestAppContext) {
    let (_, sent, cx) = open(cx, Firmware::CURRENT, Page::Mic);
    let control = Control::Param(Param::CompressorRatio);
    drag(cx, control, 80.0, Modifiers::default());
    assert!(last_settings(&sent).sound.get(Param::CompressorRatio) > 2.5);
    let at = centre(cx, &format!("{control:?}"));
    cx.simulate_event(gpui::MouseDownEvent {
        button: MouseButton::Left,
        position: at,
        modifiers: Modifiers::default(),
        click_count: 2,
        first_mouse: false,
    });
    cx.run_until_parked();
    let value = last_settings(&sent).sound.get(Param::CompressorRatio);
    assert!((value - 2.0).abs() < 1e-6, "{value}");
}

#[gpui::test]
fn the_gain_dial_sets_the_mics_gain(cx: &mut TestAppContext) {
    let (_, sent, cx) = open(cx, OLD, Page::Mic);
    drag(cx, Control::Gain, -100.0, Modifiers::default());
    match sent.gain.try_iter().last() {
        Some(GainRequest::Set(db)) => assert!((db - 12.0).abs() < 1.0, "{db}"),
        _ => panic!("expected a gain"),
    }
    click(cx, "assist");
    assert!(matches!(sent.gain.try_iter().last(), Some(GainRequest::Assist)));
}

#[gpui::test]
fn hearing_yourself_needs_the_new_firmware(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Mic);
    assert!(!on_screen(cx, "monitoring"));
    app.update(cx, |app, cx| {
        let mut state = app.state.clone();
        state.mic = Some(MicState {
            firmware: Firmware::CURRENT,
            muted: false,
        });
        app.receive(Update::Service(Event::State(state)), cx);
    });
    cx.run_until_parked();
    click(cx, "monitoring");
    assert!(last_settings(&sent).monitoring);
}

#[gpui::test]
fn a_sound_can_be_saved_and_used_again(cx: &mut TestAppContext) {
    let (app, _, cx) = open(cx, Firmware::CURRENT, Page::Mic);
    click(cx, "save-preset");
    cx.simulate_input("Calls");
    cx.run_until_parked();
    app.read_with(cx, |app, _| assert_eq!(app.naming.as_deref(), Some("Calls")));
    // Escape leaves the user's own preset file alone.
    cx.simulate_keystrokes("escape");
    app.read_with(cx, |app, _| {
        assert_eq!(app.naming, None);
        assert!(app.presets.is_empty());
    });
}

#[gpui::test]
fn pedals_change_the_mixers_voice(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Mic);
    show(&app, cx, Step::Effects);
    click(cx, "pedal-reverb");
    let before = last_mixer(&sent).voice.reverb.expect("reverb on").mix;
    drag(cx, Control::Voice(VoiceParam::ReverbMix), 60.0, Modifiers::default());
    assert!(last_mixer(&sent).voice.reverb.unwrap().mix > before + 0.2);
    click(cx, "pedal-reverb");
    assert_eq!(last_mixer(&sent).voice.reverb, None);
}

#[gpui::test]
fn only_one_headphone_mix_shows_until_another_is_added(cx: &mut TestAppContext) {
    let (_, sent, cx) = open(cx, OLD, Page::Mixer);
    assert!(on_screen(cx, "mix-headphones"));
    assert!(!on_screen(cx, "mix-headphones-2"));
    click(cx, "mix-headphones");
    click(cx, "mix-enabled");
    assert!(last_mixer(&sent).output(Mix::Headphones1).enabled);
    click(cx, "add-headphones");
    assert!(last_mixer(&sent).output(Mix::Headphones2).enabled);
    assert!(on_screen(cx, "mix-headphones-2"));
    assert!(!on_screen(cx, "mix-headphones-3"));
    click(cx, "mix-enabled");
    assert!(!on_screen(cx, "mix-headphones-2"));
}

#[gpui::test]
fn a_linked_fader_keeps_its_distance_and_an_unlinked_one_its_level(cx: &mut TestAppContext) {
    let (_, sent, cx) = open(cx, OLD, Page::Mixer);
    cx.simulate_resize(size(px(1896.), px(3600.)));
    cx.run_until_parked();
    let music = Source::Virtual(Virtual::Music);
    let index = Mixer::default().channels.iter().position(|c| c.source == music).unwrap();
    click(cx, "mix-recording");
    drag(cx, Control::Fader(index), -180.0, Modifiers::default());
    let mixer = last_mixer(&sent);
    let Send::Linked(offset) = mixer.channels[index].send(Mix::Recording) else {
        panic!("it should stay linked");
    };
    assert!(offset < -10.0, "{offset}");
    assert_eq!(mixer.channels[index].level, 0.0, "the Stream fader stays put");
    click(cx, &format!("link-{index}"));
    let sends = last_mixer(&sent).channels[index].send(Mix::Recording);
    assert_eq!(sends, Send::Unlinked(offset));
    click(cx, &format!("send-{index}-recording"));
    assert_eq!(last_mixer(&sent).channels[index].send(Mix::Recording), Send::Off);
    click(cx, &format!("send-{index}-recording"));
    assert_eq!(last_mixer(&sent).channels[index].send(Mix::Recording), Send::Linked(0.0));
    click(cx, &format!("send-{index}-stream"));
    let mixer = last_mixer(&sent);
    assert_eq!(mixer.channels[index].level_in(Mix::Stream), None);
    assert_eq!(mixer.channels[index].level_in(Mix::Recording), Some(0.0), "the other mixes keep it");
}

#[gpui::test]
fn a_program_can_be_put_on_a_channel(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Mixer);
    app.update(cx, |app, cx| {
        let mut state = app.state.clone();
        state.apps = vec![AppStream {
            id: 70,
            name: "Spotify".into(),
            media: "A song".into(),
            to: None,
        }];
        app.receive(Update::Service(Event::State(state)), cx);
    });
    cx.run_until_parked();
    // The first choice is "Not in the mixer", the second is the first virtual channel.
    click(cx, "program-70");
    click(cx, "program-70-1");
    let to = Some(Virtual::System);
    assert_eq!(requests(&sent), vec![Request::RouteApp { id: 70, to }]);
    click(cx, "program-70");
    click(cx, "program-70-0");
    assert_eq!(requests(&sent), vec![Request::RouteApp { id: 70, to: None }]);
}

#[gpui::test]
fn channels_can_be_removed_and_added_back(cx: &mut TestAppContext) {
    let (_, sent, cx) = open(cx, OLD, Page::Mixer);
    cx.simulate_resize(size(px(1896.), px(3600.)));
    cx.run_until_parked();
    let count = Mixer::default().channels.len();
    click(cx, "remove-1");
    assert_eq!(last_mixer(&sent).channels.len(), count - 1);
    click(cx, "add-channel");
    click(cx, "add-channel-0");
    let mixer = last_mixer(&sent);
    assert_eq!(mixer.channels.len(), count);
    assert_eq!(mixer.channels.last().unwrap().source, Source::Virtual(Virtual::System));
}

#[gpui::test]
fn a_whole_mix_follows_the_stream_again_and_what_is_left_out_stays_out(cx: &mut TestAppContext) {
    let (_, sent, cx) = open(cx, OLD, Page::Mixer);
    cx.simulate_resize(size(px(1896.), px(3600.)));
    cx.run_until_parked();
    click(cx, "mix-recording");
    assert!(!on_screen(cx, "link-all"), "nothing has its own level");
    click(cx, "send-2-recording");
    click(cx, "link-1");
    click(cx, "link-all");
    let mixer = last_mixer(&sent);
    assert!(matches!(mixer.channels[1].send(Mix::Recording), Send::Linked(_)));
    assert_eq!(mixer.channels[2].send(Mix::Recording), Send::Off);
    assert!(!on_screen(cx, "link-all"));
}

#[gpui::test]
fn breaks_in_the_voice_are_told_on_settings(cx: &mut TestAppContext) {
    let (app, _, cx) = open(cx, OLD, Page::Firmware);
    assert!(on_screen(cx, "kept-info"), "nothing was counted yet");
    let mut state = app.read_with(cx, |app, _| app.state.clone());
    state.keeping_up = KeepingUp { minutes: 90, ..Default::default() };
    tell(&app, cx, Event::State(state.clone()));
    assert!(on_screen(cx, "kept-check"));
    state.keeping_up = KeepingUp { minutes: 90, breaks: 1, noisy: 0, last: Some(1_798_000_000) };
    tell(&app, cx, Event::State(state));
    assert!(on_screen(cx, "kept-triangle-alert"));
}

#[gpui::test]
fn the_mixer_keeps_the_last_minute_of_every_channel(cx: &mut TestAppContext) {
    let (app, _, cx) = open(cx, OLD, Page::Mixer);
    let (key, count) = app.read_with(cx, |app, _| (app.mixer.channels[0].source.key(), app.mixer.channels.len()));
    let from = std::time::Instant::now();
    for (ms, peak) in [(0, 0.1), (100, 1.0), (600, 0.1)] {
        let meters = Meters { channels: [(key.clone(), [peak, 0.0])].into(), ..Meters::default() };
        app.update(cx, |app, cx| app.receive(Update::Meters(meters.into(), from + std::time::Duration::from_millis(ms)), cx));
    }
    app.read_with(cx, |app, _| assert_eq!(app.lanes.borrow()[&key].levels(), [0.0, -20.0]));
    cx.run_until_parked();
    assert!(on_screen(cx, "lane-0") && count > 1);
}

#[gpui::test]
fn resetting_the_mixer_asks_first(cx: &mut TestAppContext) {
    let (_, sent, cx) = open(cx, OLD, Page::Mixer);
    cx.simulate_resize(size(px(1896.), px(3600.)));
    cx.run_until_parked();
    click(cx, "remove-1");
    sent.service.try_iter().for_each(drop);
    click(cx, "mixer-more");
    click(cx, "mixer-more-0");
    assert!(requests(&sent).is_empty());
    click(cx, "reset-yes");
    assert_eq!(last_mixer(&sent), Mixer::default());
}

#[gpui::test]
fn a_pad_is_made_pressed_and_emptied(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Pads);
    click(cx, "make-sliders-vertical");
    let pads = requests(&sent);
    let Some(Request::SetPads(pads)) = pads.last() else {
        panic!("expected SetPads");
    };
    assert!(matches!(
        pads[&0].action,
        PadAction::Mixer {
            action: MixerAction::Censor { .. },
            ..
        }
    ));
    click(cx, "pad-0");
    assert_eq!(requests(&sent), vec![Request::PadPress(0), Request::PadRelease(0)]);
    click(cx, "clear-pad");
    app.read_with(cx, |app, _| assert_eq!(app.confirm, Some(Confirm::ClearPad(0))));
    click(cx, "clear-yes");
    assert_eq!(requests(&sent), vec![Request::SetPads(Default::default())]);
}

#[gpui::test]
fn a_file_dropped_on_a_pad_becomes_its_sound(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Pads);
    app.update(cx, |app, cx| app.load_pad(3, "/music/Intro jingle.wav".into(), cx));
    let Some(Request::SetPads(pads)) = requests(&sent).pop() else {
        panic!("expected SetPads");
    };
    assert_eq!(pads[&3].name, "Intro jingle");
    let PadAction::Sound(sample) = &pads[&3].action else {
        panic!("expected a sound");
    };
    assert_eq!(sample.file.to_str(), Some("/music/Intro jingle.wav"));
}

fn recording(name: &str, created_unix: u64) -> RecordingEntry {
    RecordingEntry {
        id: name.into(),
        name: name.into(),
        dir: format!("/recordings/{name}").into(),
        mix_file: format!("/recordings/{name}/mix.wav").into(),
        track_files: Vec::new(),
        created_unix,
        duration_secs: 60.0,
        tracks: Default::default(),
        sample_rate: 48000,
        markers: Vec::new(),
        voice_file: None,
        loudness: Some(-16.0),
        levelled_db: Some(30.0),
        peaks: vec![0.5; 100],
    }
}

#[gpui::test]
fn recordings_play_seek_rename_and_delete(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Recordings);
    app.update(cx, |app, cx| {
        app.receive(Update::Service(Event::Recordings(vec![recording("one", 1)])), cx)
    });
    cx.run_until_parked();
    assert_eq!(requests(&sent), [Request::GetTranscript("/recordings/one".into())]);
    click(cx, "play");
    let dir = std::path::PathBuf::from("/recordings/one");
    let sound = dir.join("mix.wav");
    assert_eq!(requests(&sent), vec![Request::PlayRecording(Some(sound.clone()))]);
    app.update(cx, |app, cx| {
        let mut state = app.state.clone();
        state.recorder.playing = Some(sound.display().to_string());
        state.recorder.play_duration_secs = 60.0;
        app.receive(Update::Service(Event::State(state)), cx);
    });
    cx.run_until_parked();
    click(cx, "wave");
    let sought = requests(&sent);
    let [Request::SeekRecording(at)] = sought.as_slice() else {
        panic!("expected a seek, got {sought:?}");
    };
    assert!((at - 30.0).abs() < 1.0, "{at}");
    click(cx, "rename");
    cx.simulate_keystrokes("end");
    cx.simulate_input("!");
    cx.simulate_keystrokes("enter");
    let name = "one!".to_owned();
    assert_eq!(
        requests(&sent),
        vec![Request::RenameRecording {
            dir: dir.clone(),
            name
        }]
    );
    click(cx, "delete");
    assert!(requests(&sent).is_empty());
    click(cx, "delete-yes");
    assert_eq!(requests(&sent), vec![Request::TrashRecording(dir)]);
}

#[gpui::test]
fn a_copy_is_made_from_the_sound_file(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Recordings);
    app.update(cx, |app, cx| {
        app.receive(Update::Service(Event::Recordings(vec![recording("one", 1)])), cx)
    });
    cx.run_until_parked();
    assert_eq!(requests(&sent), [Request::GetTranscript("/recordings/one".into())]);
    tell(&app, cx, Event::Transcript { dir: "/recordings/one".into(), transcript: None });
    // With no words to display, the Library opens the voice study before the user clicks Save.
    assert!(matches!(&requests(&sent)[..], [Request::Study(study)] if study.dir == std::path::Path::new("/recordings/one")));
    click(cx, "export");
    cx.simulate_new_path_selection(|_| Some("/music/one.mp3".into()));
    cx.run_until_parked();
    let sent = requests(&sent);
    let [Request::SaveCopy { source: xdm100_core::ipc::CopySource::Audio { file: source, .. }, output, .. }] = sent.as_slice() else {
        panic!("expected an export, got {sent:?}");
    };
    assert_eq!(source, &std::path::PathBuf::from("/recordings/one/mix.wav"));
    assert_eq!(output, &std::path::PathBuf::from("/music/one.mp3"));
}

#[gpui::test]
fn a_muted_mic_is_said_where_it_matters(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Recordings);
    assert!(!on_screen(cx, "unmute-here"));
    app.update(cx, |app, cx| {
        let mut state = app.state.clone();
        state.mic.as_mut().unwrap().muted = true;
        app.receive(Update::Service(Event::State(state)), cx);
    });
    cx.run_until_parked();
    click(cx, "unmute-here");
    assert_eq!(requests(&sent), vec![Request::Mute(false)]);
}

#[gpui::test]
fn the_voice_set_up_listens_reports_and_goes_back(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Mic);
    let show = |cx: &mut VisualTestContext, tune: Option<Tune>| {
        app.update(cx, |app, cx| {
            let state = State { tune, ..app.state.clone() };
            app.receive(Update::Service(Event::State(state)), cx);
        });
        cx.run_until_parked();
    };
    let steps = |sent: &Sent| -> Vec<TuneStep> {
        sent.service.try_iter().filter_map(|r| if let Request::Tune(step) = r { Some(step) } else { None }).collect()
    };
    click(cx, "tune");
    assert_eq!(steps(&sent), [TuneStep::Start]);
    show(cx, Some(Tune::Speak { heard: 0.3 }));
    assert!(cx.debug_bounds("mic-check").is_none(), "one listener at a time");
    click(cx, "tune-stop");
    assert_eq!(steps(&sent), [TuneStep::Close]);
    let finding = Finding { grade: Grade::Poor, what: "Echo".into(), heard: "A lot.".into(), advice: "Closer.".into() };
    show(cx, Some(Tune::Done(TuneReport { findings: vec![finding], can_undo: true })));
    click(cx, "tune-undo");
    // A built-in sound cannot take the new one, and one of your own can.
    assert!(!on_screen(cx, "tune-keep"));
    app.update(cx, |app, cx| {
        app.presets.insert("Mine".into(), Preset::default());
        app.base = Some("Mine".into());
        cx.notify();
    });
    cx.run_until_parked();
    assert!(on_screen(cx, "tune-keep"));
    click(cx, "tune-keep-new");
    app.read_with(cx, |app, _| assert!(app.naming.is_some()));
    assert_eq!(steps(&sent), [TuneStep::Undo, TuneStep::Close]);
    show(cx, Some(Tune::Failed("No voice heard.".into())));
    click(cx, "tune-again");
    assert_eq!(steps(&sent), [TuneStep::Start]);
}

#[gpui::test]
fn a_low_window_shows_every_finding_of_the_set_up(cx: &mut TestAppContext) {
    let (app, _sent, cx) = open(cx, OLD, Page::Mic);
    cx.simulate_resize(size(px(1280.), px(800.)));
    let names = ["Level", "Noise", "Echo", "Tone", "S sounds", "Loudness"];
    let findings = names.map(|what| Finding { grade: Grade::Good, what: what.into(), heard: "Something was heard.".into(), advice: "Nothing to do.".into() });
    app.update(cx, |app, cx| {
        let state = State { tune: Some(Tune::Done(TuneReport { findings: findings.into(), can_undo: true })), ..app.state.clone() };
        app.receive(Update::Service(Event::State(state)), cx);
    });
    cx.run_until_parked();
    for id in ["found-level", "found-noise", "found-echo", "found-tone", "found-s-sounds", "found-loudness"] {
        let at = cx.debug_bounds(id).expect(id);
        assert!(at.bottom() < px(784.), "{id} ends at {:?}", at.bottom());
    }
}

#[gpui::test]
fn the_large_picture_of_the_voice_leaves_the_mic_and_the_headphones_whole(cx: &mut TestAppContext) {
    let (app, _sent, cx) = open(cx, OLD, Page::Mic);
    for (width, height) in [(3052., 1648.), (2196., 1648.), (1518., 1648.)] {
        cx.simulate_resize(size(px(width), px(height)));
        app.update(cx, |app, cx| {
            app.voice_open = true;
            cx.notify();
        });
        cx.run_until_parked();
        let [mic, phones, rumble, column] = ["the-mic", "the-phones", "rumble-row", "left-column"].map(|id| cx.debug_bounds(id).expect(id));
        assert!(rumble.bottom() <= mic.bottom(), "at {width}: {rumble:?} in {mic:?}");
        assert!(mic.bottom() < phones.top() && phones.bottom() <= column.bottom() + px(1.), "at {width}: {phones:?} in {column:?}");
    }
}

/// The last thing that was asked of the player.
fn last_comparing(sent: &Sent) -> Option<Comparing> {
    let asked = sent.service.try_iter().filter_map(|r| if let Request::Compare(wanted) = r { Some(wanted) } else { None });
    asked.last().expect("a Compare request")
}

fn with_compare(app: &Entity<MicApp>, cx: &mut VisualTestContext, compare: CompareState) {
    app.update(cx, |app, cx| {
        let state = State { compare, ..app.state.clone() };
        app.receive(Update::Service(Event::State(state)), cx);
    });
    cx.run_until_parked();
}

fn a_take(cuts: &str) -> CompareState {
    let heard = |lost| Heard { lufs: -20.0, room: -60.0, lost, shape: vec![90; 240], ..Heard::default() };
    let ready = ["Not saved yet", "Clean", "RØDE factory", "No typing noise"].map(|name| (name.to_owned(), heard(if name == cuts { 0.2 } else { 0.0 })));
    CompareState { take: Some(Take { secs: 8.0, at: 1, heard: heard(0.0) }), ready: ready.into(), ..CompareState::default() }
}

#[gpui::test]
fn one_take_is_heard_through_every_sound(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Mic);
    app.update(cx, |app, cx| app.edit_sound(cx, |s| s.toggle(Effect::Gate)));
    cx.run_until_parked();
    click(cx, "compare-sounds");
    let wanted = last_comparing(&sent).unwrap();
    let names: Vec<_> = wanted.sounds.iter().map(|s| s.name.as_str()).collect();
    assert_eq!((names, wanted.now.as_str(), wanted.playing), (vec!["Not saved yet", "Clean", "RØDE factory", "No typing noise"], "Not saved yet", false));
    assert!(wanted.sounds[0].sound.enabled.contains(&Effect::Gate));
    // Talk, stop with the space bar, and it plays at once.
    click(cx, "take");
    assert!(requests(&sent).contains(&Request::Take(true)));
    with_compare(&app, cx, CompareState { recording: Some(2.0), ..CompareState::default() });
    cx.simulate_keystrokes("space");
    assert_eq!(requests(&sent), [Request::Take(false)]);
    with_compare(&app, cx, a_take(""));
    assert!(last_comparing(&sent).unwrap().playing);
    // Switch with a click, a number and the arrows, without a stop.
    click(cx, "hear-3");
    assert_eq!(last_comparing(&sent).map(|c| (c.now, c.playing)), Some(("RØDE factory".into(), true)));
    cx.simulate_keystrokes("2");
    assert_eq!(last_comparing(&sent).unwrap().now, "Clean");
    cx.simulate_keystrokes("left");
    assert_eq!(last_comparing(&sent).unwrap().now, "Not saved yet");
    cx.simulate_keystrokes("space");
    assert!(!last_comparing(&sent).unwrap().playing);
    click(cx, "compare-wave");
    let asked = requests(&sent);
    assert!(asked.iter().any(|r| matches!(r, Request::SeekCompare(at) if (at - 4.0).abs() < 0.2)), "{asked:?}");
    // Equally loud, until that is asked for.
    assert!(wanted.equal);
    click(cx, "compare-equal");
    assert!(!last_comparing(&sent).unwrap().equal);
    click(cx, "compare-through-1");
    assert_eq!(last_comparing(&sent).unwrap().through, Through::Call);
    // Use one, and the list stays as it was.
    cx.simulate_keystrokes("3");
    click(cx, "use-compared");
    app.read_with(cx, |app, _| assert_eq!(app.sound_name(), ("RØDE factory".into(), false)));
    click(cx, "use-2");
    app.read_with(cx, |app, _| assert_eq!(app.sound_name(), ("Clean".into(), false)));
    click(cx, "use-compared");
    assert!(on_screen(cx, "hear-3") && !on_screen(cx, "use-compared"));
    requests(&sent);
    cx.simulate_keystrokes("escape");
    assert_eq!(requests(&sent), [Request::Compare(None)]);
    assert!(on_screen(cx, "mic-check"));
}

#[gpui::test]
fn sounds_can_be_compared_without_their_names(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Mic);
    click(cx, "compare-sounds");
    with_compare(&app, cx, a_take("Clean"));
    click(cx, "compare-blind");
    let wanted = last_comparing(&sent).unwrap();
    assert!(wanted.equal);
    click(cx, "hear-1");
    assert_eq!(last_comparing(&sent).unwrap().now, wanted.now);
    click(cx, "use-compared");
    // The choice shows the names again.
    app.read_with(cx, |app, _| assert_eq!(app.sound_name().0, wanted.now));
    requests(&sent);
    app.update(cx, |app, cx| app.open_page(Page::Calls, cx));
    assert!(requests(&sent).contains(&Request::Compare(None)));
}

#[gpui::test]
fn a_take_during_a_call_asks_first(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Mic);
    app.update(cx, |app, cx| {
        let listeners = vec![Listener { id: 1, name: "Teams".into(), hears: Hears::Xdm100, plain: false }];
        app.receive(Update::Service(Event::State(State { listeners, ..app.state.clone() })), cx);
    });
    cx.run_until_parked();
    click(cx, "compare-sounds");
    click(cx, "take");
    assert!(!requests(&sent).contains(&Request::Take(true)));
    click(cx, "take-no");
    click(cx, "take");
    click(cx, "take-yes");
    assert!(requests(&sent).contains(&Request::Take(true)));
}

#[gpui::test]
fn unknown_listeners_or_another_mic_block_automatic_practice(cx: &mut TestAppContext) {
    use xdm100_core::ipc::{Aside, ListenerStatus};
    let (app, sent, cx) = open(cx, OLD, Page::Mic);
    let mut state = app.read_with(cx, |app, _| app.state.clone());
    state.listener_status = ListenerStatus::Checking;
    tell(&app, cx, Event::State(state.clone()));
    click(cx, "compare-sounds");
    click(cx, "take");
    assert!(on_screen(cx, "take-private"));
    assert!(!requests(&sent).contains(&Request::Take(true)));
    click(cx, "take-private");
    assert!(requests(&sent).contains(&Request::Aside(true)));
    state.aside = Some(Aside::Starting);
    state.listener_status = ListenerStatus::Unavailable;
    tell(&app, cx, Event::State(state.clone()));
    assert!(!on_screen(cx, "private"));
    click(cx, "take-private");
    assert!(requests(&sent).contains(&Request::Aside(false)));
    state.listener_status = ListenerStatus::Ready;
    state.aside = Some(Aside::On);
    tell(&app, cx, Event::State(state.clone()));
    assert!(!requests(&sent).contains(&Request::Take(true)), "late private reply after cancellation");
    state.listeners.push(Listener { id: 2, name: "Teams".into(), hears: Hears::Other("Webcam".into()), plain: false });
    tell(&app, cx, Event::State(state));
    click(cx, "take");
    assert!(!on_screen(cx, "take-private") && on_screen(cx, "take-no"));
    assert!(!requests(&sent).contains(&Request::Take(true)));
}

#[gpui::test]
fn the_user_must_request_a_private_take_in_this_window(cx: &mut TestAppContext) {
    use xdm100_core::ipc::{Aside, ListenerStatus};
    let (app, sent, cx) = open(cx, OLD, Page::Mic);
    let mut state = app.read_with(cx, |app, _| app.state.clone());
    state.listener_status = ListenerStatus::Unavailable;
    tell(&app, cx, Event::State(state.clone()));
    click(cx, "compare-sounds");
    click(cx, "take");
    state.aside = Some(Aside::On);
    state.listener_status = ListenerStatus::Ready;
    tell(&app, cx, Event::State(state));
    assert!(!requests(&sent).contains(&Request::Take(true)), "another window went private");
}

#[gpui::test]
fn a_take_in_private_waits_until_no_program_hears_it(cx: &mut TestAppContext) {
    use xdm100_core::ipc::Aside;
    let (app, sent, cx) = open(cx, OLD, Page::Mic);
    let reach = |cx: &mut VisualTestContext, plain: bool, aside: Option<Aside>| {
        app.update(cx, |app, cx| {
            let listeners = vec![Listener { id: 1, name: "Teams".into(), hears: Hears::Xdm100, plain }];
            app.receive(Update::Service(Event::State(State { listeners, aside, ..app.state.clone() })), cx);
        });
        cx.run_until_parked();
    };
    reach(cx, true, None);
    click(cx, "compare-sounds");
    click(cx, "take");
    click(cx, "take-private");
    assert_eq!(requests(&sent).last(), Some(&Request::Aside(true)));
    reach(cx, true, Some(Aside::Starting));
    assert!(!requests(&sent).contains(&Request::Take(true)), "Teams still hears the mic");
    assert!(!on_screen(cx, "private"));
    reach(cx, false, Some(Aside::On));
    assert!(requests(&sent).contains(&Request::Take(true)));
    for page in [Page::Mic, Page::Calls, Page::Mixer, Page::Firmware] {
        app.update(cx, |app, cx| app.open_page(page, cx));
        cx.run_until_parked();
        assert!(on_screen(cx, "private"));
    }
    requests(&sent);
    click(cx, "mute");
    assert_eq!(requests(&sent), [Request::Aside(false)]);
    reach(cx, false, None);
    assert!(!on_screen(cx, "private"));
    reach(cx, false, Some(Aside::On));
    requests(&sent);
    click(cx, "private");
    assert_eq!(requests(&sent), [Request::Aside(false)], "the state in the header is the way back");
}

#[gpui::test]
fn the_mic_check_starts_repeats_and_stops(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Mic);
    click(cx, "mic-check");
    for phase in [CheckPhase::Speaking, CheckPhase::Playing, CheckPhase::Waiting] {
        app.update(cx, |app, cx| {
            let mut state = app.state.clone();
            state.check = Some(CheckState {
                phase,
                level_db: Some(-34),
                raised_db: Some(14),
                as_call: false,
                peaks: (0..160).map(|i| i as u8).collect(),
                tenths: 62,
            });
            app.receive(Update::Service(Event::State(state)), cx);
        });
        cx.run_until_parked();
    }
    click(cx, "mic-check-again");
    click(cx, "check-call-1");
    app.read_with(cx, |app, _| assert!(app.state.check.as_ref().unwrap().as_call));
    click(cx, "mic-check");
    assert_eq!(
        requests(&sent),
        vec![
            Request::MicCheck(true),
            Request::MicCheckReplay,
            Request::MicCheckAsCall(true),
            Request::MicCheck(false)
        ]
    );
}

#[gpui::test]
fn an_app_is_given_the_voice_effects(cx: &mut TestAppContext) {
    for page in [Page::Mic, Page::Mixer] {
        let (app, sent, cx) = open(cx, OLD, page);
        app.update(cx, |app, cx| {
            let mut state = app.state.clone();
            state.mixer.enabled = true;
            state.listeners = vec![Listener {
                id: 155,
                name: "Brave".into(),
                hears: Hears::Xdm100,
                plain: false,
            }];
            app.receive(Update::Service(Event::State(state)), cx);
        });
        cx.run_until_parked();
        show(&app, cx, Step::Out);
        requests(&sent);
        for item in ["listener-155-1", "listener-155-0"] {
            click(cx, "listener-155");
            click(cx, item);
        }
        assert_eq!(
            requests(&sent),
            vec![
                Request::RouteListener { id: 155, to: Some(Mix::Chat) },
                Request::RouteListener { id: 155, to: None },
            ]
        );
    }
}

#[gpui::test]
fn a_finished_recording_is_opened(cx: &mut TestAppContext) {
    let (app, _, cx) = open(cx, OLD, Page::Recordings);
    for list in [
        vec![recording("one", 1)],
        vec![recording("two", 2), recording("one", 1)],
    ] {
        app.update(cx, |app, cx| {
            app.receive(Update::Service(Event::Recordings(list)), cx)
        });
    }
    app.read_with(cx, |app, _| assert_eq!(app.recording().unwrap().name, "two"));
}

fn checked(cached: bool, ok: bool) -> Update {
    Update::FirmwareCheck(Ok(FirmwareCheck {
        connected: Some("1.0.0".into()),
        latest: "1.1.0".into(),
        cached,
        checks: vec![Check {
            name: "permission".into(),
            ok,
            detail: "Detail".into(),
        }],
        ..FirmwareCheck::default()
    }))
}

fn ran(sent: &Sent) -> Vec<FirmwareTask> {
    sent.firmware
        .try_iter()
        .filter_map(|r| match r {
            FirmwareRequest::Run(task) => Some(task),
            FirmwareRequest::Check => None,
        })
        .collect()
}

fn finish(app: &Entity<MicApp>, cx: &mut VisualTestContext, task: FirmwareTask) {
    app.update(cx, |app, cx| {
        let end = Progress {
            percent: 100.0,
            done: true,
            ..Progress::default()
        };
        app.receive(Update::FirmwareProgress(task, end), cx);
    });
    cx.run_until_parked();
}

#[gpui::test]
fn firmware_is_downloaded_tested_and_installed_only_after_a_yes(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Firmware);
    app.update(cx, |app, cx| app.receive(checked(false, true), cx));
    cx.run_until_parked();
    click(cx, "fw-install");
    assert!(ran(&sent).is_empty(), "nothing to install yet");
    click(cx, "fw-download");
    assert_eq!(ran(&sent), vec![FirmwareTask::Fetch]);
    assert!(!on_screen(cx, "fw-download"), "its progress takes the button's place");
    click(cx, "fw-install");
    assert!(ran(&sent).is_empty(), "one step at a time");
    finish(&app, cx, FirmwareTask::Fetch);
    app.update(cx, |app, cx| app.receive(checked(true, true), cx));
    cx.run_until_parked();
    click(cx, "fw-rehearse");
    assert_eq!(ran(&sent), vec![FirmwareTask::Rehearse]);
    finish(&app, cx, FirmwareTask::Rehearse);
    click(cx, "fw-install");
    assert!(ran(&sent).is_empty(), "it asks first");
    click(cx, "fw-install-no");
    assert!(ran(&sent).is_empty());
    click(cx, "fw-install");
    click(cx, "fw-install-yes");
    assert_eq!(ran(&sent), vec![FirmwareTask::Install]);
}

#[gpui::test]
fn firmware_does_not_install_while_a_check_fails(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Firmware);
    app.update(cx, |app, cx| app.receive(checked(true, false), cx));
    cx.run_until_parked();
    click(cx, "fw-install");
    assert!(!on_screen(cx, "fw-install-yes"));
    click(cx, "fw-allow");
    assert_eq!(ran(&sent), vec![FirmwareTask::AllowAccess]);
}

#[gpui::test]
fn header_record_and_stop_stay_visible_as_the_window_widens(cx: &mut TestAppContext) {
    let (app, _, cx) = open(cx, OLD, Page::Calls);
    let mut state = app.read_with(cx, |app, _| app.state.clone());
    let mut clipped = Vec::new();
    for (recording, busy) in [(false, false), (true, false), (true, true)] {
        if recording {
            state.recorder.recording = true;
            state.recorder.elapsed_secs = 3800.;
            state.listeners = vec![Listener {
                id: 1,
                name: "A conference in a browser with a long window title".into(),
                hears: Hears::Xdm100,
                plain: false,
            }];
        }
        tell(&app, cx, Event::State(state.clone()));
        if busy {
            words_state(&app, cx, |w| w.dictation = Dictation::Listening);
            app.update(cx, |app, _| crate::voice::Pedal::Robot.set_on(&mut app.mixer.voice, true));
        }
        for width in [760., 1099., 1100., 1152., 1200., 1280., 1400., 1500., 1799., 1800., 1896.] {
            cx.simulate_resize(size(px(width), px(650.)));
            cx.run_until_parked();
            if busy && (1100.0..1400.0).contains(&width) {
                let mute = cx.debug_bounds("mute").unwrap();
                assert!(mute.size.width >= px(260.), "no space for the meter: {mute:?} at {width}");
                assert!(mute.right() <= cx.debug_bounds("effects-off").unwrap().left());
            }
            let button = cx.debug_bounds("record").unwrap();
            if button.right() > px(width) || button.left() < px(0.) {
                clipped.push((recording, busy, width, button));
            }
        }
    }
    assert!(clipped.is_empty(), "{clipped:?}");
}

#[gpui::test]
fn mute_and_record_are_on_every_page(cx: &mut TestAppContext) {
    let (_, sent, cx) = open(cx, OLD, Page::Pads);
    click(cx, "mute");
    click(cx, "record");
    assert_eq!(
        requests(&sent),
        vec![
            Request::Mute(true),
            Request::RecordStart {
                tracks: Default::default(),
                name: None
            }
        ]
    );
}

fn last_studio(sent: &Sent) -> Studio {
    let sets = sent.service.try_iter().filter_map(|r| match r {
        Request::SetStudio(studio) => Some(studio),
        _ => None,
    });
    sets.last().expect("a SetStudio request")
}

#[gpui::test]
fn switching_one_studio_module_on_is_heard_and_brings_no_other(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Mic);
    show(&app, cx, Step::Equaliser);
    app.update(cx, |app, _| app.studio.clean.on = true);
    click(cx, "deess");
    let studio = last_studio(&sent);
    assert!(studio.on && studio.deess.on && !studio.clean.on && !studio.eq.on);
    click(cx, "clean");
    let studio = last_studio(&sent);
    assert!(studio.deess.on && studio.clean.on);
    assert!(!on_screen(cx, "studio"), "the main switch is only in the way while it is on");
    app.update(cx, |app, cx| {
        app.page = Page::Firmware;
        cx.notify();
    });
    cx.run_until_parked();
    click(cx, "studio");
    let studio = last_studio(&sent);
    assert!(!studio.on && studio.deess.on && studio.clean.on, "the modules wait for the main switch");
    app.update(cx, |app, cx| {
        app.page = Page::Mic;
        cx.notify();
    });
    cx.run_until_parked();
    click(cx, "studio");
    assert!(last_studio(&sent).on, "off, it stands on the page of the sound too");
}

#[gpui::test]
fn the_main_switch_never_does_nothing(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Mic);
    show(&app, cx, Step::Equaliser);
    click(cx, "studio");
    assert!(last_studio(&sent).is_active());
}

#[gpui::test]
fn a_point_of_the_equaliser_follows_the_mouse(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Mic);
    show(&app, cx, Step::Equaliser);
    let from = centre(cx, "band-3");
    let plot = cx.debug_bounds("equaliser-plot").unwrap();
    let to = point(from.x + plot.size.width * 0.1, plot.top() + plot.size.height * 0.25);
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
    for step in 1..=5 {
        let part = step as f32 / 5.0;
        let at = point(from.x + (to.x - from.x) * part, from.y + (to.y - from.y) * part);
        cx.simulate_mouse_move(at, MouseButton::Left, Modifiers::default());
    }
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
    let studio = last_studio(&sent);
    assert!(studio.is_active() && studio.eq.on);
    let band = studio.eq.bands[3];
    // The picture shows 6 dB up and down.
    assert!((band.gain - 3.0).abs() < 0.1, "{} dB", band.gain);
    // A tenth of the screen is a tenth of the way from 40 Hz to 16 kHz.
    assert!((band.freq / 3500.0 / 400f64.powf(0.1) - 1.0).abs() < 0.03, "{} Hz", band.freq);
    assert!((centre(cx, "band-3").y - to.y).abs() < px(2.));
    app.update(cx, |app, _| assert_eq!(app.band, 3));
    drag(cx, Control::BandGain(3), -100., Modifiers::default());
    assert!((last_studio(&sent).eq.bands[3].gain + 9.0).abs() < 0.3);
    // A point further out than that shows all 12.
    cx.run_until_parked();
    assert!((centre(cx, "band-3").y - (plot.top() + plot.size.height * 0.875)).abs() < px(6.));
}

#[gpui::test]
fn one_point_of_the_equaliser_is_heard_alone(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Mic);
    show(&app, cx, Step::Equaliser);
    let check = |app: &Entity<MicApp>, cx: &mut VisualTestContext, on: bool| {
        app.update(cx, |app, cx| {
            app.state.check = on.then(Default::default);
            app.receive(Update::Meters(Default::default(), std::time::Instant::now()), cx);
        });
        cx.run_until_parked();
    };
    requests(&sent);
    click(cx, "band-listen");
    assert_eq!(requests(&sent), [Request::MicCheck(true)]);
    // It waits for the check to start.
    check(&app, cx, false);
    check(&app, cx, true);
    let asked = requests(&sent);
    let [Request::Solo(Some([from, to]))] = asked[..] else { panic!("{asked:?}") };
    app.read_with(cx, |app, _| assert!((from..to).contains(&app.studio.eq.bands[app.band].freq)));
    // It ends with the check.
    check(&app, cx, false);
    assert_eq!(requests(&sent), [Request::Solo(None)]);
}

#[gpui::test]
fn spectra_are_asked_for_only_while_they_show(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Mic);
    for (page, wanted) in [(Page::Pads, false), (Page::Mic, true)] {
        app.update(cx, |app, cx| app.open_page(page, cx));
        assert!(requests(&sent).contains(&Request::Spectrum(wanted)));
    }
}

#[gpui::test]
fn voice_effects_are_announced_and_turned_off_from_any_page(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Mic);
    show(&app, cx, Step::Effects);
    assert!(!on_screen(cx, "effects-off"));
    click(cx, "pedal-robot");
    app.update(cx, |app, cx| app.open_page(Page::Recordings, cx));
    cx.run_until_parked();
    click(cx, "effects-off");
    assert!(last_mixer(&sent).voice.robot.is_none());
    assert!(!on_screen(cx, "effects-off"));
}

#[gpui::test]
fn a_small_window_scrolls(cx: &mut TestAppContext) {
    let (app, _, cx) = open(cx, Firmware::CURRENT, Page::Mic);
    cx.simulate_resize(size(px(760.), px(540.)));
    let before = centre(cx, "monitoring").y;
    assert!(before > px(540.), "{before:?}");
    // The mouse is over the step tiles, and over the picture that a drag changes.
    for y in [300., 500.] {
        let from = centre(cx, "monitoring").y;
        cx.simulate_event(gpui::ScrollEvent {
            position: point(px(400.), px(y)),
            delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-150.))),
            ..Default::default()
        });
        cx.run_until_parked();
        assert!(centre(cx, "monitoring").y < from - px(100.), "scrolled from {from:?} at {y}");
    }
    app.update(cx, |app, _| assert_eq!(app.page, Page::Mic));
}

#[gpui::test]
fn each_step_opens_its_editor(cx: &mut TestAppContext) {
    let (_, _, cx) = open(cx, OLD, Page::Mic);
    let inside = [
        "threshold", "threshold", "tone-point", "tone-point", "levels", "levels", "equaliser-plot", "levels",
        "pedal-echo", "record-sample",
    ];
    for (i, inside) in inside.into_iter().enumerate() {
        click(cx, &format!("step-{i}"));
        assert!(on_screen(cx, inside), "{inside} in step {i}");
    }
}

#[gpui::test]
fn the_threshold_and_the_tone_are_dragged_on_the_picture(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, Firmware::CURRENT, Page::Mic);
    let pull = |cx: &mut VisualTestContext, from: Point<Pixels>, to: Point<Pixels>| {
        cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
        for step in 1..=5 {
            let part = step as f32 / 5.0;
            let at = point(from.x + (to.x - from.x) * part, from.y + (to.y - from.y) * part);
            cx.simulate_mouse_move(at, MouseButton::Left, Modifiers::default());
        }
        cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
    };
    show(&app, cx, Step::Compressor);
    let (from, plot) = (centre(cx, "threshold"), cx.debug_bounds("levels").unwrap());
    pull(cx, from, point(from.x, plot.top() + plot.size.height * 0.2));
    // The picture runs from 0 dB down to -66 dB.
    let value = last_settings(&sent).sound.get(Param::CompressorThreshold);
    assert!((value + 13.2).abs() < 0.6, "{value}");
    show(&app, cx, Step::Exciter);
    let (from, plot) = (centre(cx, "tone-point"), cx.debug_bounds("tone").unwrap());
    pull(cx, from, point(from.x, plot.top() + plot.size.height * 0.75));
    let sound = last_settings(&sent).sound;
    assert!((sound.get(Param::ExciterMix) - 25.0).abs() < 2.0);
    assert!((sound.get(Param::ExciterTune) - 3500.0).abs() < 120.0);
}

#[gpui::test]
fn a_starting_point_sets_the_dials_and_switches_the_step_on(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, Firmware::CURRENT, Page::Mic);
    show(&app, cx, Step::Compressor);
    click(cx, "start-radio");
    let sound = last_settings(&sent).sound;
    assert_eq!(sound.get(Param::CompressorRatio), 4.0);
    assert!(sound.enabled.contains(&Effect::Compressor));
}

#[gpui::test]
fn a_number_can_be_typed_into_a_dial(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, Firmware::CURRENT, Page::Mic);
    show(&app, cx, Step::Compressor);
    click(cx, "Param(CompressorThreshold)-value");
    // The old number is marked, so the first key replaces it.
    cx.simulate_input("-31.5");
    cx.simulate_keystrokes("enter");
    assert!((last_settings(&sent).sound.get(Param::CompressorThreshold) + 31.5).abs() < 0.01);
    // Nonsense and Escape change nothing.
    click(cx, "Param(CompressorThreshold)-value");
    cx.simulate_input("loud");
    cx.simulate_keystrokes("enter");
    click(cx, "Param(CompressorThreshold)-value");
    cx.simulate_input("-5");
    cx.simulate_keystrokes("escape");
    app.update(cx, |app, _| {
        assert!(app.typed.is_none());
        assert!((app.sound().get(Param::CompressorThreshold) + 31.5).abs() < 0.01);
    });
}

#[gpui::test]
fn a_change_is_taken_back_and_done_again(cx: &mut TestAppContext) {
    let (_, sent, cx) = open(cx, Firmware::CURRENT, Page::Mic);
    let param = Param::CompressorGain;
    // One drag sends many values, and is one change.
    drag(cx, Control::Param(param), 60.0, Modifiers::default());
    let changed = last_settings(&sent).sound.get(param);
    click(cx, "undo");
    assert_eq!(last_settings(&sent).sound.get(param), 3.0);
    click(cx, "redo");
    assert_eq!(last_settings(&sent).sound.get(param), changed);
    cx.simulate_keystrokes("ctrl-z");
    cx.run_until_parked();
    assert_eq!(last_settings(&sent).sound.get(param), 3.0);
}

#[gpui::test]
fn the_plain_mic_is_heard_for_a_moment_and_nothing_is_lost(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, Firmware::CURRENT, Page::Mic);
    click(cx, "compressor");
    click(cx, "clean");
    let mine = app.read_with(cx, |app, _| (app.settings.sound.clone(), app.studio.clone()));
    app.update(cx, |app, _| {
        let preset = xdm100_core::settings::Preset { sound: mine.0.clone(), studio: Some(mine.1.clone()) };
        app.presets.insert("Mine".into(), preset);
        app.base = Some("Mine".into());
    });
    requests(&sent);
    click(cx, "compare-1");
    assert!(last_try(&sent).unwrap().sound.enabled.is_empty());
    app.read_with(cx, |app, _| {
        assert!(!app.studio.on);
        assert_eq!(app.sound_name(), ("Mine".into(), false));
    });
    click(cx, "compare-0");
    assert_eq!(last_try(&sent), None);
    app.read_with(cx, |app, _| assert_eq!((app.settings.sound.clone(), app.studio.clone()), mine));
    // A dial that is turned while everyone hears the plain mic makes a new sound from there, and that one is saved.
    click(cx, "compare-1");
    requests(&sent);
    click(cx, "compressor");
    let sent = requests(&sent);
    assert_eq!(sent.first(), Some(&Request::Try(None)));
    let saved = sent.iter().rev().find_map(|r| if let Request::Set(s) = r { Some(s.sound.enabled.clone()) } else { None });
    assert_eq!(saved, Some([Effect::Compressor].into()));
    app.read_with(cx, |app, _| assert!(app.kept.is_none() && !app.studio.on));
    // A call that starts ends it too, and the window follows.
    click(cx, "compare-1");
    app.update(cx, |app, cx| {
        (app.edited, app.studio_edited) = (None, None);
        app.receive(Update::Service(Event::State(State { own: None, ..app.state.clone() })), cx);
        assert!(app.kept.is_none());
    });
}

#[gpui::test]
fn one_point_of_the_equaliser_is_left_out(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Mic);
    show(&app, cx, Step::Equaliser);
    app.update(cx, |app, cx| app.edit_band(3, cx, |b| b.gain = 6.0));
    app.update(cx, |app, cx| {
        app.band = 3;
        cx.notify();
    });
    cx.run_until_parked();
    click(cx, "band-here");
    let band = last_studio(&sent).eq.bands[3];
    assert!(!band.on && band.gain == 6.0);
    assert_eq!(band.gain_at(3500.0, 48_000.0), 0.0);
    // Moving it asks for it again.
    drag(cx, Control::BandGain(3), -20., Modifiers::default());
    assert!(last_studio(&sent).eq.bands[3].on);
}

/// What someone needs while they talk is there before they scroll.
#[gpui::test]
fn a_small_window_starts_with_the_dials(cx: &mut TestAppContext) {
    let (app, _, cx) = open(cx, Firmware::CURRENT, Page::Mic);
    cx.simulate_resize(size(px(760.), px(540.)));
    for (step, picture, id) in [
        (Step::Gate, "levels", "gate-here"),
        (Step::Compressor, "levels", "compressor-here"),
        (Step::Equaliser, "equaliser-plot", "band-here"),
    ] {
        show(&app, cx, step);
        for id in [picture, id, "step-9"] {
            let at = cx.debug_bounds(id).unwrap_or_else(|| panic!("{id} in {step:?}"));
            assert!(at.bottom() < px(540.), "{id} in {step:?} ends at {:?}", at.bottom());
        }
    }
}

#[gpui::test]
fn a_changed_sound_goes_back_to_how_it_was_saved(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, Firmware::CURRENT, Page::Mic);
    app.update(cx, |app, cx| {
        let preset = xdm100_core::settings::Preset {
            sound: app.settings.sound.clone(),
            studio: Some(app.studio.clone()),
        };
        app.presets.insert("Mine".into(), preset);
        app.use_sound("Mine", cx);
    });
    cx.run_until_parked();
    assert!(!on_screen(cx, "revert-preset"));
    drag(cx, Control::Param(Param::CompressorGain), 60.0, Modifiers::default());
    app.read_with(cx, |app, _| assert_eq!(app.sound_name(), ("Mine".into(), true)));
    requests(&sent);
    click(cx, "revert-preset");
    assert_eq!(last_settings(&sent).sound.get(Param::CompressorGain), 3.0);
    // A saved sound is thrown away only after a yes.
    click(cx, "forget-Mine");
    app.read_with(cx, |app, _| assert!(app.presets.contains_key("Mine")));
    click(cx, "forget-no");
    app.read_with(cx, |app, _| assert!(app.presets.contains_key("Mine")));
}

fn last_calls(sent: &Sent) -> CallSettings {
    let sets = sent.service.try_iter().filter_map(|r| match r {
        Request::SetCalls(calls) => Some(calls),
        _ => None,
    });
    sets.last().expect("a SetCalls request")
}

fn tell(app: &Entity<MicApp>, cx: &mut VisualTestContext, event: Event) {
    app.update(cx, |app, cx| app.receive(Update::Service(event), cx));
    cx.run_until_parked();
}

fn talk() -> Talk {
    Talk { you_secs: 60.0, them_secs: 40.0, lane: vec![[80, 0], [0, 90]], ..Talk::default() }
}

#[gpui::test]
fn what_happens_in_a_call_is_chosen(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Calls);
    click(cx, "call-music");
    assert!(last_calls(&sent).pause_music);
    click(cx, "call-pedals");
    assert!(!last_calls(&sent).no_pedals);
    click(cx, "call-nudge-2");
    assert_eq!(last_calls(&sent).nudge_minutes, Some(3));
    click(cx, "call-nudge-0");
    assert_eq!(last_calls(&sent).nudge_minutes, None);
    click(cx, "call-sound");
    click(cx, "call-sound-1");
    assert_eq!(last_calls(&sent).preset.as_deref(), Some("Clean"));
    click(cx, "call-sound");
    click(cx, "call-sound-0");
    assert_eq!(last_calls(&sent).preset, None);
    // What the service says does not take the change back.
    app.read_with(cx, |app, _| assert!(app.calls.pause_music));
}

#[gpui::test]
fn calls_says_nothing_before_the_service_answers(cx: &mut TestAppContext) {
    let (app, _sent, cx) = open(cx, OLD, Page::Calls);
    app.update(cx, |app, cx| app.receive(Update::Connected(false), cx));
    for (width, height) in [(3052., 1648.), (1280., 800.), (760., 540.)] {
        cx.simulate_resize(size(px(width), px(height)));
        cx.run_until_parked();
        assert!(on_screen(cx, "calls-waiting") && !on_screen(cx, "call-music"), "at {width}");
    }
    app.update(cx, |app, cx| app.receive(Update::Connected(true), cx));
    cx.simulate_resize(size(px(3052.), px(1648.)));
    cx.run_until_parked();
    assert!(on_screen(cx, "calls-waiting"), "writing ListCalls is not an answer");
    tell(&app, cx, Event::Call(None));
    assert!(on_screen(cx, "calls-waiting"), "still waiting for history");
    tell(&app, cx, Event::PastCalls(vec![]));
    assert!(!on_screen(cx, "calls-waiting"));
    // The choice stands near its name, however wide the window is.
    let [music, sound] = ["call-music", "call-sound"].map(|id| cx.debug_bounds(id).expect(id));
    assert!(sound.right() - music.left() < px(800.), "{sound:?} from {music:?}");
}

#[gpui::test]
fn calls_can_retry_and_wait_for_either_answer_first(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Calls);
    app.update(cx, |app, cx| {
        app.receive(Update::Connected(false), cx);
        app.receive(Update::Connected(true), cx);
    });
    tell(&app, cx, Event::CallHistoryError("Could not read history".into()));
    assert!(on_screen(cx, "retry-calls") && !on_screen(cx, "call-music"));
    requests(&sent);
    click(cx, "retry-calls");
    assert_eq!(requests(&sent), [Request::ListCalls]);
    tell(&app, cx, Event::PastCalls(vec![]));
    assert!(on_screen(cx, "calls-waiting") && !on_screen(cx, "call-music"));
    tell(&app, cx, Event::Call(None));
    assert!(on_screen(cx, "call-music"));
}

#[gpui::test]
fn calls_drops_stale_live_controls_on_disconnect(cx: &mut TestAppContext) {
    let (app, _, cx) = open(cx, OLD, Page::Calls);
    tell(&app, cx, Event::Call(Some(Call { app: "Teams".into(), notes: true, ..Call::default() })));
    assert!(!on_screen(cx, "calls-waiting"));
    app.update(cx, |app, cx| app.receive(Update::Connected(false), cx));
    cx.run_until_parked();
    assert!(on_screen(cx, "calls-waiting"));
    app.read_with(cx, |app, _| assert!(app.call.is_none()));
    app.update(cx, |app, cx| app.receive(Update::Connected(true), cx));
    tell(&app, cx, Event::Call(Some(Call { app: "Zoom".into(), ..Call::default() })));
    assert!(!on_screen(cx, "calls-waiting"), "a real call takes priority over loading history");
}

#[gpui::test]
fn programs_are_added_and_removed(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Calls);
    click(cx, "call-app-zoom");
    assert!(!last_calls(&sent).apps.contains("zoom"));
    let listeners = ["Brave", "Teams"].map(|name| Listener { id: 1, name: name.into(), hears: Hears::Xdm100, plain: false });
    tell(&app, cx, Event::State(State { listeners: listeners.into(), ..State::default() }));
    assert!(!on_screen(cx, "call-add-Teams"));
    // The program in the call going on may use another name.
    tell(&app, cx, Event::Call(Some(Call { listener: Some(1), ..Call::default() })));
    assert!(!on_screen(cx, "call-add-Brave"));
    tell(&app, cx, Event::Call(None));
    click(cx, "call-add-Brave");
    assert!(last_calls(&sent).is_call_app("Brave"));
    assert!(!on_screen(cx, "call-add-Brave"));
    click(cx, "call-app-name");
    cx.simulate_input("Jitsi");
    click(cx, "call-app-add");
    assert!(last_calls(&sent).apps.contains("jitsi"));
    click(cx, "call-app-name");
    cx.simulate_input("Mumble");
    cx.simulate_keystrokes("enter");
    assert!(last_calls(&sent).apps.contains("mumble"));
}

#[gpui::test]
fn notes_are_thrown_away_only_after_a_yes(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Calls);
    assert!(!on_screen(cx, "notes"));
    let call = Call { app: "Teams".into(), secs: 100.0, talk: talk(), ..Call::default() };
    tell(&app, cx, Event::Call(Some(call.clone())));
    click(cx, "notes");
    assert_eq!(requests(&sent), [Request::CallNotes(true)]);
    tell(&app, cx, Event::Call(Some(Call { notes: true, ..call })));
    click(cx, "notes-stop");
    click(cx, "notes-keep");
    assert_eq!(requests(&sent), []);
    click(cx, "notes-stop");
    click(cx, "notes-drop");
    assert_eq!(requests(&sent), [Request::CallNotes(false)]);
    // The next call does not start with the question open.
    click(cx, "notes-stop");
    tell(&app, cx, Event::Call(None));
    app.read_with(cx, |app, _| assert_eq!(app.confirm, None));
}

#[gpui::test]
fn past_calls_open_and_are_forgotten_after_a_yes(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Calls);
    let past = |started_unix, recording: Option<&str>| PastCall {
        app: "Teams".into(),
        started_unix,
        secs: 100.0,
        talk: talk(),
        recording: recording.map(Into::into),
        ..PastCall::default()
    };
    let folder = PathBuf::from("/recordings/call");
    let kept = past(5, folder.to_str());
    tell(&app, cx, Event::PastCalls(vec![kept.clone(), past(4, Some("/not/there"))]));
    assert!(!on_screen(cx, "call-recording"), "no unverified link while the Library loads");
    tell(&app, cx, Event::Recordings(vec![recording("newer", 9), recording("call", 5)]));
    requests(&sent);
    // The call that just ended is open.
    assert!(on_screen(cx, "call-recording"));
    click(cx, "call-1");
    assert!(!on_screen(cx, "call-recording"));
    click(cx, "call-forget");
    click(cx, "call-forget-no");
    assert_eq!(requests(&sent), []);
    click(cx, "call-forget");
    click(cx, "call-forget-yes");
    assert_eq!(requests(&sent), [Request::ForgetCall(4)]);
    click(cx, "call-0");
    click(cx, "call-settings");
    click(cx, "calls-clear");
    click(cx, "calls-clear-no");
    assert_eq!(requests(&sent), []);
    click(cx, "calls-clear");
    click(cx, "calls-clear-yes");
    assert_eq!(requests(&sent), [Request::ClearCalls]);
    click(cx, "call-recording");
    // Its recording opens, not the newest one.
    app.read_with(cx, |app, _| {
        assert_eq!(app.page, Page::Recordings);
        assert_eq!(app.recording().unwrap().name, "call");
    });
}

#[gpui::test]
fn a_past_call_is_found_by_its_name(cx: &mut TestAppContext) {
    let (app, _, cx) = open(cx, OLD, Page::Calls);
    let past = |started_unix, name: &str| PastCall { app: "Teams".into(), name: name.into(), started_unix, ..PastCall::default() };
    tell(&app, cx, Event::PastCalls((1..9).rev().map(|i| past(i, if i == 3 { "Garden plan" } else { "" })).collect()));
    click(cx, "call-search");
    cx.simulate_input("garden");
    cx.run_until_parked();
    assert!(on_screen(cx, "call-5") && !on_screen(cx, "call-0"));
    click(cx, "call-5");
    app.read_with(cx, |app, _| assert_eq!(app.selected_call, Some(3)));
}

#[gpui::test]
fn the_strip_of_the_call_has_three_states(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Calls);
    tell(&app, cx, Event::PastCalls(vec![PastCall { app: "Teams".into(), started_unix: 5, ..PastCall::default() }]));
    assert!(on_screen(cx, "call-ready") && !on_screen(cx, "call-timeline"));
    let state = State { mic: Some(xdm100_core::ipc::MicState { firmware: xdm100_core::protocol::Firmware::CURRENT, muted: false }), ..State::default() };
    tell(&app, cx, Event::State(state));
    let call = Call { app: "Teams".into(), secs: 100.0, talk: talk(), ..Call::default() };
    tell(&app, cx, Event::Call(Some(call.clone())));
    assert!(!on_screen(cx, "call-ready") && on_screen(cx, "call-timeline") && !on_screen(cx, "call-recording-band"));
    assert!(on_screen(cx, "call-loudness"));
    requests(&sent);
    click(cx, "call-mute");
    assert_eq!(requests(&sent), [Request::Mute(true)]);
    tell(&app, cx, Event::Call(Some(Call { notes: true, ..call })));
    assert!(on_screen(cx, "call-recording-band") && !on_screen(cx, "call-marked"), "an empty list says nothing");
    app.update(cx, |app, cx| {
        app.call.as_mut().unwrap().mark_secs = vec![12.0];
        cx.notify();
    });
    cx.run_until_parked();
    assert!(on_screen(cx, "call-marked"));
}

#[gpui::test]
fn a_long_history_starts_short(cx: &mut TestAppContext) {
    let (app, _, cx) = open(cx, OLD, Page::Calls);
    cx.simulate_resize(size(px(1280.), px(6000.)));
    let calls = (0..50).rev().map(|started_unix| PastCall { started_unix, ..PastCall::default() });
    tell(&app, cx, Event::PastCalls(calls.collect()));
    assert!(on_screen(cx, "call-39") && !on_screen(cx, "call-40"));
    click(cx, "calls-all");
    app.read_with(cx, |app, _| assert!(app.all_calls));
    assert!(on_screen(cx, "call-49") && !on_screen(cx, "calls-all"));
}

#[gpui::test]
fn a_past_call_is_read_while_another_goes_on(cx: &mut TestAppContext) {
    let (app, _, cx) = open(cx, OLD, Page::Calls);
    tell(&app, cx, Event::PastCalls(vec![PastCall { started_unix: 4, ..PastCall::default() }]));
    tell(&app, cx, Event::Call(Some(Call::default())));
    assert!(!on_screen(cx, "call-forget"), "the call going on comes first");
    click(cx, "call-0");
    assert!(on_screen(cx, "call-forget"));
    click(cx, "call-now");
    assert!(!on_screen(cx, "call-forget"));
}

#[gpui::test]
fn a_sound_gets_another_name_and_keeps_its_place(cx: &mut TestAppContext) {
    let (app, _, cx) = open(cx, OLD, Page::Mic);
    app.update(cx, |app, cx| {
        app.presets.insert("Mine".into(), Preset::default());
        app.presets.insert("Other".into(), Preset::default());
        app.base = Some("Mine".into());
        cx.notify();
    });
    cx.run_until_parked();
    let rename = |cx: &mut VisualTestContext, from: &str, to: &str| {
        click(cx, &format!("rename-{from}"));
        // The old name is marked, so the first letter replaces it.
        cx.simulate_input(to);
        click(cx, "rename-yes");
    };
    rename(cx, "Mine", "Evening");
    app.read_with(cx, |app, _| {
        assert_eq!(app.presets.keys().collect::<Vec<_>>(), ["Evening", "Other"]);
        assert_eq!(app.base.as_deref(), Some("Evening"));
        assert_eq!(app.problem, None);
    });
    rename(cx, "Evening", "Other");
    app.read_with(cx, |app, _| {
        assert_eq!(app.presets.len(), 2, "no sound is written over");
        assert!(app.problem.is_some());
    });
}

#[gpui::test]
fn undo_says_what_it_takes_back(cx: &mut TestAppContext) {
    let (app, _, cx) = open(cx, OLD, Page::Mic);
    app.read_with(cx, |app, _| assert_eq!(app.going_back(false), None));
    app.update(cx, |app, cx| app.edit_studio(cx, |s| {
        s.on = true;
        s.clean.on = !s.clean.on;
    }));
    let words = app.read_with(cx, |app, _| app.going_back(false)).expect("something to take back");
    assert_ne!(words, "the last change");
    // Not while a name is typed.
    click(cx, "save-preset");
    cx.simulate_input("Two words");
    cx.simulate_keystrokes("ctrl-z ctrl-backspace");
    app.read_with(cx, |app, _| {
        assert_eq!(app.naming.as_deref(), Some("Two "));
        assert!(app.going_back(false).is_some());
    });
    cx.simulate_keystrokes("ctrl-a x escape");
    app.update(cx, |app, cx| app.go_back(false, cx));
    app.read_with(cx, |app, _| assert!(app.going_back(false).is_none() && app.going_back(true).is_some()));
}

/// Three paragraphs: "Um, first point here", "second point" after a long pause, and an answer.
fn transcript() -> Transcript {
    let said = |who, from: f64, text: &str| Said {
        who,
        words: text.split(' ').enumerate().map(|(i, word)| Word {
            start: from + i as f64 * 0.5,
            end: from + i as f64 * 0.5 + 0.4,
            text: word.into(),
        }).collect(),
    };
    Transcript {
        said: vec![
            said(Some(Who::You), 1.0, "Um, first point here"),
            said(Some(Who::You), 10.0, "second point"),
            said(Some(Who::Them), 11.5, "I agree"),
        ],
        cuts: vec![],
    }
}

fn open_transcript(cx: &mut TestAppContext) -> (Entity<MicApp>, Sent, &mut VisualTestContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Recordings);
    app.update(cx, |app, cx| {
        app.receive(Update::Service(Event::Recordings(vec![recording("one", 1)])), cx);
        app.reading.mock_frames = Some(60 * 48_000);
        let answer = Event::Transcript { dir: "/recordings/one".into(), transcript: Some(transcript()) };
        app.receive(Update::Service(answer), cx);
    });
    cx.run_until_parked();
    assert!(requests(&sent).contains(&Request::GetTranscript("/recordings/one".into())));
    (app, sent, cx)
}

/// The left end of a paragraph, which is in its first word.
fn first_word(cx: &mut VisualTestContext, row: &'static str) -> Point<Pixels> {
    let area = cx.debug_bounds(row).unwrap();
    point(area.left() + px(4.), area.center().y)
}

fn last_cuts(sent: &Sent) -> Vec<[f64; 2]> {
    let mut cuts = requests(sent).into_iter().filter_map(|r| match r {
        Request::SetCuts { cuts, .. } => Some(cuts),
        _ => None,
    });
    cuts.next_back().expect("a SetCuts request")
}

#[gpui::test]
fn chosen_words_are_left_out_and_come_back(cx: &mut TestAppContext) {
    let (app, sent, cx) = open_transcript(cx);
    let (from, to) = (first_word(cx, "said-1"), first_word(cx, "said-2"));
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
    click(cx, "copy-words");
    assert_eq!(cx.read_from_clipboard().and_then(|c| c.text()).as_deref(), Some("second point I"));
    click(cx, "cut-words");
    let cuts = last_cuts(&sent);
    assert_eq!(cuts.len(), 1);
    assert!(cuts[0][0] < 10.0 && cuts[0][1] > 11.9 && cuts[0][1] < 12.0, "{cuts:?}");
    // The same words come back at once, or later with a double click on any of them.
    click(cx, "keep-words");
    assert!(last_cuts(&sent).is_empty());
    click(cx, "undo-cut");
    click(cx, "choose-none");
    assert!(!on_screen(cx, "keep-words"));
    double_click(cx, from);
    requests(&sent);
    click(cx, "keep-words");
    assert!(last_cuts(&sent).is_empty());
    click(cx, "undo-cut");
    assert_eq!(last_cuts(&sent), cuts);
    click(cx, "keep-all");
    assert!(last_cuts(&sent).is_empty());
    app.update(cx, |app, _| assert!(app.reading.cuts().is_empty()));
}

fn double_click(cx: &mut VisualTestContext, at: Point<Pixels>) {
    for click_count in [1, 2] {
        cx.simulate_event(MouseDownEvent { button: MouseButton::Left, position: at, click_count, ..MouseDownEvent::default() });
        cx.simulate_event(MouseUpEvent { button: MouseButton::Left, position: at, click_count, ..MouseUpEvent::default() });
    }
    cx.run_until_parked();
}

#[gpui::test]
fn a_double_click_takes_one_word_and_a_shaking_hand_none(cx: &mut TestAppContext) {
    let (app, _, cx) = open_transcript(cx);
    let at = first_word(cx, "said-1");
    double_click(cx, at);
    app.read_with(cx, |app, _| assert_eq!(app.reading.chosen, Some(((1, 0), (1, 0)))));
    for (by, chosen) in [(2., None), (9., Some(((1, 0), (1, 0))))] {
        cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_move(at + point(px(by), px(0.)), MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(at + point(px(by), px(0.)), MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        app.read_with(cx, |app, _| assert_eq!(app.reading.chosen, chosen, "moved by {by}"));
    }
}

#[gpui::test]
fn a_crossed_out_word_can_be_heard(cx: &mut TestAppContext) {
    let (app, sent, cx) = open_transcript(cx);
    let cut = Transcript { cuts: vec![[9.0, 11.45]], ..transcript() };
    tell(&app, cx, Event::Transcript { dir: "/recordings/one".into(), transcript: Some(cut) });
    playing(&app, cx);
    requests(&sent);
    let at = first_word(cx, "said-1");
    cx.simulate_click(at, Modifiers::default());
    cx.run_until_parked();
    app.update(cx, |app, cx| app.follow(cx));
    assert_eq!(requests(&sent), [Request::SeekRecording(10.0)], "and it is not skipped");
}

fn playing(app: &Entity<MicApp>, cx: &mut VisualTestContext) {
    app.update(cx, |app, cx| {
        let mut state = app.state.clone();
        state.recorder.playing = Some("/recordings/one/mix.wav".into());
        state.recorder.play_duration_secs = 60.0;
        app.receive(Update::Service(Event::State(state)), cx);
    });
    cx.run_until_parked();
}

#[gpui::test]
fn a_recording_plays_faster(cx: &mut TestAppContext) {
    let (app, sent, cx) = open_transcript(cx);
    playing(&app, cx);
    requests(&sent);
    click(cx, "play-speed");
    let row = cx.debug_bounds("play-speed").unwrap();
    // The third of four, in the list under the button.
    app.update(cx, |app, cx| app.set_play_speed(1.5, cx));
    assert!(row.size.width > px(0.));
    assert_eq!(requests(&sent), [Request::PlaySpeed(1.5)]);
    app.read_with(cx, |app, _| assert_eq!(app.play_speed(), 1.5));
}

#[gpui::test]
fn the_library_shows_the_voice_where_there_is_room(cx: &mut TestAppContext) {
    let (app, sent, cx) = open_transcript(cx);
    cx.simulate_resize(size(px(1896.), px(1000.)));
    cx.run_until_parked();
    requests(&sent);
    assert!(!on_screen(cx, "land"));
    cx.simulate_resize(size(px(3052.), px(1648.)));
    cx.run_until_parked();
    let asked = last_study(&sent);
    assert_eq!((asked.dir.clone(), asked.from), (PathBuf::from("/recordings/one"), None));
    cx.run_until_parked();
    assert!(!requests(&sent).iter().any(|r| matches!(r, Request::Study(_))), "it asks once");
    tell(&app, cx, Event::Study(Box::new(study(20.0, asked.studio))));
    assert!(on_screen(cx, "land") && on_screen(cx, "shown-part"));
    playing(&app, cx);
    requests(&sent);
    click(cx, "land");
    let all = requests(&sent);
    assert!(matches!(all[..], [Request::SeekRecording(at)] if (20.0..32.0).contains(&at)), "{all:?}");
    // The picture goes on with the sound.
    app.update(cx, |app, _| app.follow_land(50.0));
    assert_eq!(last_study(&sent).from, Some(50.0));
}

#[gpui::test]
fn one_press_removes_pauses_and_fillers(cx: &mut TestAppContext) {
    let (_, sent, cx) = open_transcript(cx);
    click(cx, "cut-pauses");
    let pauses = last_cuts(&sent);
    assert!(pauses.iter().any(|[a, b]| *a > 2.9 && *b < 10.0 && b - a > 6.0), "{pauses:?}");
    click(cx, "cut-fillers");
    assert!(last_cuts(&sent).iter().any(|[a, b]| *a <= 1.0 && *b >= 1.4));
}

#[gpui::test]
fn a_click_jumps_while_it_plays_and_cuts_are_skipped(cx: &mut TestAppContext) {
    let (app, sent, cx) = open_transcript(cx);
    let at = first_word(cx, "said-1");
    cx.simulate_click(at, Modifiers::default());
    cx.run_until_parked();
    assert_eq!(requests(&sent), [Request::PlayRecording(Some("/recordings/one/mix.wav".into()))]);
    app.read_with(cx, |app, _| assert_eq!(app.reading.chosen, None));
    app.update(cx, |app, cx| {
        let mut state = app.state.clone();
        state.recorder.playing = Some("/recordings/one/mix.wav".into());
        state.recorder.play_duration_secs = 60.0;
        app.receive(Update::Service(Event::State(state)), cx);
    });
    assert_eq!(requests(&sent), [Request::SeekRecording(10.0)], "only once the file is open");
    cx.simulate_click(at, Modifiers::default());
    cx.run_until_parked();
    assert_eq!(requests(&sent), [Request::SeekRecording(10.0)]);
    double_click(cx, at);
    requests(&sent);
    click(cx, "cut-words");
    let cut = last_cuts(&sent)[0];
    app.update(cx, |app, cx| app.follow(cx));
    assert_eq!(requests(&sent), [Request::SeekRecording(cut[1])]);
}

#[gpui::test]
fn search_counts_and_steps_through_the_hits(cx: &mut TestAppContext) {
    let (app, _, cx) = open_transcript(cx);
    click(cx, "search-words");
    cx.simulate_input("POINT");
    cx.run_until_parked();
    app.update(cx, |app, _| assert_eq!(app.reading.place_in_hits(), (0, 2)));
    click(cx, "hit-next");
    app.update(cx, |app, _| assert_eq!(app.reading.place_in_hits(), (1, 2)));
    click(cx, "hit-next");
    click(cx, "hit-back");
    app.update(cx, |app, _| assert_eq!(app.reading.place_in_hits(), (1, 2)));
    click(cx, "search-words");
    cx.simulate_keystrokes("escape");
    app.update(cx, |app, _| assert_eq!(app.reading.place_in_hits().1, 0));
}

fn words_state(app: &Entity<MicApp>, cx: &mut VisualTestContext, change: impl FnOnce(&mut WordsState)) {
    app.update(cx, |app, cx| {
        let mut state = app.state.clone();
        change(&mut state.words);
        app.receive(Update::Service(Event::State(state)), cx);
    });
    cx.run_until_parked();
}

#[gpui::test]
fn a_recording_without_a_transcript_offers_one(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Recordings);
    let dir = PathBuf::from("/recordings/one");
    app.update(cx, |app, cx| {
        app.receive(Update::Service(Event::Recordings(vec![recording("one", 1)])), cx);
        app.receive(Update::Service(Event::Transcript { dir: dir.clone(), transcript: None }), cx);
    });
    cx.run_until_parked();
    assert!(on_screen(cx, "get-model") && !on_screen(cx, "transcribe"));
    words_state(&app, cx, |w| w.model = Model::Ready);
    requests(&sent);
    click(cx, "transcribe");
    click(cx, "transcribe-new");
    let made = requests(&sent);
    assert_eq!(made[0], Request::Transcribe(dir.clone()));
    assert!(matches!(&made[1], Request::SetWords(s) if s.transcribe_new));
    words_state(&app, cx, |w| w.working = Some((dir.clone(), 0.4)));
    click(cx, "stop-transcript");
    words_state(&app, cx, |w| {
        w.working = None;
        w.waiting = vec![dir.clone()];
    });
    click(cx, "stop-transcript");
    assert_eq!(requests(&sent), [Request::StopTranscript(dir.clone()), Request::StopTranscript(dir)]);
}

#[gpui::test]
fn the_dictation_page_downloads_starts_and_deletes(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Dictation);
    click(cx, "download-model");
    words_state(&app, cx, |w| w.model = Model::Downloading { done: 5, total: 10 });
    click(cx, "stop-download");
    words_state(&app, cx, |w| w.model = Model::Failed("It stopped.".into()));
    assert!(on_screen(cx, "model-failed"));
    click(cx, "download-model");
    click(cx, "drop-download");
    use Request::{Dictate, DownloadModel, RemoveModel};
    assert_eq!(requests(&sent), [DownloadModel, RemoveModel, DownloadModel, RemoveModel]);
    words_state(&app, cx, |w| w.model = Model::Ready);
    click(cx, "dictate");
    words_state(&app, cx, |w| {
        w.dictation = Dictation::Listening;
        w.last_words = "Hello there.".into();
    });
    click(cx, "dictate");
    assert_eq!(requests(&sent), [Dictate(true), Dictate(false)]);
    click(cx, "copy-last");
    assert_eq!(cx.read_from_clipboard().and_then(|c| c.text()).as_deref(), Some("Hello there."));
    app.update(cx, |app, cx| app.open_page(Page::Firmware, cx));
    cx.run_until_parked();
    requests(&sent);
    click(cx, "delete-model");
    assert!(requests(&sent).is_empty(), "it asks first");
    click(cx, "delete-model-yes");
    assert_eq!(requests(&sent), [RemoveModel]);
}

#[gpui::test]
fn dictated_words_are_put_right_copied_and_forgotten(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Dictation);
    words_state(&app, cx, |w| {
        w.model = Model::Ready;
        (w.last_at, w.last_words) = (50, "Try mobile nav, please.".into());
        w.earlier = vec![xdm100_core::words::Passage { at: 20, text: "Earlier words.".into() }];
    });
    click(cx, "copy-earlier-0");
    assert_eq!(cx.read_from_clipboard().and_then(|c| c.text()).as_deref(), Some("Earlier words."));
    click(cx, "fix-last");
    click(cx, "word-1");
    click(cx, "word-2");
    cx.simulate_input("MobileNAV");
    click(cx, "mend-always");
    click(cx, "forget-0");
    let made = requests(&sent);
    assert!(matches!(&made[0], Request::SetWords(s) if s.vocabulary == ["MobileNAV"]));
    assert_eq!(made[1..], [Request::SetPassage { at: 50, text: "Try MobileNAV, please.".into() }, Request::SetPassage { at: 20, text: String::new() }]);
}

#[gpui::test]
fn dictation_options_and_names_are_saved(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Dictation);
    words_state(&app, cx, |w| w.model = Model::Ready);
    click(cx, "type-text-1");
    click(cx, "term");
    cx.simulate_input("ForNAV, Business Central");
    cx.simulate_keystrokes("enter");
    click(cx, "term-0");
    let last = requests(&sent).into_iter().filter_map(|r| match r {
        Request::SetWords(settings) => Some(settings),
        _ => None,
    }).next_back();
    assert_eq!(
        last,
        Some(WordsSettings { vocabulary: vec!["Business Central".into()], type_text: false, transcribe_new: false })
    );
}

fn study(from: f64, studio: Studio) -> Study {
    let rows = 480;
    let hill = |i: usize| if (100..400).contains(&(i / SPECTRUM)) { 180 } else { 60 };
    Study {
        dir: "/recordings/one".into(),
        speaker: None,
        from,
        secs: 12.0,
        untouched: true,
        total: 60.0,
        before: (0..rows * SPECTRUM).map(hill).collect(),
        after: (0..rows * SPECTRUM).map(|i| hill(i) / 2).collect(),
        pitch: vec![110.0; rows],
        portrait: Portrait {
            speech: 12.5,
            pitch: Some([85.0, 110.0, 150.0]),
            melody: 2.0,
            pace: Some(4.0),
            pauses: 9.0,
            noise: 30.0,
            echo: Some(0.3),
        },
        change: Change {
            tone: vec![(100.0, [4.0, 2.0]), (1000.0, [0.0, 0.0]), (8000.0, [-4.0, 0.0])],
            sharp: Some([-9.0, -14.0]),
            noise: [30.0, 55.0],
        },
        fitted: Some(Studio { on: true, ..Studio::default() }),
        studio,
        error: None,
    }
}

/// The Voice page with a recording of a minute on it.
fn voice_page(cx: &mut TestAppContext) -> (Entity<MicApp>, Sent, &mut VisualTestContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Voice);
    tell(&app, cx, Event::Recordings(vec![recording("one", 1)]));
    let wanted = last_study(&sent);
    assert_eq!((wanted.dir.to_str(), wanted.from), (Some("/recordings/one"), None));
    tell(&app, cx, Event::Study(Box::new(study(20.0, wanted.studio))));
    (app, sent, cx)
}

fn last_study(sent: &Sent) -> StudyRequest {
    let asked = sent.service.try_iter().filter_map(|r| if let Request::Study(s) = r { Some(s) } else { None });
    asked.last().expect("a Study request")
}

fn last_taste(sent: &Sent) -> Option<Taste> {
    let asked = sent.service.try_iter().filter_map(|r| if let Request::Taste(t) = r { Some(t) } else { None });
    asked.last().expect("a Taste request")
}

#[gpui::test]
fn the_voice_page_draws_a_recording_at_every_size(cx: &mut TestAppContext) {
    let (_, _, cx) = voice_page(cx);
    // With the height for both, the dials and what was measured need no tabs.
    for (width, height, tabs) in [(1280., 3600., false), (1160., 3600., false), (1280., 900., true), (760., 3600., false)] {
        cx.simulate_resize(size(px(width), px(height)));
        cx.run_until_parked();
        assert_eq!(on_screen(cx, "lab-part-1"), tabs, "{width} x {height}");
        for id in ["land", "lab-before", "lab-after", "lab-play", "lab-strip", "try-fitted"] {
            let at = centre(cx, id);
            assert!(at.x < px(width) && at.x > px(0.), "{id} is off the edge at {width}");
        }
    }
}

#[gpui::test]
fn both_sounds_play_from_where_the_land_is_clicked(cx: &mut TestAppContext) {
    let (app, sent, cx) = voice_page(cx);
    click(cx, "lab-play");
    assert!(!last_taste(&sent).expect("a sound").processed);
    click(cx, "lab-after");
    assert!(last_taste(&sent).expect("a sound").processed);
    click(cx, "lab-through-2");
    assert_eq!(last_taste(&sent).expect("a sound").through, Through::Laptop);
    // The land stands on the lower edge of its picture, over the words.
    let front = point(centre(cx, "land").x, cx.debug_bounds("land").unwrap().bottom() - px(110.));
    cx.simulate_click(front, Modifiers::default());
    let sought = requests(&sent);
    assert!(matches!(sought.as_slice(), [Request::SeekTaste(at)] if (1.0..11.0).contains(at)), "{sought:?}");
    click(cx, "lab-play");
    assert_eq!(last_taste(&sent), None);
    // Leaving the page is silence too.
    click(cx, "lab-play");
    app.update(cx, |app, cx| app.open_page(Page::Pads, cx));
    assert_eq!(last_taste(&sent), None);
}

#[gpui::test]
fn a_drag_turns_the_land_and_plays_nothing(cx: &mut TestAppContext) {
    let (_, sent, cx) = voice_page(cx);
    let from = centre(cx, "land");
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_move(from + point(px(80.), px(10.)), MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(from + point(px(80.), px(10.)), MouseButton::Left, Modifiers::default());
    assert_eq!(requests(&sent), []);
}

#[gpui::test]
fn a_tried_sound_is_heard_by_others_only_when_it_is_used(cx: &mut TestAppContext) {
    let (app, sent, cx) = voice_page(cx);
    drag(cx, Control::TryBand(3), 40.0, Modifiers::default());
    let sent_so_far = requests(&sent);
    assert!(!sent_so_far.iter().any(|r| matches!(r, Request::SetStudio(_))), "{sent_so_far:?}");
    let first = sent_so_far.iter().find_map(|r| if let Request::Study(s) = r { Some(s.clone()) } else { None });
    // One question at a time, and the answer brings the last one.
    tell(&app, cx, Event::Study(Box::new(study(20.0, first.expect("a study").studio))));
    let last = last_study(&sent);
    assert_eq!(last.from, Some(20.0));
    assert!(last.studio.eq.bands[3].gain > 3.0);
    click(cx, "use-try");
    assert_eq!(last_studio(&sent), last.studio);
    tell(&app, cx, Event::Study(Box::new(study(20.0, last.studio))));
    click(cx, "try-fitted");
    assert!(last_study(&sent).studio.on);
}

#[gpui::test]
fn another_part_of_a_long_recording_is_looked_at(cx: &mut TestAppContext) {
    let (_, sent, cx) = voice_page(cx);
    click(cx, "lab-strip");
    let from = last_study(&sent).from.expect("a place");
    assert!((from - 24.0).abs() < 1.5, "{from}");
}

#[gpui::test]
fn without_a_recording_the_voice_is_live_and_a_sample_can_be_made(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Voice);
    assert!(app.read_with(cx, |app, _| app.lab.live));
    click(cx, "lab-record");
    let asked = requests(&sent);
    assert!(asked.iter().any(|r| matches!(r, Request::RecordStart { .. })), "{asked:?}");
    app.update(cx, |app, cx| {
        let mut state = app.state.clone();
        state.recorder.recording = true;
        app.receive(Update::Service(Event::State(state)), cx);
    });
    cx.run_until_parked();
    // The second click of a double click does not end what the first began.
    click(cx, "lab-stop");
    assert!(!requests(&sent).contains(&Request::RecordStop));
    app.update(cx, |app, _| app.recorded_at.set(Instant::now().checked_sub(Duration::from_secs(1))));
    click(cx, "lab-stop");
    assert!(requests(&sent).contains(&Request::RecordStop));
    tell(&app, cx, Event::Recordings(vec![recording("one", 1)]));
    assert_eq!(last_study(&sent).dir.to_str(), Some("/recordings/one"));
    assert!(!app.read_with(cx, |app, _| app.lab.live));
}

#[gpui::test]
fn the_live_voice_is_closed_until_it_is_asked_for(cx: &mut TestAppContext) {
    let (app, _, cx) = open(cx, OLD, Page::Mic);
    assert!(on_screen(cx, "voice-show") && !on_screen(cx, "voice-hide"));
    click(cx, "voice-show");
    assert!(app.read_with(cx, |app, _| app.voice_open));
    assert!(on_screen(cx, "voice-hide") && !on_screen(cx, "voice-show"));
    click(cx, "voice-hide");
    assert!(on_screen(cx, "voice-show"));
    // A laptop has no room for it, open or not.
    cx.simulate_resize(size(px(1896.), px(1000.)));
    cx.run_until_parked();
    assert!(!on_screen(cx, "voice-show") && !on_screen(cx, "voice-hide"));
}

#[gpui::test]
fn mixer_opens_on_call_mix_during_a_call_and_respects_user_choice(cx: &mut TestAppContext) {
    // Open with no call: stays Stream.
    let (app, _, cx) = open(cx, OLD, Page::Mixer);
    app.read_with(cx, |app, _| assert_eq!(app.active_mix, Mix::Stream));
    // A call starts while Mixer is open and nobody has touched it: the page follows to the Call mix.
    let mut state = app.read_with(cx, |app, _| app.state.clone());
    state.mixer.enabled = true;
    state.listeners = vec![Listener { id: 1, name: "Teams".into(), hears: Hears::Xdm100, plain: false }];
    tell(&app, cx, Event::State(state.clone()));
    app.read_with(cx, |app, _| assert_eq!(app.active_mix, Mix::Chat));
    // Leave and open Mixer again while nobody has explicitly picked a mix: opens on Call.
    app.update(cx, |app, cx| {
        app.open_page(Page::Mic, cx);
        app.active_mix = Mix::Stream;
    });
    app.update(cx, |app, cx| app.open_page(Page::Mixer, cx));
    cx.run_until_parked();
    app.read_with(cx, |app, _| assert_eq!(app.active_mix, Mix::Chat));
    // Once the user picks Stream, reopening or fresh state never moves them off it.
    click(cx, "mix-stream");
    app.read_with(cx, |app, _| assert_eq!(app.active_mix, Mix::Stream));
    tell(&app, cx, Event::State(state));
    app.update(cx, |app, cx| app.open_page(Page::Mic, cx));
    app.update(cx, |app, cx| app.open_page(Page::Mixer, cx));
    cx.run_until_parked();
    app.read_with(cx, |app, _| assert_eq!(app.active_mix, Mix::Stream));
}

#[gpui::test]
fn callers_strip_pulls_unrouted_call_program_and_puts_left_out_channels_back(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Mixer);
    cx.simulate_resize(size(px(1896.), px(3600.)));
    cx.run_until_parked();
    let callers = Mixer::default().channels.iter().position(|c| c.source == Source::Virtual(Virtual::Chat)).unwrap();
    let mut state = app.read_with(cx, |app, _| app.state.clone());
    state.mixer.enabled = true;
    state.listeners = vec![Listener { id: 1, name: "Teams".into(), hears: Hears::Xdm100, plain: false }];
    state.apps = vec![AppStream { id: 42, name: "Teams".into(), media: "call".into(), to: None }];
    tell(&app, cx, Event::State(state));
    requests(&sent);
    click(cx, &format!("put-here-{callers}"));
    assert_eq!(requests(&sent), [Request::RouteApp { id: 42, to: Some(Virtual::Chat) }]);
    click(cx, "mix-call");
    requests(&sent);
    // Callers never get their own voices back, by neither way in.
    assert!(on_screen(cx, format!("no-echo-{callers}").leak()) && !on_screen(cx, format!("put-back-{callers}").leak()));
    assert!(on_screen(cx, format!("echo-reason-{callers}").leak()));
    let gap = cx.debug_bounds(format!("no-echo-{callers}").leak()).unwrap();
    assert_eq!(gap.center().y, centre(cx, "link-0").y);
    click(cx, &format!("send-{callers}-call"));
    assert!(requests(&sent).is_empty());
    let pads = Mixer::default().channels.iter().position(|c| c.source == Source::Pads).unwrap();
    click(cx, &format!("send-{pads}-call"));
    assert_eq!(last_mixer(&sent).channels[pads].send(Mix::Chat), Send::Off);
    click(cx, &format!("put-back-{pads}"));
    assert_ne!(last_mixer(&sent).channels[pads].send(Mix::Chat), Send::Off);
}

#[gpui::test]
fn dictation_toolbar_stays_put_while_listening_and_shows_elapsed_time(cx: &mut TestAppContext) {
    let (app, _, cx) = open(cx, OLD, Page::Dictation);
    cx.simulate_resize(size(px(1896.), px(1000.)));
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    words_state(&app, cx, |w| {
        w.model = Model::Ready;
        w.last_at = now.saturating_sub(15);
        w.last_words = "First line.".into();
    });
    let before = centre(cx, "copy-passages").x;
    words_state(&app, cx, |w| w.dictation = Dictation::Listening);
    assert!(!on_screen(cx, "clear-words"), "the words still change");
    assert!(on_screen(cx, "dictate-elapsed-0:15") || on_screen(cx, "dictate-elapsed-0:16"));
    assert!((centre(cx, "copy-passages").x - before).abs() < px(2.));
}

#[gpui::test]
fn settings_tells_when_the_mic_keeps_losing_its_connection(cx: &mut TestAppContext) {
    let (app, _, cx) = open(cx, Firmware::CURRENT, Page::Firmware);
    let lost = |when: &str| (when.to_owned(), "Lost the mic: write to the mic: Broken pipe (os error 32)".to_owned());
    let mut log = |lines: Vec<(String, String)>| {
        app.update(cx, |app, cx| {
            app.facts.lately = lines;
            cx.notify();
        });
        cx.run_until_parked();
        on_screen(cx, "mic-came-off")
    };
    assert!(!log(vec![lost("Dec 25 07:23:15")]), "once can be a hand that unplugged it");
    assert!(log(vec![lost("Dec 25 07:23:15"), lost("Dec 24 22:32:21")]));
}

#[gpui::test]
fn settings_log_filters_to_problems_only(cx: &mut TestAppContext) {
    let (app, _, cx) = open(cx, Firmware::CURRENT, Page::Firmware);
    cx.simulate_resize(size(px(1896.), px(1000.)));
    app.update(cx, |app, cx| {
        app.facts.lately = vec![
            ("Dec 24 13:02:47".into(), "Teams started to listen".into()),
            ("Dec 24 11:20:05".into(), "XDM-100 disconnected".into()),
        ];
        cx.notify();
    });
    cx.run_until_parked();
    assert!(on_screen(cx, "log-line-1") && on_screen(cx, "log-all-0") && !on_screen(cx, "log-all-1"), "one list, and each line once");
    click(cx, "log-everything");
    assert!(on_screen(cx, "log-line-1") && !on_screen(cx, "log-all-0"), "only the problems are left");
    click(cx, "log-line-1");
    assert!(on_screen(cx, "log-cause"), "what is behind it opens under it");
    cx.simulate_resize(size(px(2196.), px(1648.)));
    cx.run_until_parked();
    click(cx, "log-everything");
    assert!(on_screen(cx, "log-cause") && on_screen(cx, "log-all-0"), "a large window has the room for it in the row");
    // A small window has it behind a button, with the same filter.
    cx.simulate_resize(size(px(1280.), px(800.)));
    cx.run_until_parked();
    assert!(!on_screen(cx, "log-line-1"));
    click(cx, "show-log");
    assert!(on_screen(cx, "log-line-1"));
}
