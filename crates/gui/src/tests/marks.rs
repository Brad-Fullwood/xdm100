//! Marking moments in a call, and the flags they leave on the recording.
use super::*;
use std::time::{SystemTime, UNIX_EPOCH};
use xdm100_core::recording::{Marker, RecorderState};

fn a_call() -> Call {
    Call { app: "Teams".into(), secs: 100.0, talk: talk(), ..Call::default() }
}

#[gpui::test]
fn a_moment_is_marked_with_the_button_or_a_key_while_notes_run(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Calls);
    tell(&app, cx, Event::Call(Some(a_call())));
    assert!(!on_screen(cx, "call-mark"));
    cx.simulate_keystrokes("m");
    assert_eq!(requests(&sent), [], "no notes to put it on");
    click(cx, "notes");
    let kept = Call { notes: true, ..a_call() };
    tell(&app, cx, Event::Call(Some(kept.clone())));
    requests(&sent);
    // The buttons that had the keyboard are gone by now.
    cx.simulate_keystrokes("m");
    assert_eq!(requests(&sent), [Request::CallMark]);
    click(cx, "notes-stop");
    click(cx, "notes-keep");
    // As the service does ten times a second.
    tell(&app, cx, Event::Call(Some(kept.clone())));
    cx.simulate_keystrokes("m");
    assert_eq!(requests(&sent), [Request::CallMark]);
    click(cx, "call-mark");
    assert_eq!(requests(&sent), [Request::CallMark]);
    cx.simulate_keystrokes("m");
    assert_eq!(requests(&sent), [Request::CallMark]);
    cx.simulate_keystrokes("shift-m");
    assert_eq!(requests(&sent), []);
    // In a text field M is a letter.
    click(cx, "call-settings");
    click(cx, "call-app-name");
    cx.simulate_input(&"m".repeat(40));
    assert_eq!(requests(&sent), [], "also when the field is full");
    click(cx, "call-app-add");
    assert!(last_calls(&sent).apps.contains(&"m".repeat(30)));
    click(cx, "call-app-name");
    cx.simulate_keystrokes("escape m");
    assert_eq!(requests(&sent), [Request::CallMark], "the field is left");
    // Not behind the question whether to throw the notes away.
    click(cx, "notes-stop");
    cx.simulate_keystrokes("m");
    assert!(!on_screen(cx, "call-mark"));
    assert_eq!(requests(&sent), []);
}

#[gpui::test]
fn the_row_stays_one_line_high_with_marks(cx: &mut TestAppContext) {
    let (app, _sent, cx) = open(cx, OLD, Page::Calls);
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    // The letters of a test are wider than the real ones, so narrower windows were looked at in pictures.
    cx.simulate_resize(size(px(1896.), px(1000.)));
    for (marks, last) in [(0, None), (1, Some(now)), (12, Some(now)), (12, Some(now - 60))] {
        tell(&app, cx, Event::Call(Some(Call { notes: true, marks, last_mark_unix: last, ..a_call() })));
        assert_eq!(centre(cx, "call-mark").y, centre(cx, "notes-stop").y, "{marks} marks");
    }
}

#[gpui::test]
fn a_flag_from_a_call_plays_the_words_before_it(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Recordings);
    let mark = |time_secs, label: &str| Marker { time_secs, label: label.into() };
    let mut entry = recording("one", 1);
    entry.markers = vec![mark(13.0, ""), mark(20.0, "Budget")];
    tell(&app, cx, Event::Recordings(vec![entry]));
    let playing = State {
        recorder: RecorderState { playing: Some("/recordings/one/mix.wav".into()), play_duration_secs: 60.0, ..Default::default() },
        ..State::default()
    };
    tell(&app, cx, Event::State(playing));
    requests(&sent);
    // Without a transcript, a little before the mark.
    click(cx, "marker-0");
    assert_eq!(requests(&sent), [Request::SeekRecording(3.0)]);
    tell(&app, cx, Event::Transcript { dir: "/recordings/one".into(), transcript: Some(transcript()) });
    requests(&sent);
    click(cx, "marker-0");
    assert_eq!(requests(&sent), [Request::SeekRecording(11.5)]);
    click(cx, "marker-time-0");
    assert_eq!(requests(&sent), [Request::SeekRecording(13.0)]);
    click(cx, "marker-1");
    assert_eq!(requests(&sent), [Request::SeekRecording(20.0)], "one with a name plays from its place");
}
