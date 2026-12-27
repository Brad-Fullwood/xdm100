//! A local Library fixture. The service, file picker and audio requests are all in memory.
use super::*;
use xdm100_core::{ipc::CopySource, recording::Marker};

#[gpui::test]
fn find_select_and_replay_in_the_library(cx: &mut TestAppContext) {
    let (app, sent, cx) = open_transcript(cx);
    click(cx, "search-words");
    cx.simulate_input("point");
    cx.simulate_keystrokes("shift-enter");
    app.read_with(cx, |app, _| assert_eq!(app.reading.place_in_hits(), (1, 2)));
    cx.simulate_keystrokes("enter ctrl-enter");
    cx.run_until_parked();
    app.read_with(cx, |app, _| assert_eq!(app.reading.selection(), Some([2., 2.4])));
    assert!(requests(&sent).is_empty(), "choosing is silent");
    for (width, height) in [(1280., 760.), (720., 900.)] {
        cx.simulate_resize(size(px(width), px(height)));
        cx.run_until_parked();
        for id in ["search-words", "choose-hit", "play-from", "save-clip", "copy-words"] {
            let area = cx.debug_bounds(id).unwrap_or_else(|| panic!("missing {id}"));
            assert!(area.left() >= px(0.) && area.right() <= px(width), "{id}: {area:?}");
            assert!(area.top() >= px(0.) && area.bottom() <= px(height), "{id}: {area:?}");
            println!("{width} {id} {area:?}");
        }
    }
    click(cx, "play-from");
    assert_eq!(requests(&sent), [Request::PlayClip { file: "/recordings/one/mix.wav".into(), span: [2., 2.4] }]);
    click(cx, "hit-next");
    click(cx, "choose-hit");
    click(cx, "play-from");
    assert_eq!(requests(&sent), [Request::PlayClip { file: "/recordings/one/mix.wav".into(), span: [10.5, 10.9] }]);
}

#[gpui::test]
fn clip_copy_keeps_saved_edits_and_rechecks_the_selection(cx: &mut TestAppContext) {
    let (app, sent, cx) = open_transcript(cx);
    let mut text = transcript();
    text.cuts = vec![[1.5, 2.], [5., 7.]];
    tell(&app, cx, Event::Transcript { dir: "/recordings/one".into(), transcript: Some(text.clone()) });
    click(cx, "search-words");
    cx.simulate_input("um, first point");
    cx.run_until_parked();
    click(cx, "choose-hit");
    click(cx, "save-clip");
    cx.simulate_new_path_selection(|_| Some("/notes/clip.wav".into()));
    cx.run_until_parked();
    let [Request::SaveCopy { id, source: CopySource::Audio { file, .. }, cuts, .. }] = &requests(&sent)[..] else {
        panic!("only a copy should be requested");
    };
    assert_eq!(file, &PathBuf::from("/recordings/one/mix.wav"));
    assert_eq!(cuts, &[[0., 1.], [1.5, 2.], [2.4, f64::from(u32::MAX)]]);
    app.read_with(cx, |app, _| assert_eq!(app.reading.transcript.as_ref(), Some(&text)));
    app.update(cx, |app, _| app.copies.answer(*id, Some("/notes/clip.wav".into()), None));
    click(cx, "save-clip");
    click(cx, "choose-none");
    cx.simulate_new_path_selection(|_| Some("/notes/changed.wav".into()));
    cx.run_until_parked();
    assert!(requests(&sent).is_empty());
}

fn select_edited_word(app: &Entity<MicApp>, cx: &mut VisualTestContext, cuts: Vec<[f64; 2]>) {
    let word = Word { start: 1., end: 3., text: "Orchard".into() };
    let text = Transcript { said: vec![Said { who: None, words: vec![word] }], cuts };
    tell(app, cx, Event::Transcript { dir: "/recordings/one".into(), transcript: Some(text) });
    app.update(cx, |app, cx| {
        app.reading.go_to([1., 3.]);
        cx.notify();
    });
    cx.run_until_parked();
}

#[gpui::test]
fn a_clip_with_a_cut_through_the_middle_of_one_word_can_be_saved(cx: &mut TestAppContext) {
    let (app, sent, cx) = open_transcript(cx);
    select_edited_word(&app, cx, vec![[1.8, 2.2]]);
    assert!(on_screen(cx, "keep-words") && !on_screen(cx, "cut-words"));
    assert!(on_screen(cx, "save-clip"));
    click(cx, "save-clip");
    cx.simulate_new_path_selection(|_| Some("/notes/partial.wav".into()));
    cx.run_until_parked();
    let [Request::SaveCopy { cuts, .. }] = &requests(&sent)[..] else { panic!("expected a copy only") };
    assert_eq!(cuts, &[[0., 1.], [1.8, 2.2], [3., f64::from(u32::MAX)]]);
    app.read_with(cx, |app, _| assert_eq!(app.reading.cuts(), &[[1.8, 2.2]]));
}

#[gpui::test]
fn no_clip_picker_when_no_frames_remain(cx: &mut TestAppContext) {
    let (app, sent, cx) = open_transcript(cx);
    for cuts in [vec![[1., 3.]], vec![[0., 2.], [2.000001, 4.]]] {
        select_edited_word(&app, cx, cuts);
        assert!(!on_screen(cx, "save-clip"));
        assert!(on_screen(cx, "play-from"), "the original is still there");
        app.update(cx, |app, cx| app.export_audio(Some([1., 3.]), cx));
        assert!(!cx.did_prompt_for_new_path());
        assert!(requests(&sent).is_empty());
    }
}

#[gpui::test]
fn switching_from_a_clip_waits_for_the_full_recording_before_seeking(cx: &mut TestAppContext) {
    let (app, sent, cx) = open_transcript(cx);
    let mut state = app.read_with(cx, |app, _| app.state.clone());
    state.recorder.playing = Some("/recordings/one/mix.wav".into());
    state.recorder.playing_clip = true;
    state.recorder.play_position_secs = 2.1;
    tell(&app, cx, Event::State(state.clone()));
    app.update(cx, |app, _| app.play_from(10.5));
    assert_eq!(requests(&sent), [Request::PlayRecording(Some("/recordings/one/mix.wav".into()))]);
    tell(&app, cx, Event::State(state.clone()));
    assert!(requests(&sent).is_empty());
    state.recorder.playing_clip = false;
    tell(&app, cx, Event::State(state));
    assert_eq!(requests(&sent), [Request::SeekRecording(10.5)]);
}

#[gpui::test]
fn marker_names_filter_the_shelf(cx: &mut TestAppContext) {
    let (app, _, cx) = open(cx, OLD, Page::Recordings);
    let mut one = recording("one", 1);
    one.markers.push(Marker { time_secs: 13.25, label: "Orchard".into() });
    tell(&app, cx, Event::Recordings(vec![recording("two", 2), one]));
    click(cx, "library-search");
    cx.simulate_input("ORCHARD");
    cx.run_until_parked();
    assert!(!on_screen(cx, "recording-0"));
    assert!(on_screen(cx, "recording-1"));
}

#[gpui::test]
fn older_services_and_active_recordings_do_not_get_unbounded_playback(cx: &mut TestAppContext) {
    let (app, sent, cx) = open_transcript(cx);
    app.update(cx, |app, cx| {
        app.reading.go_to([1., 1.4]);
        cx.notify();
    });
    let mut state = app.read_with(cx, |app, _| app.state.clone());
    state.library_version = xdm100_core::ipc::LIBRARY_VERSION;
    tell(&app, cx, Event::State(state.clone()));
    assert!(!on_screen(cx, "play-from"));
    state.library_version = xdm100_core::ipc::CLIP_VERSION;
    state.recorder.recording = true;
    tell(&app, cx, Event::State(state));
    assert!(!on_screen(cx, "play-from"));
    assert!(!requests(&sent).iter().any(|r| matches!(r, Request::PlayRecording(_) | Request::PlayClip { .. })));
}
