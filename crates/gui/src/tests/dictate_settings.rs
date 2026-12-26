//! Finding and mending dictated passages, whose voice of a call is studied, and the Settings page at every size.
use super::*;
use xdm100_core::words::{Passage, Who};

fn said(app: &Entity<MicApp>, cx: &mut VisualTestContext) {
    let mut state = app.read_with(cx, |app, _| app.state.clone());
    state.words.last_words = "The build is ready.".into();
    state.words.last_at = 30;
    state.words.earlier = vec![
        Passage { at: 20, text: "Please call mobile nav today.".into() },
        Passage { at: 10, text: "Good morning.".into() },
    ];
    tell(app, cx, Event::State(state));
}

#[gpui::test]
fn dictated_passages_are_found_and_copied_in_the_order_they_were_said(cx: &mut TestAppContext) {
    let (app, _, cx) = open(cx, OLD, Page::Dictation);
    let mut state = app.read_with(cx, |app, _| app.state.clone());
    state.words.model = xdm100_core::words::Model::Ready;
    tell(&app, cx, Event::State(state));
    said(&app, cx);
    click(cx, "copy-passages");
    let copied = cx.read_from_clipboard().and_then(|c| c.text()).expect("text");
    assert_eq!(copied, "Good morning.\n\nPlease call mobile nav today.\n\nThe build is ready.");
    app.update(cx, |app, cx| {
        app.dictation.query = "nothing like it".into();
        cx.notify();
    });
    cx.run_until_parked();
    assert!(on_screen(cx, "no-passage"));
    click(cx, "all-passages");
    assert!(!on_screen(cx, "no-passage"));
}

#[gpui::test]
fn the_voice_of_a_call_is_studied_one_side_at_a_time(cx: &mut TestAppContext) {
    let (app, sent, cx) = voice_page(cx);
    assert!(!on_screen(cx, "lab-speaker-0"), "this recording has one voice");
    tell(&app, cx, Event::Study(Box::new(Study { speaker: Some(Who::You), ..study(20.0, Studio::default()) })));
    requests(&sent);
    click(cx, "lab-speaker-1");
    let asked = last_study(&sent);
    assert_eq!((asked.speaker, asked.from), (Some(Who::Them), None));
    // A late answer about the first side is not shown under the name of the second.
    tell(&app, cx, Event::Study(Box::new(Study { speaker: Some(Who::You), ..study(20.0, Studio::default()) })));
    assert!(app.read_with(cx, |app, _| app.lab.study.is_none()));
    tell(&app, cx, Event::Study(Box::new(Study { speaker: Some(Who::Them), ..study(5.0, Studio::default()) })));
    assert!(app.read_with(cx, |app, _| app.lab.study.is_some()));
}

#[gpui::test]
fn the_settings_keep_their_controls_at_every_size(cx: &mut TestAppContext) {
    let (_, _, cx) = open(cx, OLD, Page::Firmware);
    for (width, height) in [(3052., 1648.), (2196., 1648.), (1896., 1000.), (1518., 1648.), (1280., 800.), (760., 3600.)] {
        cx.simulate_resize(size(px(width), px(height)));
        cx.run_until_parked();
        let folded = on_screen(cx, "show-keys");
        assert_eq!(on_screen(cx, "copy-mute"), !folded, "the commands at {width}");
        for id in [if width < 1300. { "show-log" } else { "save-log" }, "studio", "source", if folded { "show-keys" } else { "copy-mute" }] {
            let at = centre(cx, id);
            assert!(at.x < px(width) && at.x > px(0.), "{id} is off the edge at {width}");
        }
        assert_eq!(on_screen(cx, "lately"), (height > 1300. && width > 1000.) || width > 1700., "the log at {width}");
        assert_eq!(on_screen(cx, "show-keys"), height < 920. || width < 1000., "folded keys at {width}");
    }
}

#[gpui::test]
fn the_example_stays_together_and_clear_stands_away_from_copy(cx: &mut TestAppContext) {
    let (app, _, cx) = open(cx, OLD, Page::Dictation);
    words_state(&app, cx, |w| w.model = Model::Ready);
    for width in [2196., 3052.] {
        cx.simulate_resize(size(px(width), px(1648.)));
        cx.run_until_parked();
        assert!(cx.debug_bounds("dictate-example").unwrap().size.width <= px(1000.));
    }
    said(&app, cx);
    let clear = cx.debug_bounds("clear-words").unwrap();
    let copy = cx.debug_bounds("copy-passages").unwrap();
    assert!(clear.left() > copy.right() + px(500.) && clear.bottom() <= copy.top());
}
