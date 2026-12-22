//! Messages between the service and its clients: one JSON object per line on a Unix socket.
use crate::{
    mixer::{ActiveActions, Mix, Mixer, PadStatus, Pads, Tracks, Virtual},
    protocol::Firmware,
    recording::{ExportFormat, ExportPreset, RecorderState, RecordingEntry},
    settings::Settings,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    env,
    io::{self, BufRead, BufReader, Write},
    os::unix::net::UnixStream,
    path::PathBuf,
};

#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Request {
    /// Answered with an [`Event::State`].
    Get,
    /// Send the settings to the mic and save them.
    Set(Settings),
    Mute(bool),
    /// Start or stop [`Event::Meters`] for this client.
    Meters(bool),
    /// Update and persist the virtual mixer configuration.
    SetMixer(Mixer),
    /// Update and persist the SMART pad assignments.
    SetPads(Pads),
    /// Trigger a SMART pad (0..63).
    PadPress(u8),
    /// Release a SMART pad (0..63), used for Hold and momentary actions.
    PadRelease(u8),
    /// Stop all active sound pads and momentary actions.
    PadStopAll,
    /// Start recording the Recording mix (or multitrack).
    RecordStart {
        tracks: Tracks,
        name: Option<String>,
    },
    /// Stop the current recording.
    RecordStop,
    /// Add a timestamped marker to the active recording.
    RecordMarker(String),
    /// Request the current list of saved recordings.
    ListRecordings,
    /// Start or stop auditioning a recording through the Monitor mix.
    PlayRecording(Option<PathBuf>),
    /// Move the recording being played to this many seconds from its start.
    SeekRecording(f64),
    RenameRecording {
        dir: PathBuf,
        name: String,
    },
    /// Delete a saved recording directory.
    DeleteRecording(PathBuf),
    /// Export a recording with loudness normalization and format conversion.
    ExportRecording {
        source: PathBuf,
        output: PathBuf,
        preset: ExportPreset,
        format: ExportFormat,
    },
    /// Refresh available PipeWire input/output hardware devices.
    ListDevices,
    /// Send a program's sound to a mixer channel, or back to the default speakers. The id is
    /// [`AppStream::id`].
    RouteApp { id: u32, to: Option<Virtual> },
}

#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Event {
    State(State),
    Meters(Meters),
    Recordings(Vec<RecordingEntry>),
    ExportResult {
        output: Option<PathBuf>,
        error: Option<String>,
    },
}

/// Peaks from 0.0 to 1.0. A stage that is off has no `[before, after]`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Meters {
    pub output: f32,
    pub gate: Option<[f32; 2]>,
    pub compressor: Option<[f32; 2]>,
    pub channels: BTreeMap<String, [f32; 2]>,
    pub mixes: BTreeMap<Mix, [f32; 2]>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioDevice {
    pub name: String,
    pub description: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioDevices {
    pub inputs: Vec<AudioDevice>,
    pub outputs: Vec<AudioDevice>,
}

/// A program that is playing sound now.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppStream {
    /// PipeWire node id.
    pub id: u32,
    /// The program, such as "Firefox".
    pub name: String,
    /// What it is playing, when it says so.
    pub media: String,
    /// The mixer channel it plays into. `None` when it goes straight to a real device.
    pub to: Option<Virtual>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    /// `None` while the mic is unplugged.
    pub mic: Option<MicState>,
    pub settings: Settings,
    pub mixer: Mixer,
    pub mixer_running: bool,
    pub pads: Pads,
    pub pad_status: BTreeMap<u8, PadStatus>,
    pub actions: ActiveActions,
    pub recorder: RecorderState,
    pub devices: AudioDevices,
    pub apps: Vec<AppStream>,
    /// Why the last attempt to reach the mic or audio engine failed.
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
