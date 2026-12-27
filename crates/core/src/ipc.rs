//! Messages between the service and its clients: one JSON object per line on a Unix socket.
use crate::{
    calls::{Call, CallSettings, PastCall},
    compare::{CompareState, Comparing},
    mixer::{ActiveActions, Mix, Mixer, PadSound, PadStatus, Pads, Tracks, Virtual},
    protocol::Firmware,
    recording::{ExportFormat, ExportPreset, RecorderState, RecordingEntry},
    said::{Found, Query},
    settings::{Preset, Settings},
    studio::{Studio, StudioMeters, Tune, TuneStep},
    study::{Study, StudyRequest, Taste},
    words::{TextFormat, Transcript, WordsSettings, WordsState},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    env,
    io::{self, BufRead, BufReader, Write},
    os::unix::net::UnixStream,
    path::PathBuf,
};

/// Version 1 adds reversible Trash, acknowledged transcript edits and versioned copy requests.
/// A missing field on an older service must never enable destructive fallback requests.
pub const LIBRARY_VERSION: u8 = 1;
/// Version 2 adds playback bounded by original word times.
pub const CLIP_VERSION: u8 = 2;

/// Replies are broadcast. Two windows can both be saving their first edit to the same recording.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestId {
    pub window: u64,
    pub revision: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CopySource {
    Audio { file: PathBuf, preset: ExportPreset, format: ExportFormat },
    Text { dir: PathBuf, format: TextFormat },
}

#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Request {
    /// Answered with an [`Event::State`].
    Get,
    /// Send the settings to the mic and save them.
    Set(Settings),
    /// Let everyone hear another sound for a while. `None` brings the user's own back, which is what stays saved. It
    /// ends by itself with a change of the sound, with a call that starts or ends, and when no client has meters on.
    Try(Option<Preset>),
    Mute(bool),
    /// Let programs hear nothing while this app still hears the mic. It ends by itself with a call that starts or
    /// ends, with the mic unplugged, and when no client has meters on.
    Aside(bool),
    /// Start or stop [`Event::Meters`] for this client.
    Meters(bool),
    /// Have [`Meters::studio`] filled too, which keeps the mic open.
    Spectrum(bool),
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
    /// Stops the sound of one pad, whatever a press does.
    PadStop(u8),
    /// Play the sound of this pad once to the user alone, on the Monitor mix, or stop that.
    PadPreview(u8),
    /// Answered with an [`Event::PadSounds`].
    ListPadSounds,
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
    /// Play the original sound from start up to (but excluding) end, in seconds.
    PlayClip { file: PathBuf, span: [f64; 2] },
    /// Turn the mic check on or off: it plays back what you say, over and over. It ends by itself
    /// when no client has meters on.
    MicCheck(bool),
    /// Play the last words of the mic check again.
    MicCheckReplay,
    /// Play the mic check as a call sends it: through Opus at 32 kbit/s.
    MicCheckAsCall(bool),
    /// Play only this part of the mic check, from one pitch to another in Hz.
    Solo(Option<[f64; 2]>),
    /// Look at the voice in a recording. Answered with an [`Event::Study`].
    Study(StudyRequest),
    /// Play the part of the last study over and over, change how, or stop. It ends by itself when no
    /// client has meters on.
    Taste(Option<Taste>),
    /// Move to this many seconds into the part.
    SeekTaste(f64),
    /// Start or end a take of the untouched voice, to hear it through several sounds. The modules
    /// inside the mic are off while it is made.
    Take(bool),
    /// Play the take over and over through these sounds, change what is heard, or stop. It ends by
    /// itself when no client has meters on.
    Compare(Option<Comparing>),
    /// Move to this many seconds into the take.
    SeekCompare(f64),
    /// Move the recording being played to this many seconds from its start.
    SeekRecording(f64),
    /// Play recordings so many times as fast, from 1 to 2, at their own pitch.
    PlaySpeed(f64),
    RenameRecording {
        dir: PathBuf,
        name: String,
    },
    /// Older clients used this for saved recordings. Treat it as Trash, never as live discard.
    DeleteRecording(PathBuf),
    /// A distinct request so an old service cannot mistake this for permanent deletion.
    TrashRecording(PathBuf),
    /// A new client must never ask a legacy service to write directly over an original file.
    SaveCopy { id: RequestId, source: CopySource, output: PathBuf, cuts: Vec<[f64; 2]> },
    /// Export a recording with loudness normalization and format conversion.
    ExportRecording {
        source: PathBuf,
        output: PathBuf,
        preset: ExportPreset,
        format: ExportFormat,
        /// Parts to leave out, in seconds.
        #[serde(default)]
        cuts: Vec<[f64; 2]>,
    },
    /// Refresh available PipeWire input/output hardware devices.
    ListDevices,
    /// Send a program's sound to a mixer channel, or back to the default speakers. The id is
    /// [`AppStream::id`].
    RouteApp { id: u32, to: Option<Virtual> },
    /// Let a program record a mix, or the XDM-100 itself for `None`. Turns the mixer and the mix
    /// on when needed. The id is [`Listener::id`].
    RouteListener { id: u32, to: Option<Mix> },
    SetStudio(Studio),
    /// Set the mic up for the user's voice.
    Tune(TuneStep),
    SetCalls(CallSettings),
    /// Keep the sound of this call and make notes of it when it ends, or stop and throw it away.
    CallNotes(bool),
    /// Stop the notes of this call and keep what there is of them.
    KeepCallNotes,
    /// Mark this moment in the notes of the call.
    CallMark,
    /// Answered with an [`Event::Call`] and an [`Event::PastCalls`].
    ListCalls,
    /// Forget all past calls. Their recordings stay.
    ClearCalls,
    /// Forget the past call that started then. Its recording stays.
    ForgetCall(u64),
    /// Give the past call that started then a name, or none.
    NameCall { started: u64, name: String },
    SetWords(WordsSettings),
    DownloadModel,
    /// Delete the speech model, or stop its download.
    RemoveModel,
    /// Start or stop dictation.
    Dictate(bool),
    /// Forget what was dictated.
    ClearWords,
    /// Change the dictated passage that started then. Without words it is forgotten.
    SetPassage { at: u64, text: String },
    /// Make a transcript of the recording in this folder.
    Transcribe(PathBuf),
    /// Stop making that transcript, or take it out of the queue.
    StopTranscript(PathBuf),
    /// Answered with an [`Event::Transcript`].
    GetTranscript(PathBuf),
    /// Change which parts of a recording its copies leave out.
    SetCuts { dir: PathBuf, cuts: Vec<[f64; 2]>, #[serde(default)] edit: Option<RequestId> },
    /// Write a transcript to a file. Answered with an [`Event::ExportResult`].
    SaveTranscript {
        dir: PathBuf,
        output: PathBuf,
        format: TextFormat,
        /// The exact cuts shown when saving. Only legacy clients omit this.
        #[serde(default)]
        cuts: Option<Vec<[f64; 2]>>,
    },
    /// Look for words in the transcripts of recordings. Answered with an [`Event::FoundSaid`].
    FindSaid(Query),
}

#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Event {
    State(State),
    Meters(Meters),
    Recordings(Vec<RecordingEntry>),
    RecordingsError(String),
    CutsSaved { dir: PathBuf, edit: RequestId, error: Option<String> },
    ExportResult {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<RequestId>,
        output: Option<PathBuf>,
        error: Option<String>,
    },
    /// The call going on now, when it starts and ends and once a second. Ten times a second to
    /// clients that have meters on.
    Call(Option<Call>),
    /// The last 200, newest first.
    PastCalls(Vec<PastCall>),
    /// History could not be read. The live call is independent of this list.
    CallHistoryError(String),
    /// `None` when there is no transcript.
    Transcript { dir: PathBuf, transcript: Option<Transcript> },
    TranscriptError { dir: PathBuf, error: String },
    /// Goes to every client, so compare [`Found::query`] with what was asked.
    FoundSaid(Found),
    /// Only to clients that have asked for one.
    Study(Box<Study>),
    /// What the pads' files hold, by file, when asked and each time some are read. A file that is
    /// missing here is still being read.
    PadSounds(BTreeMap<PathBuf, PadSound>),
}

/// How well this computer kept up with the steps that it does itself, since the service started.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct KeepingUp {
    /// Sound that went through them.
    pub minutes: u32,
    /// Moments when sound went missing.
    pub breaks: u32,
    /// Moments when the noise remover was late, so that some noise could be heard.
    pub noisy: u32,
    /// The last of both, in seconds since 1970.
    pub last: Option<u64>,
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
    pub studio: StudioMeters,
    /// Seconds into the part that [`Request::Taste`] plays.
    pub taste: Option<f32>,
    /// Seconds into the take that [`Request::Compare`] plays.
    pub compare: Option<f32>,
    /// How far the mic check has played its words, from 0 to 1.
    pub check: Option<f32>,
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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckPhase {
    #[default]
    Waiting,
    Speaking,
    Playing,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CheckState {
    pub phase: CheckPhase,
    /// How loud the last words were, as an average in dB below full scale.
    pub level_db: Option<i32>,
    /// How much louder they are played.
    pub raised_db: Option<i32>,
    /// It is played as a call sends it.
    pub as_call: bool,
    /// The loudest point of each slice of the last words, from 0 to 255, and their length.
    pub peaks: Vec<u8>,
    pub tenths: u32,
}

/// What a program that uses a microphone hears.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Hears {
    /// The XDM-100, with studio sound and voice pedals when they are on.
    Xdm100,
    Mix(Mix),
    /// Another microphone, by its description.
    Other(String),
}

/// A program that is using a microphone now.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Listener {
    /// PipeWire node id.
    pub id: u32,
    pub name: String,
    pub hears: Hears,
    /// It hears the mic itself, without the studio sound or the mixer in between.
    #[serde(default)]
    pub plain: bool,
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

/// An empty list only means nobody is listening after PipeWire has answered.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ListenerStatus {
    #[default]
    Checking,
    Ready,
    Unavailable,
}

/// The call detector runs even when no window is reading the meters.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CallActivity {
    #[default]
    Unavailable,
    Idle,
    Pending,
    Active,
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
    pub library_version: u8,
    /// A move to desktop Trash may take time, especially on a separate volume.
    pub moving_to_trash: Option<PathBuf>,
    pub devices: AudioDevices,
    pub apps: Vec<AppStream>,
    pub keeping_up: KeepingUp,
    pub listener_status: ListenerStatus,
    pub listeners: Vec<Listener>,
    /// `None` while the mic check is off.
    pub check: Option<CheckState>,
    pub studio: Studio,
    /// The user's own sound, while everyone hears another one for a while.
    pub own: Option<Preset>,
    /// `None` while programs hear the mic as usual.
    pub aside: Option<Aside>,
    /// `None` while the mic is not being set up.
    pub tune: Option<Tune>,
    pub compare: CompareState,
    pub calls: CallSettings,
    pub call_activity: CallActivity,
    pub words_settings: WordsSettings,
    pub words: WordsState,
    /// Why the last attempt to reach the mic or audio engine failed.
    pub error: Option<String>,
}

/// Programs are kept from hearing the mic.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Aside {
    /// Some program can still hear it.
    Starting,
    On,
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
