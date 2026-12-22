//! Messages between the service and its clients: one JSON object per line on a Unix socket.
use crate::{protocol::Firmware, settings::Settings};
use serde::{Deserialize, Serialize};
use std::{
    env,
    io::{self, BufRead, BufReader, Write},
    os::unix::net::UnixStream,
    path::PathBuf,
};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Request {
    /// Answered with a [`Event::State`].
    Get,
    /// Send the settings to the mic and save them.
    Set(Settings),
    Mute(bool),
    /// Start or stop [`Event::Meters`] for this client.
    Meters(bool),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Event {
    State(State),
    Meters(Meters),
}

/// Peaks from 0.0 to 1.0. A stage that is off has no `[before, after]`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Meters {
    pub output: f32,
    pub gate: Option<[f32; 2]>,
    pub compressor: Option<[f32; 2]>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct State {
    /// `None` while the mic is unplugged.
    pub mic: Option<MicState>,
    pub settings: Settings,
    /// Why the last attempt to reach the mic failed.
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MicState {
    pub firmware: Firmware,
    pub muted: bool,
}

pub fn socket_path() -> PathBuf {
    env::var_os("XDG_RUNTIME_DIR")
        .map_or_else(env::temp_dir, PathBuf::from)
        .join("xdm100.sock")
}

pub fn send(mut to: impl Write, message: &impl Serialize) -> io::Result<()> {
    let mut line = serde_json::to_vec(message)?;
    line.push(b'\n');
    to.write_all(&line)
}

/// A client's connection to the service.
pub struct Client {
    writer: UnixStream,
    reader: BufReader<UnixStream>,
}

impl Client {
    pub fn connect() -> io::Result<Self> {
        let writer = UnixStream::connect(socket_path())?;
        let reader = BufReader::new(writer.try_clone()?);
        Ok(Self { writer, reader })
    }

    pub fn send(&self, request: &Request) -> io::Result<()> {
        send(&self.writer, request)
    }

    /// Wait for the next event.
    pub fn wait(&mut self) -> io::Result<Event> {
        let mut line = String::new();
        if self.reader.read_line(&mut line)? == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        Ok(serde_json::from_str(&line)?)
    }

    pub fn split(self) -> (UnixStream, impl FnMut() -> io::Result<Event> + Send) {
        let Self { writer, reader } = self;
        let mut half = Client {
            writer: writer.try_clone().expect("clone socket"),
            reader,
        };
        (writer, move || half.wait())
    }
}
