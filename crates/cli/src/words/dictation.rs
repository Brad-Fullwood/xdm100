//! Dictation: listens to the mic, and types each phrase where the cursor is.
use super::{Shared, transcribe::quietest};
use anyhow::{Context, Result, ensure};
use std::{
    env, fs,
    io::Write,
    process::{Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, Sender, channel},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use xdm100_audio::capture::{Capture, RATE, Talking};
use xdm100_core::{
    gain,
    transcript::{spell, spoken_lines},
    words::{Dictation, Said, WordsState},
};

/// Sound kept from before somebody is heard talking, so the first letter is there.
const BEFORE: usize = RATE * 3 / 10;
/// A phrase ends this long after [`Talking`] says it is quiet, which is 0.4 s into the pause.
const AFTER: usize = RATE / 5;
/// Somebody who does not pause gets words after this long.
const LONGEST: usize = RATE * 25;
const SHORTEST: usize = RATE * 12;
const NOBODY: Duration = Duration::from_secs(60);
/// The keys of the shortcut that stopped dictation are up after this long. Typing earlier would
/// make shortcuts of the words.
const KEYS_UP: Duration = Duration::from_millis(400);

const MUTED: &str = "The mic is muted.";
const COPIED: &str = "This desktop does not let apps type. The words are on the clipboard, ready to paste.";

/// One session at a time puts its words down. The next one listens meanwhile.
static TURN: Mutex<()> = Mutex::new(());

pub struct Session {
    stop: Arc<AtomicBool>,
    thread: JoinHandle<()>,
}

impl Session {
    pub fn start(shared: &Arc<Shared>) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let number = {
            let mut state = shared.state();
            state.dictation = Dictation::Starting;
            state.notice = None;
            let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |t| t.as_secs());
            state.next_passage(now);
            shared.session.fetch_add(1, Ordering::Relaxed) + 1
        };
        let session = Work { shared: shared.clone(), stop: stop.clone(), number };
        let thread = thread::spawn(move || {
            let notice = session.run().err().map(|e| format!("{e:#}"));
            session.update(|state| {
                state.dictation = Dictation::Off;
                if notice.is_some() {
                    state.notice = notice.clone();
                }
            });
            if let Some(notice) = notice {
                notify(&notice);
            }
        });
        Self { stop, thread }
    }

    pub fn stop(self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    pub fn ended(&self) -> bool {
        self.thread.is_finished() || self.stop.load(Ordering::Relaxed)
    }
}

struct Work {
    shared: Arc<Shared>,
    stop: Arc<AtomicBool>,
    number: usize,
}

impl Work {
    /// Changes the state, unless a newer dictation has taken over.
    fn update(&self, change: impl FnOnce(&mut WordsState)) {
        let mut state = self.shared.state();
        if self.shared.session.load(Ordering::Relaxed) == self.number {
            change(&mut state);
        }
    }

    fn run(&self) -> Result<()> {
        let (heard_tx, heard) = channel::<Vec<f32>>();
        let source = gain::source()?.context("The mic is not connected.")?;
        // The capture may not wait, so it only passes the sound on.
        let capture = Capture::open("dictation", &source.name, 1, move |sound| {
            let _ = heard_tx.send(sound.to_vec());
        })?;
        let (phrases, wanted) = channel();
        thread::scope(|scope| {
            let writer = scope.spawn(|| self.write_down(wanted));
            notify("Listening. Say what you want to type.");
            let end = self.listen(&capture, heard, &phrases);
            drop(capture);
            drop(phrases);
            self.update(|state| state.dictation = Dictation::Finishing);
            let written = writer.join().unwrap_or_else(|_| Ok(()));
            written.and(end)
        })
    }

    /// Divides what is said into phrases, until told to stop or nobody talks. An error is the
    /// reason to show.
    fn listen(&self, capture: &Capture, heard: Receiver<Vec<f32>>, phrases: &Sender<Vec<f32>>) -> Result<()> {
        let mut cutter = Cutter::default();
        let mut last = Instant::now();
        loop {
            // None comes when the mic is gone, which `ended` tells.
            let sound = heard.recv_timeout(Duration::from_millis(100)).unwrap_or_default();
            if let Some(phrase) = cutter.hear(&sound) {
                let _ = phrases.send(phrase);
            }
            if cutter.talking {
                last = Instant::now();
            }
            let muted = self.shared.muted.load(Ordering::Relaxed);
            self.update(|state| {
                if muted {
                    state.notice = Some(MUTED.into());
                } else if !muted && state.notice.as_deref() == Some(MUTED) {
                    state.notice = None;
                }
            });
            let end = if self.stop.load(Ordering::Relaxed) {
                Ok(())
            } else if capture.ended() {
                Err(anyhow::anyhow!("The mic was disconnected."))
            } else if last.elapsed() > NOBODY {
                Err(anyhow::anyhow!("Dictation stopped, because nobody spoke for a minute."))
            } else {
                continue;
            };
            // Sound that was on its way here.
            for sound in heard.try_iter() {
                if let Some(phrase) = cutter.hear(&sound) {
                    let _ = phrases.send(phrase);
                }
            }
            if let Some(phrase) = cutter.rest() {
                let _ = phrases.send(phrase);
            }
            return end;
        }
    }

    /// Turns phrases into text, in order.
    fn write_down(&self, phrases: Receiver<Vec<f32>>) -> Result<()> {
        let _turn = TURN.lock();
        self.shared.speech.hear_now(&[], 0)?;
        self.update(|state| {
            if state.dictation == Dictation::Starting {
                state.dictation = Dictation::Listening;
            }
        });
        let mut text = String::new();
        let mut typing = true;
        let mut stopped = None;
        for phrase in phrases {
            let settings = self.shared.settings();
            let words = self.shared.speech.hear_now(&phrase, RATE as u32)?;
            let said = Said { who: None, words: spell(words, &settings.vocabulary) };
            let mut phrase = spoken_lines(&said.text());
            if phrase.is_empty() {
                continue;
            }
            if !text.is_empty() && !text.ends_with('\n') && !phrase.starts_with('\n') {
                phrase.insert(0, ' ');
            }
            text += &phrase;
            self.update(|state| state.last_words.clone_from(&text));
            if self.stop.load(Ordering::Relaxed) {
                let since = *stopped.get_or_insert_with(Instant::now);
                thread::sleep(KEYS_UP.saturating_sub(since.elapsed()));
            }
            if settings.type_text && typing {
                let typed = type_text(&phrase);
                typing = typed.is_ok();
                self.update(|state| state.no_typing = !typing);
                if let Err(e) = typed {
                    eprintln!("dictation: {e:#}");
                    notify(COPIED);
                }
            }
            if !settings.type_text || !typing {
                copy(&text)?;
            }
        }
        Ok(())
    }
}

/// Cuts sound into phrases at the pauses.
#[derive(Default)]
struct Cutter {
    voice: Talking,
    sound: Vec<f32>,
    /// Samples since the last speech, once there is speech in `sound`.
    quiet: Option<usize>,
    talking: bool,
}

impl Cutter {
    fn hear(&mut self, sound: &[f32]) -> Option<Vec<f32>> {
        self.sound.extend(sound);
        self.talking = self.voice.hear(sound);
        match &mut self.quiet {
            _ if self.talking => self.quiet = Some(0),
            None => {
                let old = self.sound.len().saturating_sub(BEFORE);
                self.sound.drain(..old);
            }
            Some(quiet) => {
                *quiet += sound.len();
                if *quiet >= AFTER {
                    return self.rest();
                }
            }
        }
        if self.sound.len() < LONGEST {
            return None;
        }
        let after = self.sound.split_off(quietest(&self.sound, SHORTEST, RATE));
        Some(std::mem::replace(&mut self.sound, after))
    }

    /// The phrase so far.
    fn rest(&mut self) -> Option<Vec<f32>> {
        self.quiet.take().map(|_| std::mem::take(&mut self.sound))
    }
}

/// The service can start before the desktop does, and then does not know where that is.
fn wayland() -> Option<String> {
    env::var("WAYLAND_DISPLAY").ok().or_else(|| {
        let folder = fs::read_dir(env::var_os("XDG_RUNTIME_DIR")?).ok()?;
        let names = folder.flatten().filter_map(|f| f.file_name().into_string().ok());
        names.filter(|n| n.starts_with("wayland-") && !n.ends_with(".lock")).min()
    })
}

fn program(name: &str) -> Command {
    let mut command = Command::new(name);
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    if let Some(display) = wayland() {
        command.env("WAYLAND_DISPLAY", display);
    }
    command
}

fn type_text(text: &str) -> Result<()> {
    let status = program("wtype").args(typing(text)).status().context("run wtype")?;
    ensure!(status.success(), "wtype cannot type here: {status}");
    Ok(())
}

/// What `wtype` is told. A new line is Shift+Enter, because Enter alone sends a chat message.
fn typing(text: &str) -> Vec<&str> {
    let mut keys = vec![];
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 {
            keys.extend(["-M", "shift", "-k", "Return", "-m", "shift"]);
        }
        // An argument that starts with "-" is an option.
        let text = line.trim_start_matches('-');
        keys.extend(["-k", "minus"].repeat(line.len() - text.len()));
        if !text.is_empty() {
            keys.push(text);
        }
    }
    keys
}

fn copy(text: &str) -> Result<()> {
    let mut child = program("wl-copy")
        .stdin(Stdio::piped())
        .spawn()
        .context("The words cannot go on the clipboard, because wl-copy is not installed")?;
    child.stdin.take().context("no input")?.write_all(text.as_bytes())?;
    let status = child.wait()?;
    ensure!(status.success(), "The words could not go on the clipboard.");
    Ok(())
}

/// Dictation is often used with no window of this app in sight.
fn notify(text: &str) {
    let mut command = program("notify-send");
    command.args(["-a", "XDM-100", "-t", "4000", "-h", "string:x-canonical-private-synchronous:xdm100"]);
    command.args(["Dictation", text]);
    thread::spawn(move || command.status());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_lines_are_typed_without_sending() {
        let shift_enter = ["-M", "shift", "-k", "Return", "-m", "shift"];
        assert_eq!(typing("\n"), shift_enter);
        assert_eq!(typing("--5 -"), ["-k", "minus", "-k", "minus", "5 -"]);
        assert_eq!(typing("one\ntwo").iter().filter(|k| **k == "Return").count(), 1);
    }

    #[test]
    fn silence_makes_no_phrases_and_keeps_little_sound() {
        let mut cutter = Cutter::default();
        for _ in 0..300 {
            assert!(cutter.hear(&[0.0; 480]).is_none());
        }
        assert_eq!(cutter.sound.len(), BEFORE);
        assert!(cutter.rest().is_none());
    }
}
