//! A simulated update must finish even if its terminal disappears.
use std::{
    io::{BufRead, BufReader},
    path::PathBuf,
    process::{Child, Command, Stdio},
};

/// Cargo builds the matching CLI for integration tests. Re-entering Cargo inside a
/// unit test can instead block on another build and test a different feature set.
fn simulated_update() -> Child {
    Command::new(env!("CARGO_BIN_EXE_xdm100d"))
        .args(["firmware", "update", "--json", "--simulate"])
        .env("XDG_CACHE_HOME", "/nonexistent")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}

/// `pid` and every process below it.
fn family(pid: u32) -> Vec<u32> {
    let mut all = vec![pid];
    let mut next = 0;
    while next < all.len() {
        let children = PathBuf::from(format!("/proc/{0}/task/{0}/children", all[next]));
        let text = std::fs::read_to_string(children).unwrap_or_default();
        all.extend(text.split_whitespace().map(|p| p.parse::<u32>().unwrap()));
        next += 1;
    }
    all
}

#[test]
fn an_update_finishes_after_its_reader_has_gone() {
    let mut update = simulated_update();
    let mut first = String::new();
    BufReader::new(update.stdout.take().unwrap())
        .read_line(&mut first)
        .unwrap();
    assert!(first.starts_with("{\"stage\":\"download\""), "{first}");
    drop(update.stderr.take());
    // 0 only when the worker reached its last line.
    assert_eq!(update.wait().unwrap().code(), Some(0));
}

#[test]
fn an_update_finishes_when_it_is_told_to_stop_while_writing() {
    let mut update = simulated_update();
    let mut lines = BufReader::new(update.stdout.take().unwrap()).lines();
    assert!(lines.any(|l| l.unwrap().contains("Writing part 3 of 37")));
    let pids = family(update.id());
    assert!(pids.len() > 1, "the worker is a process of its own");
    for signal in ["-HUP", "-INT", "-TERM"] {
        let pids = pids.iter().map(u32::to_string);
        assert!(Command::new("kill").arg(signal).args(pids).status().unwrap().success());
    }
    let rest: Vec<String> = lines.map(Result::unwrap).collect();
    assert!(rest.iter().any(|l| l.contains("Writing part 37 of 37")));
    let last: serde_json::Value = serde_json::from_str(rest.last().unwrap()).unwrap();
    assert_eq!(last["done"], true);
    assert_eq!(last["error"], serde_json::Value::Null);
    assert_eq!(last["percent"], 100);
    assert_eq!(update.wait().unwrap().code(), Some(0));
}
