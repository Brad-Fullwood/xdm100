//! A scripted service exercises the CLI without opening a microphone or a desktop session.
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use std::{
    io::{BufRead, BufReader},
    os::unix::net::UnixListener,
    process::{Command, Output, Stdio},
    time::Duration,
};
use xdm100_core::{
    ipc::{self, Aside, Event, Hears, Listener, ListenerStatus, MicState, Request, State},
    protocol::Firmware,
};

fn run(states: impl IntoIterator<Item = State>) -> Output {
    // A long build-tree TMPDIR can exceed the Unix socket path limit.
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let server = UnixListener::bind(dir.path().join("xdm100.sock")).unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_xdm100d"))
        .env("XDG_RUNTIME_DIR", dir.path())
        .args(["private", "on"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let timeout = Timespec { tv_sec: 5, tv_nsec: 0 };
    assert_eq!(poll(&mut [PollFd::new(&server, PollFlags::IN)], Some(&timeout)).unwrap(), 1);
    let (socket, _) = server.accept().unwrap();
    socket.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut line = String::new();
    BufReader::new(&socket).read_line(&mut line).unwrap();
    assert_eq!(serde_json::from_str::<Request>(&line).unwrap(), Request::Aside(true));
    for state in states {
        ipc::send(&socket, &Event::State(state)).unwrap();
    }
    drop(socket);
    child.wait_with_output().unwrap()
}

fn verified() -> State {
    State {
        mic: Some(MicState { firmware: Firmware::CURRENT, muted: false }),
        aside: Some(Aside::On),
        listener_status: ListenerStatus::Ready,
        ..State::default()
    }
}

#[test]
fn privacy_cli_waits_for_confirmation_and_reports_a_second_microphone() {
    let starting = State { aside: Some(Aside::Starting), ..verified() };
    assert!(!run([starting.clone()]).status.success(), "the service closed before confirmation");
    let mut state = verified();
    state.listeners.push(Listener { id: 7, name: "Teams".into(), hears: Hears::Other("Webcam".into()), plain: false });
    let result = run([starting, state]);
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    assert_eq!(serde_json::from_slice::<State>(&result.stdout).unwrap().aside, Some(Aside::On));
    assert!(String::from_utf8_lossy(&result.stderr).contains("Another microphone"));
}

#[test]
fn privacy_cli_rejects_missing_or_contradictory_confirmation() {
    let plain = Listener { id: 8, name: "Meet".into(), hears: Hears::Xdm100, plain: true };
    for state in [
        State { aside: None, ..verified() },
        State { mic: None, ..verified() },
        State { listener_status: ListenerStatus::Checking, ..verified() },
        State { listener_status: ListenerStatus::Unavailable, ..verified() },
        State { listeners: vec![plain], ..verified() },
    ] {
        assert!(!run([state]).status.success());
    }
}
