# Sound on this computer

- The mixer runs in `crates/audio/src/pipewire_backend.rs`: one PipeWire loop thread with a 256-frame timer. Its streams run on PipeWire's own real-time thread and reach the loop through a `Ring`.
- **A thread that runs a PipeWire loop must never start or wait for another program** (`pw-dump`, `ffmpeg`). PipeWire makes each new program wait for our threads, so both stop, and every program that starts to use sound hangs with them. Do such work on a plain thread and send the result over a channel.
- `crates/audio/src/capture.rs` listens to one microphone or one program's playback stream on a thread of its own. The program keeps playing to its own device.
- A mono microphone needs a mono stream. PipeWire links it to the left side only of a stereo one.
- **Studio sound** is a WirePlumber smart filter. Its output has `filter.smart`, a `filter.smart.target` naming the XDM-100, and the class `Audio/Source/Internal`, which keeps it out of the microphone lists of programs. WirePlumber then links every program that uses the XDM-100 to it, also programs that are already recording, and links them back to the microphone when the service stops. Our own capture has the same `node.link-group`, so it gets the plain microphone.
