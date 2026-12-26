//! The sound of a pad: its picture, its ends and fades, and the keys that press it.
use super::*;
use gpui::KeyUpEvent;
use xdm100_core::mixer::PadSound;

const FILE: &str = "/music/Intro.wav";

fn sample(app: &Entity<MicApp>, cx: &mut VisualTestContext) -> xdm100_core::mixer::Sample {
    app.read_with(cx, |app, _| match &app.pads[&0].action {
        PadAction::Sound(sample) => sample.clone(),
        other => panic!("{other:?}"),
    })
}

fn with_sound(cx: &mut TestAppContext) -> (Entity<MicApp>, Sent, &mut VisualTestContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Pads);
    app.update(cx, |app, cx| app.load_pad(0, FILE.into(), cx));
    assert!(!on_screen(cx, "pad-wave"), "the file is still being read");
    let sound = PadSound { secs: 10.0, peaks: vec![0.5; 100], failed: None };
    tell(&app, cx, Event::PadSounds([(FILE.into(), sound)].into()));
    requests(&sent);
    (app, sent, cx)
}

/// Drag a handle by a part of the picture's width.
fn pull(cx: &mut VisualTestContext, edge: &'static str, part: f32) {
    let start = centre(cx, edge);
    let wide = cx.debug_bounds("pad-wave").expect("the picture").size.width;
    cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
    for step in 1..=5 {
        cx.simulate_mouse_move(start + point(wide * (part * step as f32 / 5.0), px(0.)), MouseButton::Left, Modifiers::default());
    }
    cx.simulate_mouse_up(start + point(wide * part, px(0.)), MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
}

#[gpui::test]
fn the_ends_and_fades_of_a_sound_are_dragged_on_its_picture(cx: &mut TestAppContext) {
    let (app, sent, cx) = with_sound(cx);
    pull(cx, "edge-start", 0.2);
    assert!((sample(&app, cx).start - 2.0).abs() < 0.2, "{:?}", sample(&app, cx));
    pull(cx, "edge-stop", -0.3);
    assert!((sample(&app, cx).stop.expect("an end") - 7.0).abs() < 0.2);
    pull(cx, "edge-fadein", 0.1);
    assert!((sample(&app, cx).fade_in - 1.0).abs() < 0.2);
    pull(cx, "edge-fadeout", -0.1);
    assert!((sample(&app, cx).fade_out - 1.0).abs() < 0.2);
    assert!(matches!(requests(&sent).last(), Some(Request::SetPads(_))));
    // The end cannot pass the start, and a fade is never longer than what plays.
    pull(cx, "edge-stop", -0.6);
    let cut = sample(&app, cx);
    assert!(cut.stop.is_some_and(|stop| stop > cut.start) && cut.fade_in <= 0.06, "{cut:?}");
    click(cx, "pad-whole");
    assert_eq!((sample(&app, cx).start, sample(&app, cx).stop), (0.0, None));
}

#[gpui::test]
fn number_keys_press_the_pads_and_let_go_of_them(cx: &mut TestAppContext) {
    let (app, sent, cx) = with_sound(cx);
    cx.simulate_keystrokes("1");
    assert_eq!(requests(&sent), vec![Request::PadPress(0)]);
    cx.simulate_event(KeyUpEvent { keystroke: gpui::Keystroke::parse("1").unwrap() });
    assert_eq!(requests(&sent), vec![Request::PadRelease(0)]);
    // A free pad is only chosen, and a name can hold numbers.
    cx.simulate_keystrokes("3");
    assert_eq!(requests(&sent), []);
    app.read_with(cx, |app, _| assert_eq!(app.selected_pad, 2));
    cx.simulate_keystrokes("1");
    requests(&sent);
    click(cx, "pad-name");
    cx.simulate_keystrokes("1");
    assert!(!requests(&sent).iter().any(|r| matches!(r, Request::PadPress(_))));
}

#[gpui::test]
fn a_ready_pad_is_made_with_one_click(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Pads);
    click(cx, "ready-0");
    assert!(matches!(requests(&sent).last(), Some(Request::SetPads(_))));
    app.read_with(cx, |app, _| {
        assert_eq!(app.pads[&0].name, "Robot");
        assert!(matches!(&app.pads[&0].action, PadAction::Voice { voice, latch: true } if voice.robot.is_some()));
    });
}

#[gpui::test]
fn a_mixer_pad_says_when_the_mixer_is_off(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Pads);
    app.update(cx, |app, cx| app.edit_mixer(cx, |m| m.enabled = false));
    click(cx, "make-sliders-vertical");
    requests(&sent);
    click(cx, "pad-mixer-on");
    assert!(last_mixer(&sent).enabled);
    assert!(!on_screen(cx, "pad-mixer-on"));
}

#[gpui::test]
fn the_sound_of_a_pad_is_heard_alone(cx: &mut TestAppContext) {
    let (_app, sent, cx) = with_sound(cx);
    requests(&sent);
    click(cx, "pad-preview");
    assert_eq!(requests(&sent), [Request::PadPreview(0)]);
}

/// A window with a call that hears the mic alone while the mixer runs.
fn on_a_call(app: &Entity<MicApp>, cx: &mut VisualTestContext) {
    let mut state = app.read_with(cx, |app, _| app.state.clone());
    state.mixer.enabled = true;
    state.listeners = [155, 156].map(|id| Listener { id, name: "Teams".into(), hears: Hears::Xdm100, plain: false }).to_vec();
    tell(app, cx, Event::State(state));
}

#[gpui::test]
fn a_call_that_hears_the_mic_alone_gets_the_call_mix_with_one_click(cx: &mut TestAppContext) {
    let both = [155, 156].map(|id| Request::RouteListener { id, to: Some(Mix::Chat) });
    for (page, press) in [(Page::Pads, "pads-to-call"), (Page::Mixer, "give-call-mix")] {
        let (app, sent, cx) = open(cx, OLD, page);
        assert!(!on_screen(cx, press), "nobody listens");
        on_a_call(&app, cx);
        if page == Page::Mixer {
            click(cx, "mix-call");
        }
        requests(&sent);
        if page == Page::Mixer {
            assert!(on_screen(cx, "call-unheard-mix"), "the mix says that the call does not hear it");
        }
        click(cx, press);
        assert_eq!(requests(&sent), both, "every stream of the program");
        assert!(!on_screen(cx, press), "it hears the mix now");
    }
}

#[gpui::test]
fn a_ready_pad_goes_to_the_next_free_place_from_the_menu(cx: &mut TestAppContext) {
    let (app, _, cx) = open(cx, OLD, Page::Pads);
    click(cx, "ready-0");
    // A lower window has them in a menu.
    cx.simulate_resize(size(px(1280.), px(860.)));
    click(cx, "ready-pads");
    click(cx, "ready-pads-5");
    app.read_with(cx, |app, _| assert_eq!((app.pads[&0].name.as_str(), app.pads[&1].name.as_str()), ("Robot", "Bleep")));
}

#[gpui::test]
fn the_sounds_are_switched_for_each_place_they_go_to(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Pads);
    cx.simulate_resize(size(px(1896.), px(1000.)));
    app.update(cx, |app, cx| app.edit_mixer(cx, |m| m.enabled = true));
    cx.run_until_parked();
    let heard = |sent: &Sent| last_mixer(sent).channel(&Source::Pads).unwrap().level_in(Mix::Stream).is_some();
    let was = app.read_with(cx, |app, _| app.mixer.channel(&Source::Pads).unwrap().level_in(Mix::Stream).is_some());
    for now in [!was, was] {
        click(cx, "pads-in-stream");
        assert_eq!(heard(&sent), now);
    }
}

#[gpui::test]
fn the_pads_and_the_mixer_give_up_height_until_nothing_is_cut(cx: &mut TestAppContext) {
    let (app, _sent, cx) = with_sound(cx);
    app.update(cx, |app, _| app.mixer.enabled = true);
    on_a_call(&app, cx);
    let mut cut = Vec::new();
    for page in [Page::Pads, Page::Mixer] {
        app.update(cx, |app, cx| app.open_page(page, cx));
        for (width, height) in [(1280., 800.), (1280., 860.), (1518., 1648.), (1896., 1000.), (3052., 1648.)] {
            cx.simulate_resize(size(px(width), px(height)));
            // Each frame measures the one before it, and gives up what that one had too much.
            for _ in 0..40 {
                app.update(cx, |_, cx| cx.notify());
                cx.run_until_parked();
            }
            let over = app.read_with(cx, |app, _| if page == Page::Pads { &app.pads_fit } else { &app.mixer_fit }.scroll.max_offset().y);
            if over >= px(1.) {
                cut.push(format!("{page:?}: {over:?} at {width} by {height}"));
            }
        }
    }
    assert!(cut.is_empty(), "{cut:?}");
}

#[gpui::test]
fn a_short_pad_uses_its_whole_width_for_the_name(cx: &mut TestAppContext) {
    let (app, _, cx) = with_sound(cx);
    app.update(cx, |app, cx| {
        let pad = app.pads.get_mut(&0).unwrap();
        pad.name = "Opening song".into();
        let other = pad.clone();
        app.pads.insert(8, other);
        cx.notify();
    });
    for (w, h, slot, label) in [(2196., 1648., "pad-8", "pad-name-8"), (760., 540., "pad-0", "pad-name-0")] {
        cx.simulate_resize(size(px(w), px(h)));
        cx.run_until_parked();
        let (pad, name) = (cx.debug_bounds(slot).unwrap(), cx.debug_bounds(label).unwrap());
        assert!(name.size.width >= pad.size.width - px(20.) && name.bottom() <= pad.bottom(), "{name:?} in {pad:?}");
    }
}
