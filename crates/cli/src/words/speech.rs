//! Runs `xdm100-words`, the program that turns speech into words, while there is work for it.
use anyhow::{Context, Result, bail};
use std::{
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::{
        Mutex, MutexGuard,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use xdm100_core::{
    ipc,
    words::{Hear, Heard, Word},
};

const PROGRAM: &str = "xdm100-words";
/// The program ends after this long without work, which frees its 1.2 GB.
const IDLE: Duration = Duration::from_secs(180);

pub struct Speech {
    model: PathBuf,
    running: Mutex<Option<Running>>,
    /// Dictated phrases waiting for their turn. Transcripts let them go first.
    urgent: AtomicUsize,
}

struct Running {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    used: Instant,
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Speech {
    pub fn new(model: PathBuf) -> Self {
        Self { model, running: Mutex::default(), urgent: AtomicUsize::new(0) }
    }

    fn lock(&self) -> MutexGuard<'_, Option<Running>> {
        self.running.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Words for dictation. No sound only loads the model.
    pub fn hear_now(&self, sound: &[f32], rate: u32) -> Result<Vec<Word>> {
        self.urgent.fetch_add(1, Ordering::SeqCst);
        let words = self.ask(&mut self.lock(), sound, rate);
        self.urgent.fetch_sub(1, Ordering::SeqCst);
        words
    }

    /// Words for a transcript, after everything dictated.
    pub fn hear(&self, sound: &[f32], rate: u32) -> Result<Vec<Word>> {
        loop {
            while self.urgent.load(Ordering::SeqCst) > 0 {
                thread::sleep(Duration::from_millis(20));
            }
            let mut running = self.lock();
            if self.urgent.load(Ordering::SeqCst) == 0 {
                return self.ask(&mut running, sound, rate);
            }
        }
    }

    fn ask(&self, slot: &mut Option<Running>, sound: &[f32], rate: u32) -> Result<Vec<Word>> {
        // The program may have been killed while it had nothing to do.
        if slot.as_mut().is_some_and(|r| !matches!(r.child.try_wait(), Ok(None))) {
            *slot = None;
        }
        let running = match slot {
            Some(running) => running,
            None => slot.insert(self.start()?),
        };
        running.used = Instant::now();
        if sound.is_empty() {
            return Ok(vec![]);
        }
        let answer = running.send(sound, rate).and_then(|()| running.answer());
        running.used = Instant::now();
        match answer {
            Ok(Heard::Words(words)) => Ok(words),
            Ok(Heard::Failed(error)) => bail!("The speech program has a problem: {error}"),
            _ => {
                *slot = None;
                bail!("The speech program stopped. Try again.")
            }
        }
    }

    fn start(&self) -> Result<Running> {
        let beside = std::env::current_exe()?.with_file_name(PROGRAM);
        let program = if beside.exists() { beside } else { PROGRAM.into() };
        let mut child = Command::new(program)
            .arg(&self.model)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            // It writes a line for every sound it converts.
            .stderr(Stdio::null())
            .spawn()
            .context("The speech program xdm100-words does not start")?;
        let input = child.stdin.take().context("no input")?;
        let output = BufReader::new(child.stdout.take().context("no output")?);
        let mut running = Running { child, input, output, used: Instant::now() };
        match running.answer() {
            Ok(Heard::Ready) => Ok(running),
            Ok(Heard::Failed(error)) => bail!("The speech program has a problem: {error}"),
            _ => bail!("The speech program stopped while it loaded the model."),
        }
    }

    /// Ends the program when it has had nothing to do for a while.
    pub fn rest(&self) {
        if let Ok(mut running) = self.running.try_lock()
            && let Some(idle) = running.take_if(|r| r.used.elapsed() > IDLE)
        {
            thread::spawn(|| drop(idle));
        }
    }

    pub fn stop(&self) {
        *self.lock() = None;
    }
}

impl Running {
    fn send(&mut self, sound: &[f32], rate: u32) -> Result<()> {
        ipc::send(&mut self.input, &Hear { samples: sound.len(), rate })?;
        let bytes: Vec<u8> = sound.iter().flat_map(|s| s.to_le_bytes()).collect();
        self.input.write_all(&bytes)?;
        Ok(self.input.flush()?)
    }

    fn answer(&mut self) -> Result<Heard> {
        let mut line = String::new();
        self.output.read_line(&mut line)?;
        Ok(serde_json::from_str(&line)?)
    }
}
