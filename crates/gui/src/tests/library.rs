//! Previous versions of the service, late replies and edits that have not reached disk.
use super::*;
use xdm100_core::ipc::{CopySource, RequestId, LIBRARY_VERSION};

fn edit(sent: &Sent) -> (RequestId, Vec<[f64; 2]>) {
    requests(sent).into_iter().find_map(|request| match request {
        Request::SetCuts { edit: Some(edit), cuts, .. } => Some((edit, cuts)),
        _ => None,
    }).expect("a revision to save")
}

#[gpui::test]
fn edits_require_the_matching_window_recording_and_revision(cx: &mut TestAppContext) {
    let (app, sent, cx) = open_transcript(cx);
    let dir = PathBuf::from("/recordings/one");
    let answer = |dir: &PathBuf, edit, error| Event::CutsSaved { dir: dir.clone(), edit, error };
    click(cx, "cut-pauses");
    let (first, cuts) = edit(&sent);
    assert!(!cuts.is_empty());
    click(cx, "keep-all");
    let (next, empty) = edit(&sent);
    assert!(empty.is_empty());
    assert_eq!(first.window, next.window);
    assert!(next.revision > first.revision);
    tell(&app, cx, answer(&dir, first, Some("late".into())));
    tell(&app, cx, answer(&dir, RequestId { window: first.window + 1, ..next }, None));
    tell(&app, cx, answer(&"/recordings/two".into(), next, None));
    assert!(!on_screen(cx, "retry-cuts"));
    tell(&app, cx, Event::Transcript { dir: dir.clone(), transcript: Some(Transcript { cuts, ..transcript() }) });
    app.read_with(cx, |app, _| assert!(app.reading.cuts().is_empty(), "an old read undid keep-all"));
    tell(&app, cx, answer(&dir, next, Some("disk full".into())));
    assert!(on_screen(cx, "retry-cuts"));
    click(cx, "retry-cuts");
    let (retry, cuts) = edit(&sent);
    assert!(retry.revision > next.revision && cuts.is_empty());
    tell(&app, cx, answer(&dir, retry, None));
    tell(&app, cx, answer(&dir, next, Some("stale error".into())));
    assert!(!on_screen(cx, "retry-cuts"));
}

#[gpui::test]
fn failed_edits_survive_navigation_and_reconnect_and_apply_to_both_copies(cx: &mut TestAppContext) {
    let (app, sent, cx) = open_transcript(cx);
    let dir = PathBuf::from("/recordings/one");
    click(cx, "cut-pauses");
    let (before, cuts) = edit(&sent);
    assert!(!cuts.is_empty());
    let list = Event::Recordings(vec![recording("two", 2), recording("one", 1)]);
    tell(&app, cx, list.clone());
    let state = app.read_with(cx, |app, _| app.state.clone());
    app.update(cx, |app, cx| {
        app.receive(Update::Connected(false), cx);
        app.receive(Update::Connected(true), cx);
        app.receive(Update::Service(Event::State(state)), cx);
        app.receive(Update::Service(list), cx);
        app.select_recording(Some(dir.clone()), cx);
    });
    tell(&app, cx, Event::CutsSaved { dir: dir.clone(), edit: before, error: None });
    tell(&app, cx, Event::Transcript { dir: dir.clone(), transcript: Some(transcript()) });
    assert!(on_screen(cx, "retry-cuts"));
    app.read_with(cx, |app, _| assert_eq!(app.reading.cuts(), cuts));
    requests(&sent);
    click(cx, "save-transcript");
    click(cx, "save-transcript-1");
    cx.simulate_new_path_selection(|_| Some("/notes/test.srt".into()));
    cx.run_until_parked();
    assert!(matches!(&requests(&sent)[..], [Request::SaveCopy { source: CopySource::Text { .. }, cuts: shown, .. }] if *shown == cuts));
    click(cx, "export");
    cx.simulate_new_path_selection(|_| Some("/notes/test.mp3".into()));
    cx.run_until_parked();
    assert!(matches!(&requests(&sent)[..], [Request::SaveCopy { source: CopySource::Audio { .. }, cuts: shown, .. }] if *shown == cuts));
    click(cx, "retry-cuts");
    let (retry, again) = edit(&sent);
    assert_ne!(retry, before);
    assert_eq!(again, cuts);
}

#[gpui::test]
fn unreadable_transcript_cannot_silently_export_the_full_audio(cx: &mut TestAppContext) {
    let (app, sent, cx) = open_transcript(cx);
    let dir = PathBuf::from("/recordings/one");
    tell(&app, cx, Event::TranscriptError { dir: dir.clone(), error: "not readable".into() });
    assert!(on_screen(cx, "retry-transcript"));
    app.read_with(cx, |app, _| assert!(!app.copy_ready()));
    click(cx, "retry-transcript");
    assert_eq!(requests(&sent), [Request::GetTranscript(dir.clone())]);
    tell(&app, cx, Event::Transcript { dir, transcript: None });
    app.read_with(cx, |app, _| assert!(app.copy_ready()));
}

#[gpui::test]
fn simultaneous_copies_are_correlated_even_after_switching_recordings(cx: &mut TestAppContext) {
    let (app, sent, cx) = open_transcript(cx);
    let dir = PathBuf::from("/recordings/one");
    let out = PathBuf::from("/notes/same");
    let save = |cx: &mut VisualTestContext| {
        cx.simulate_new_path_selection(|_| Some(out.clone()));
        cx.run_until_parked();
        let sent = requests(&sent);
        let [Request::SaveCopy { id, .. }] = sent.as_slice() else { panic!("copy request {sent:?}") };
        *id
    };
    click(cx, "save-transcript");
    click(cx, "save-transcript-1");
    let text = save(cx);
    click(cx, "export");
    let audio = save(cx);
    assert_ne!(text, audio);
    tell(&app, cx, Event::Recordings(vec![recording("two", 2), recording("one", 1)]));
    let result = |id, error| Event::ExportResult { id, output: Some(out.clone()), error };
    tell(&app, cx, result(None, None));
    tell(&app, cx, result(Some(RequestId { window: text.window + 1, ..text }), None));
    tell(&app, cx, result(Some(audio), Some("disk full".into())));
    app.read_with(cx, |app, _| {
        assert!(app.copies.text[&dir].saving());
        assert_eq!(app.copies.audio[&dir].result(), Some(&Err("disk full".into())));
        assert!(!app.copies.audio.contains_key(app.selected_recording.as_ref().unwrap()));
    });
    tell(&app, cx, result(Some(text), None));
    app.read_with(cx, |app, _| assert_eq!(app.copies.text[&dir].result(), Some(&Ok(out.clone()))));
    app.update(cx, |app, cx| app.select_recording(Some(dir.clone()), cx));
    tell(&app, cx, Event::Transcript { dir: dir.clone(), transcript: Some(transcript()) });
    requests(&sent);
    click(cx, "export");
    let old = save(cx);
    app.update(cx, |app, cx| {
        app.receive(Update::Connected(false), cx);
        app.receive(Update::Connected(true), cx);
    });
    tell(&app, cx, result(Some(old), None));
    app.read_with(cx, |app, _| assert!(app.copies.audio[&dir].result().unwrap().is_err()));
}

#[gpui::test]
fn a_legacy_service_cannot_receive_an_unsafe_copy(cx: &mut TestAppContext) {
    let (app, sent, cx) = open_transcript(cx);
    let mut state = app.read_with(cx, |app, _| app.state.clone());
    state.library_version = 0;
    tell(&app, cx, Event::State(state));
    app.update(cx, |app, cx| app.export(cx));
    click(cx, "save-transcript");
    click(cx, "save-transcript-1");
    assert!(requests(&sent).is_empty());
    app.read_with(cx, |app, _| assert!(!app.copy_ready()));
}

#[gpui::test]
fn changing_cuts_while_the_file_picker_is_open_blocks_the_old_copy(cx: &mut TestAppContext) {
    let (app, sent, cx) = open_transcript(cx);
    click(cx, "export");
    click(cx, "cut-pauses");
    let _ = edit(&sent);
    cx.simulate_new_path_selection(|_| Some("/notes/check.wav".into()));
    cx.run_until_parked();
    assert!(!requests(&sent).iter().any(|r| matches!(r, Request::SaveCopy { .. })));
    app.read_with(cx, |app, _| assert!(app.copies.audio[app.selected_recording.as_ref().unwrap()].result().unwrap().is_err()));
}

#[gpui::test]
fn trash_is_never_sent_to_a_legacy_service_or_for_an_active_take(cx: &mut TestAppContext) {
    let (app, sent, cx) = open_transcript(cx);
    let mut state = app.read_with(cx, |app, _| app.state.clone());
    click(cx, "delete");
    state.library_version = 0;
    tell(&app, cx, Event::State(state.clone()));
    assert!(!on_screen(cx, "delete") && !on_screen(cx, "delete-yes"));
    state.library_version = LIBRARY_VERSION;
    state.recorder.dir = Some("/recordings/one".into());
    tell(&app, cx, Event::State(state.clone()));
    assert!(!on_screen(cx, "delete") && !on_screen(cx, "delete-yes"));
    state.moving_to_trash = state.recorder.dir.take();
    tell(&app, cx, Event::State(state));
    assert!(!on_screen(cx, "delete-yes"));
    assert!(requests(&sent).is_empty());
}

#[gpui::test]
fn missing_recordings_lose_cached_words_but_keep_their_call_link(cx: &mut TestAppContext) {
    let (app, sent, cx) = open_transcript(cx);
    let dir = PathBuf::from("/recordings/one");
    tell(&app, cx, Event::PastCalls(vec![PastCall {
        started_unix: 42, app: "Teams".into(), recording: Some(dir.clone()), secs: 60., ..PastCall::default()
    }]));
    tell(&app, cx, Event::RecordingsError("unavailable".into()));
    app.read_with(cx, |app, _| assert_eq!(app.recordings.len(), 1, "failure cleared the Library"));
    click(cx, "refresh-library");
    assert_eq!(requests(&sent), [Request::ListRecordings]);
    tell(&app, cx, Event::Recordings(vec![]));
    tell(&app, cx, Event::Transcript { dir: dir.clone(), transcript: Some(transcript()) });
    app.update(cx, |app, cx| {
        assert!(app.openings.is_empty() && app.to_do.is_empty());
        assert_eq!(app.past_calls[0].recording, Some(dir));
        app.open_page(Page::Calls, cx);
    });
    cx.run_until_parked();
    assert!(!on_screen(cx, "call-recording") && on_screen(cx, "call-refresh-notes"));
    click(cx, "call-refresh-notes");
    assert!(requests(&sent).contains(&Request::ListRecordings));
    tell(&app, cx, Event::Recordings(vec![recording("one", 1)]));
    assert!(on_screen(cx, "call-recording") && !on_screen(cx, "call-refresh-notes"));
}
