# Sound on this computer

- The mixer runs in `crates/audio/src/pipewire_backend.rs`: one PipeWire loop thread with a 256-frame timer. Its streams run on PipeWire's own real-time thread and reach the loop through a `Ring`.
- **A thread that runs a PipeWire loop must never start or wait for another program** (`pw-dump`, `ffmpeg`). PipeWire makes each new program wait for our threads, so both stop, and every program that starts to use sound hangs with them. Do such work on a plain thread and send the result over a channel.
- `crates/audio/src/capture.rs` listens to one microphone or one program's playback stream on a thread of its own. The program keeps playing to its own device.
- A mono microphone needs a mono stream. PipeWire links it to the left side only of a stereo one.
- **Studio sound** is a WirePlumber smart filter. Its output has `filter.smart`, a `filter.smart.target` naming the XDM-100, and the class `Audio/Source/Internal`, which keeps it out of the microphone lists of programs. WirePlumber then links every program that uses the XDM-100 to it, also programs that are already recording, and links them back to the microphone when the service stops. Our own capture has the same `node.link-group`, so it gets the plain microphone.
- `crates/audio/src/programs.rs` follows PipeWire's list of programs without polling. `crates/cli/src/calls.rs` decides from it when a call starts and ends, and listens to both sides with the speech detector.
- Speech from loudspeakers comes back through the microphone. While the others talk, you only count as talking when your microphone is near the level you usually have (`Echo` in `crates/cli/src/calls/hear.rs`).
- A mute inside the call program cannot be seen from outside. What you say then still counts as talking.
- The voice set-up (`crates/audio/src/tune.rs`) measures the plain microphone, so the modules inside it are switched off while it listens and that is never saved. A call that starts or ends then stops the listening first, because it swaps the sound itself.
