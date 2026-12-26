//! Keeps the mic away from every program for a while, so that a sound can be tried during a call.
//!
//! PipeWire can mute each program's recording as well, but WirePlumber remembers that, and a program would then stay
//! silent after a crash of this service. The studio filter and the mixer end with the service.
use super::{Programs, Service, read_apps};
use crate::calls::Do;
use std::{
    thread,
    time::{Duration, Instant},
};
use xdm100_core::ipc::{Aside, Event};

/// WirePlumber moves programs to the filter in well under a second.
const LONGEST: Duration = Duration::from_secs(4);

impl Service {
    pub(super) fn set_aside(&mut self, on: bool) {
        if on == self.state.aside.is_some() {
            return;
        }
        let Some(audio) = &self.audio else {
            if on {
                self.request_error = Some("The audio engine is not running.".into());
            }
            return;
        };
        audio.silence(on);
        self.aside_since = Instant::now();
        self.state.aside = on.then_some(Aside::Starting);
        if on {
            let tx = self.apps_tx.clone();
            let session = self.apps_generation;
            thread::spawn(move || {
                for wait in [100, 200, 300, 600, 1000] {
                    thread::sleep(Duration::from_millis(wait));
                    if tx.send((session, read_apps())).is_err() {
                        break;
                    }
                }
            });
        }
    }

    /// A new list of programs says who still hears the mic itself.
    pub(super) fn follow_aside(&mut self, (_, listeners): &Programs) {
        let Some(now) = self.state.aside else { return };
        let reached: Vec<_> = listeners.iter().filter(|l| l.plain).map(|l| l.name.clone()).collect();
        let next = if reached.is_empty() { Aside::On } else { Aside::Starting };
        if next == Aside::On {
            self.aside_since = Instant::now();
        } else if self.aside_since.elapsed() > LONGEST {
            self.set_aside(false);
            self.request_error = Some(format!("{} could not be kept from hearing you. Mute yourself there.", reached.join(" and ")));
        }
        if self.state.aside.is_some() && next != now {
            self.state.aside = Some(next);
            self.broadcast(&Event::State(self.state.clone()), |_| true);
        }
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
