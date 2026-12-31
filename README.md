# xdm100

Linux software for the RØDE XDM-100 USB microphone. It replaces RØDE UNIFY, which runs on Windows and macOS only. Written in Rust, with a [GPUI](https://github.com/zed-industries/gpui) window.

![The Sound page](docs/images/mic.png)

## What it does

- **Sound.** Gain, rumble filter, noise gate, compressor, Aural Exciter and Big Bottom. These run inside the microphone, so every program hears the result. Gain assist listens for 8 seconds and sets the gain. Sounds can be saved as presets. Every step has a live picture of what it does to your voice. Drag it, turn a dial, or click a number and type.
- **Set up my voice.** Stay quiet for 3 seconds, then read a few lines aloud. It measures your room and your voice, sets the gain, the filters, the equaliser and the compressor to match, and says what it found. One click puts your old sound back.
- **Compare.** Say something once and hear that same take through each of your sounds, at the same loudness if you like. The names can be hidden for a blind test. It warns when a sound cuts parts of words away.
- **Studio sound.** Noise removal ([DeepFilterNet 3](docs/THIRD-PARTY.md)) that takes away typing, fans and other people's noise, an equaliser with a live spectrum, a de-esser and a steady level. It runs on the computer. Programs keep using the ordinary "XDM-100" microphone and hear the result, 62 ms later than the plain microphone. The built-in sound "No typing noise" turns on only the noise removal. The Settings page counts the moments when the computer was too busy to keep up. A notification tells you when the microphone loses its USB connection, and when it is back.
- **Voice.** Shows a recording of your voice as a landscape in 3D, with your words along its edge and the melody of your voice above it. Play it, switch between the plain and the studio sound while it plays, and hear it as a call, a colleague's laptop or a phone would play it. Turn a dial and the land changes shape. The page also says in plain words how high, lively, fast, sharp and noisy the voice is. "Live" draws what you say as you say it.
- **Mic check.** Plays back what you say each time you stop talking, so you can compare settings while it plays. "Like a call" plays it at the quality a call sends.
- **Check my level.** In Calls, start the eight-second check. Stay quiet for two seconds, then read the line once. The graph shows the XDM-100 output and marks a quiet ending in purple. With Studio on, you can compare room noise, voice level and peaks before and after processing. These readings come before voice effects and the call app. You can see whether your call preset would change the sound and open **Review preset** without losing the result. The check saves no audio and leaves your settings alone.
- **Desk test.** In Calls, check your voice, then measure five seconds of typing or speech from your speakers. For speakers, play a clip in another app at your usual call volume. You can measure both sounds separately before you choose **Try position B**. Move the boom and repeat with the same words and sounds. A bigger **Voice gap** means your voice stands out more. If your voice and the keys both get 6 dB quieter, the gap stays the same. The test measures speaker pickup before echo cancellation in the call app. It saves no audio and clears the results when you close it.
- **Voice effects.** Reverb, echo, pitch, robot, megaphone and disguise. These run on the computer, so programs hear them through the ordinary microphone too. The window lists the programs that are using a microphone and lets you choose, for each one, the plain XDM-100 or a mix with the effects.
- **Go private.** Try a sound while the XDM-100, Call and Stream microphones send silence to other apps. Wait for confirmation. This leaves local monitoring, recording and any other microphone running. A call starting or ending leaves the XDM-100 private. Choose Resume or close the last XDM-100 window to let apps hear it again. If the mic or PipeWire reconnects, wait for confirmation again. For a private conversation, mute in the call app too.
- **Mixer.** Combines the microphone, programs and pads, with a separate blend for a stream, a call, recordings, speakers and headphones. While it is on, it adds PipeWire devices whose names start with "Mixer:". They go away when it is turned off. The XDM-100 itself stays available as a normal microphone. "The last minute" shows how loud every channel was.
- **Pads.** 64 buttons that play a sound, change your voice, control the mix or send MIDI. Cut and fade a sound on its picture, and press the pads with the keys 1 to 8.
- **Library.** Your recordings, as one WAV file or one for each channel as well. A very long one goes on in a second part before the file gets too large to open. The volume is set to -16 LUFS when you stop. Save copies outside the Library at the loudness Spotify, YouTube and other services ask for. Move a finished recording to the desktop Trash to remove the whole take, including its tracks and transcript. If you restore it in your file manager, refresh the Library to see it again.
- **Calls.** Notices when Teams, Zoom or another program you name uses the microphone. It shows who talks and for how long, keeps a history, and can change the sound, pause music and turn voice effects off for the call. Only the times are kept. The sound of a call is kept only after you press "Take notes" in it. While notes run, "Mark this moment" puts a flag there, named afterwards by the words that were being said. For a key of your desktop, use `xdm100d call mark`. Afterwards it lists the promises and requests that were said. It warns you when a call uses another microphone. Any past call can be given a name.
- **Transcripts.** Get the text of a recording, read along while it plays, search in it, and cross out words that saved copies leave out. The recording itself keeps everything. If an edit fails to save, use Retry before closing the window. Text, subtitles and audio copies use the edits shown in this window.
- **Chapters.** In a Library transcript, open Chapters to jump between stretches of speech separated by more than 1.5 seconds. Choose a chapter or select words, then save a bookmark to name the selection. Save it again to rename it. Names stay in `bookmarks.json` beside the recording. Copy time link and Paste time link return to the same words in the open recording without starting playback. Play original includes crossed-out words. The preview shows the original frame range (end excluded) and the length after cuts and overlaps. Save clip uses the saved name and your copy settings.
- **Find.** Ctrl+K finds a page, a step, a sound, a recording or anything that was said in one, and does things such as mute.
- **Dictation.** Press a key, speak, and the words are typed into the focused window, or put on the clipboard on desktops that do not let apps type. Both use a speech model that you download once (672 MB) and that runs on your computer. Nothing you say is sent anywhere.
- **Firmware.** Downloads the update from RØDE, tries it on a simulated microphone and installs it.

![Voice in the Library, with a public domain reading from LibriVox](docs/images/voice.png)

![The Calls page](docs/images/calls.png)

![Desk test comparing two mic positions with simulated typing and speech from speakers](docs/images/desk-test.png)

![A call's transcript in the Library](docs/images/transcript.png)

![The Mixer page](docs/images/mixer.png)

## Install

You need Rust, the PipeWire and ALSA development files, `wireplumber`, `cmake`, `clang`, `libxkbcommon-x11` and a Vulkan driver. The service uses `pw-dump`, `pw-metadata`, `wpctl` and GNU coreutils’ `timeout` for audio routing and status. You need `gio` from GLib to move recordings to the Trash and `ffmpeg` to save MP3 or FLAC copies.

```bash
./install.sh
```

This builds the programs, puts them in `~/.local/bin`, adds a menu entry and starts the user service `xdm100.service`. It asks for your password once, to install a udev rule that lets you open the microphone's controls.

## Update

Running `./install.sh` again on an existing installation replaces the programs and restarts `xdm100.service`, interrupting the live audio service. Wait until any call has ended and its notes have finished saving, and any manual recording has been stopped and finished saving, before updating.

The installer uses `socat`, `jq` and `lslocks` (util-linux) to check the running service before replacing files and again just before restarting. If it reports **busy** or **unknown**, it stops and tells you whether it copied the new files. Run it again when idle. Avoid starting a call or recording during the update, as the last check and the restart are separate operations.

The check includes the three seconds before a new call appears in the window. If call detection is unavailable, wait for it to reconnect. Older services cannot confirm this state. For a one-time upgrade, verify that all calls and saves have finished, stop the old service with `systemctl --user stop xdm100.service`, then run `./install.sh --confirm-stopped`. This accepts a leftover socket only when systemd confirms the service is inactive and the socket refuses a connection. It cannot override a busy service.

## Firmware 1.1.0

Microphones shipped with 1.0.0 work. Version 1.1.0 makes the noise gate dials take effect inside the microphone and lets you hear yourself in headphones plugged into it. The Settings page installs it.

The update sends the same USB reports as RØDE UNIFY does, compared with a capture of UNIFY 1.1.0 updating a simulated microphone. It has updated one real microphone from 1.0.0 to 1.1.0, in 8 seconds. RØDE offers no way back to an older version.

RØDE's firmware is not in this repository. The app downloads it from RØDE's server and accepts only the version it was tested with. See [docs/firmware.md](docs/firmware.md).

## Command line

```bash
xdm100d status
xdm100d mute on|off|toggle
xdm100d gain [0..36]
xdm100d mixer on|off
xdm100d devices
xdm100d pad press|release <0..63>
xdm100d pad stop
xdm100d record start [stereo|multi] [name]
xdm100d record marker "Topic change"
xdm100d record stop
xdm100d record list
xdm100d calls
xdm100d call notes on|keep|off
xdm100d call mark
xdm100d export <mix.wav> <out.wav> spotify wav24
xdm100d transcribe <recording folder>
xdm100d dictate on|off|toggle
xdm100d firmware check
xdm100d firmware fetch
xdm100d firmware update --simulate
```

## Files

- `crates/core`: microphone protocol, settings, mixer and pad models, messages between the service and its clients
- `crates/audio`: sound processing, recorder, pads and PipeWire devices
- `crates/firmware`: download, update and the simulated microphone
- `crates/words`: `xdm100-words`, which turns sound into text in its own process and ends when it is not used
- `crates/cli`: `xdm100d`, the service and command line
- `crates/gui`: `xdm100-gui`, the window
- `docs/protocol.md`: how the microphone is controlled over USB
- `art/mic.py`: the Blender model that the pictures of the microphone are rendered from

Settings are in `~/.config/xdm100/`, recordings in `~/.local/share/xdm100/recordings/` and past calls in `~/.local/share/xdm100/calls.jsonl`.

## Licence

MIT, see [LICENSE](LICENSE). Other people's material is listed in [docs/THIRD-PARTY.md](docs/THIRD-PARTY.md). This project is not connected to RØDE.
