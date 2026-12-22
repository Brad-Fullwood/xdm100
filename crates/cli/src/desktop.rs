//! Music players and notifications, over the session bus. On its own thread, because other
//! programs answer in their own time.
use anyhow::{Context, Result};
use std::{
    collections::HashMap,
    sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    thread,
    time::Duration,
};
use zbus::{Connection, Variant, connection::Builder, message::Message};

pub enum Ask {
    /// Pause what plays, but not the call itself.
    Pause { pids: Vec<u32>, is_call: Box<dyn Fn(&str) -> bool + Send> },
    /// These were paused before the service restarted.
    Paused(Vec<String>),
    /// Let the players go on that were paused and that nobody has touched since.
    Resume,
    Notify { title: String, text: String },
}

const PLAYER: &str = "org.mpris.MediaPlayer2.";
const PATH: &str = "/org/mpris/MediaPlayer2";

/// `paused` is told which players wait, each time that changes.
pub fn start(paused: impl Fn(Vec<String>) + Send + 'static) -> Result<Sender<Ask>> {
    let (tx, rx) = channel();
    thread::Builder::new()
        .name("xdm100-desktop".into())
        .spawn(move || run(&rx, &paused))
        .context("start a thread")?;
    Ok(tx)
}

fn run(asks: &Receiver<Ask>, tell: &dyn Fn(Vec<String>)) {
    let mut paused: Vec<String> = vec![];
    let mut bus = None;
    loop {
        let wait = Duration::from_secs(if paused.is_empty() { 3600 } else { 2 });
        let ask = match asks.recv_timeout(wait) {
            Ok(Ask::Paused(players)) => {
                paused = players;
                continue;
            }
            Ok(ask) => Some(ask),
            Err(RecvTimeoutError::Timeout) if paused.is_empty() => continue,
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        let before = paused.clone();
        let done = zbus::block_on(async {
            let bus = match &bus {
                Some(bus) => bus,
                None => {
                    let timeout = Duration::from_secs(2);
                    bus.insert(Builder::session().method_timeout(timeout).build().await?)
                }
            };
            handle(bus, ask, &mut paused).await
        });
        if let Err(e) = done {
            eprintln!("desktop: {e:#}");
            bus = None;
        }
        if paused != before {
            tell(paused.clone());
        }
    }
}

async fn handle(bus: &Connection, ask: Option<Ask>, paused: &mut Vec<String>) -> Result<()> {
    match ask {
        Some(Ask::Pause { pids, is_call }) => {
            let names: Vec<String> = dbus(bus, "ListNames", &()).await?.body().deserialize()?;
            for player in names.into_iter().filter(|n| n.starts_with(PLAYER)) {
                let pid = match dbus(bus, "GetConnectionUnixProcessID", &player).await {
                    Ok(pid) => pid.body().deserialize::<u32>()?,
                    // It closed just now.
                    Err(_) => continue,
                };
                let of_call = pids.iter().any(|stream| is_or_has_parent(*stream, pid));
                if of_call || is_call(&player[PLAYER.len()..]) || !status(bus, &player).await.is_some_and(|s| s == "Playing") {
                    continue;
                }
                if control(bus, &player, "Pause").await.is_ok() {
                    paused.push(player);
                }
            }
        }
        Some(Ask::Resume) => {
            for player in std::mem::take(paused) {
                if status(bus, &player).await.is_some_and(|s| s == "Paused") {
                    let _ = control(bus, &player, "Play").await;
                }
            }
        }
        Some(Ask::Notify { title, text }) => {
            let hints: HashMap<&str, Variant> =
                [("suppress-sound", Variant::from(true)), ("transient", Variant::from(true))].into();
            let body = ("XDM-100", 0u32, "audio-input-microphone", title, text, Vec::<&str>::new(), hints, -1i32);
            let to = "org.freedesktop.Notifications";
            bus.call_method(Some(to), "/org/freedesktop/Notifications", Some(to), "Notify", &body).await?;
        }
        Some(Ask::Paused(_)) => {}
        None => {
            let mut still = vec![];
            for player in paused.drain(..) {
                // Playing again, or stopped: somebody else has decided.
                if status(bus, &player).await.is_some_and(|s| s == "Paused") {
                    still.push(player);
                }
            }
            *paused = still;
        }
    }
    Ok(())
}

async fn dbus(
    bus: &Connection,
    method: &str,
    body: &(impl serde::Serialize + zbus::zvariant::DynamicType),
) -> zbus::Result<Message> {
    let to = "org.freedesktop.DBus";
    bus.call_method(Some(to), "/org/freedesktop/DBus", Some(to), method, body).await
}

async fn control(bus: &Connection, player: &str, method: &str) -> zbus::Result<Message> {
    bus.call_method(Some(player), PATH, Some("org.mpris.MediaPlayer2.Player"), method, &()).await
}

async fn status(bus: &Connection, player: &str) -> Option<String> {
    let property = ("org.mpris.MediaPlayer2.Player", "PlaybackStatus");
    let properties = Some("org.freedesktop.DBus.Properties");
    let answer = bus.call_method(Some(player), PATH, properties, "Get", &property).await.ok()?;
    let body = answer.body();
    let status: Variant = body.deserialize().ok()?;
    status.downcast::<String>().ok()
}

/// A browser plays its sound from a child process.
fn is_or_has_parent(mut pid: u32, parent: u32) -> bool {
    while pid > 1 {
        if pid == parent {
            return true;
        }
        let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap_or_default();
        let line = status.lines().find_map(|l| l.strip_prefix("PPid:"));
        pid = line.and_then(|p| p.trim().parse().ok()).unwrap_or(0);
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_child_process_belongs_to_its_parent() {
        let me = std::process::id();
        assert!(is_or_has_parent(me, me));
        assert!(is_or_has_parent(me, std::os::unix::process::parent_id()));
        assert!(!is_or_has_parent(std::os::unix::process::parent_id(), me));
    }
}
