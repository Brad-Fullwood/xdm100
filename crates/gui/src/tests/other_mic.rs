//! A call that uses another microphone.
use super::*;
use crate::other_mic_view::Pressed;
use std::time::{Duration, Instant};

#[gpui::test]
fn a_private_call_resumes_the_xdm100_without_changing_hardware_mute(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Calls);
    let mut state = app.read_with(cx, |app, _| app.state.clone());
    state.aside = Some(xdm100_core::ipc::Aside::On);
    tell(&app, cx, Event::State(state.clone()));
    tell(&app, cx, on(None));
    assert!(on_screen(cx, "resume-call") && !on_screen(cx, "unmute-call"));
    requests(&sent);
    click(cx, "resume-call");
    assert_eq!(requests(&sent), [Request::Aside(false)]);
    tell(&app, cx, on(Some("Webcam")));
    assert!(!on_screen(cx, "resume-call") && !on_screen(cx, "unmute-call"));
    assert!(on_screen(cx, "who-elsewhere"));
    state.mic.as_mut().unwrap().muted = true;
    tell(&app, cx, Event::State(state));
    tell(&app, cx, on(None));
    assert!(!on_screen(cx, "resume-call") && on_screen(cx, "unmute-call"));
    requests(&sent);
    click(cx, "unmute-call");
    assert_eq!(requests(&sent), [Request::Mute(false)]);
}

fn on(mic: Option<&str>) -> Event {
    let other_mic = mic.map(Into::into);
    Event::Call(Some(Call { app: "Teams".into(), listener: Some(155), started_unix: 5, secs: 100.0, talk: talk(), other_mic, ..Call::default() }))
}

#[gpui::test]
fn a_call_on_another_mic_is_put_on_the_xdm100(cx: &mut TestAppContext) {
    let (app, sent, cx) = open(cx, OLD, Page::Calls);
    tell(&app, cx, on(None));
    assert!(!on_screen(cx, "call-use-xdm"));
    tell(&app, cx, on(Some("Built-in microphone")));
    requests(&sent);
    click(cx, "call-use-xdm");
    assert_eq!(requests(&sent), [Request::RouteListener { id: 155, to: None }]);
    tell(&app, cx, on(Some("Built-in microphone")));
    assert!(on_screen(cx, "call-use-xdm"), "until the call has moved");
    // It did not work: the advice, and another try.
    cx.update(|_, cx| cx.global_mut::<Pressed>().at = Instant::now().checked_sub(Duration::from_secs(6)).unwrap());
    tell(&app, cx, on(Some("")));
    click(cx, "call-use-xdm");
    assert_eq!(requests(&sent), [Request::RouteListener { id: 155, to: None }]);
    tell(&app, cx, on(None));
    assert!(!on_screen(cx, "call-use-xdm"));
    assert!(!cx.update(|_, cx| cx.has_global::<Pressed>()), "the next time starts afresh");
}

#[gpui::test]
fn a_muted_xdm100_does_not_mute_a_call_on_another_mic(cx: &mut TestAppContext) {
    let (app, _sent, cx) = open(cx, OLD, Page::Calls);
    let mut state = app.read_with(cx, |app, _| app.state.clone());
    state.mic.as_mut().unwrap().muted = true;
    tell(&app, cx, Event::State(state));
    tell(&app, cx, on(None));
    assert!(on_screen(cx, "unmute-call"));
    tell(&app, cx, on(Some("Built-in microphone")));
    assert!(!on_screen(cx, "unmute-call"), "they hear you, so it must not say that they do not");
    assert!(!on_screen(cx, "call-now-muted"), "nor the card in the list");
    assert!(on_screen(cx, "who-elsewhere"), "the strip says that the call is on another mic");
    tell(&app, cx, on(None));
    assert!(on_screen(cx, "call-now-muted") && !on_screen(cx, "who-elsewhere"));
}
