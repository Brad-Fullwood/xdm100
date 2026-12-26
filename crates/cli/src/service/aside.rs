//! Keeps the mic away from every program for a while, so that a sound can be tried during a call.
//!
//! PipeWire can mute each program's recording as well, but WirePlumber remembers that, and a program would then stay
//! silent after a crash of this service. The studio filter and the mixer end with the service.
use super::{Programs, Service};
use crate::calls::Do;
use std::time::{Duration, Instant};
use xdm100_core::ipc::{Aside, Event};

/// WirePlumber moves programs to the filter in well under a second.
const LONGEST: Duration = Duration::from_secs(4);

impl Service {
    pub(super) fn set_aside(&mut self, on: bool) {
        // Only an open window keeps listener discovery and the privacy gate alive.
        // Otherwise the next service tick would immediately undo a CLI request.
        if on && !self.peers.iter().any(|peer| peer.meters) {
            self.request_error = Some("Keep the XDM-100 window open to use Go private.".into());
            return;
        }
        if on == self.state.aside.is_some() {
            return;
        }
        if on && self.audio.is_none() {
            self.request_error = Some("The audio engine is not running.".into());
            return;
        }
        self.privacy_generation += 1;
        if let Some(audio) = &self.audio {
            audio.silence(on, self.privacy_generation);
        }
        self.aside_error = None;
        self.aside_applied = None;
        self.aside_since = Instant::now();
        self.state.aside = on.then_some(Aside::Starting);
    }

    /// A lost device or engine invalidates the proof, not the user's request.
    /// Keep gating, including on a replacement engine, until a new scan confirms it.
    pub(super) fn recheck_aside(&mut self) {
        self.aside_applied = None;
        if self.state.aside == Some(Aside::On) {
            self.state.aside = Some(Aside::Starting);
            self.aside_since = Instant::now();
            self.broadcast(&Event::State(self.state.clone()), |_| true);
        }
    }

    /// Sending the command is not proof that the graph has gone quiet. Wait for the audio
    /// engine to finish the transition, then ask the existing PipeWire reader for a fresh scan.
    pub(super) fn check_aside(&mut self) {
        if self.state.aside.is_none() {
            return;
        }
        let applied = self.state.mic.is_some() && self.audio.as_ref().is_some_and(|audio| {
            let state = audio.snapshot();
            state.privacy_generation == self.privacy_generation && state.failed.is_none()
        });
        if applied && self.aside_applied.is_none() {
            self.aside_applied = Some(Instant::now());
            let _ = self.apps_wanted.send(self.apps_session);
        } else if !applied {
            self.recheck_aside();
        }
        if self.state.aside == Some(Aside::Starting) && self.aside_since.elapsed() > LONGEST && self.aside_error.is_none() {
            self.aside_error = Some("Cannot confirm privacy. Mute in the call app before speaking.".into());
        }
    }

    /// A new list of programs says who still hears the mic itself.
    pub(super) fn follow_aside(&mut self, (_, listeners): &Programs) -> Option<Aside> {
        self.state.aside?;
        let reached: Vec<_> = listeners.iter().filter(|l| l.plain).map(|l| l.name.clone()).collect();
        let next = if reached.is_empty() { Aside::On } else { Aside::Starting };
        if next == Aside::On {
            self.aside_since = Instant::now();
            self.aside_error = None;
        } else if self.aside_since.elapsed() > LONGEST {
            // Do not open the other outputs just because an app picked a plain microphone.
            self.aside_error = Some(format!("{} can still hear the mic. Mute yourself there.", reached.join(" and ")));
        }
        Some(next)
    }

    /// It ends without anybody asking for it, which whoever is in a call has to know.
    pub(super) fn end_aside(&mut self, why: &str) {
        if self.state.aside.is_none() {
            return;
        }
        self.set_aside(false);
        if !self.state.listeners.is_empty() {
            self.call(Do::Tell { title: "Apps hear your mic again".into(), text: why.into() });
        }
    }
}
