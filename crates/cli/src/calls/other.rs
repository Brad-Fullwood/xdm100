//! A call that uses another microphone although the XDM-100 is there.
use crate::desktop::Ask;
use std::time::{Duration, Instant};

/// Programs try several microphones while a call starts.
const SETTLED: Duration = Duration::from_secs(10);

#[derive(Default)]
pub struct OtherMic {
    /// Its name, and since when the call uses another than the XDM-100.
    used: Option<(String, Instant)>,
    settled: bool,
}

impl OtherMic {
    /// `mic` is what the call uses now in place of the XDM-100.
    pub fn look(&mut self, mic: Option<&str>, now: Instant) {
        let since = self.used.take().map_or(now, |(_, since)| since);
        self.used = mic.map(|mic| (mic.to_owned(), since));
        self.settled = mic.is_some() && now.saturating_duration_since(since) >= SETTLED;
    }

    /// The microphone, once it is sure that the call stays on it.
    pub fn name(&self) -> Option<String> {
        self.used.as_ref().filter(|_| self.settled).map(|(mic, _)| mic.clone())
    }
}

pub fn notice(app: &str, mic: &str) -> Ask {
    let mic = if mic.is_empty() { "another microphone" } else { mic };
    Ask::Notify {
        title: format!("{app} is using another microphone"),
        text: format!("It hears {mic}, not the XDM-100. Open Calls in the XDM-100 app and press Use the XDM-100."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calls::{Calls, Live, Saved, find::Found};
    use std::sync::mpsc::channel;
    use xdm100_core::{calls::CallSettings, ipc::Event};

    #[test]
    fn another_mic_counts_after_ten_seconds_and_the_right_one_at_once() {
        let (start, mut other) = (Instant::now(), OtherMic::default());
        let mut at = |secs, mic| {
            other.look(mic, start + Duration::from_secs(secs));
            other.name()
        };
        assert_eq!(at(0, Some("Laptop")), None);
        assert_eq!(at(9, Some("Laptop")), None);
        assert_eq!(at(10, Some("Laptop")).as_deref(), Some("Laptop"));
        assert_eq!(at(11, Some("Webcam")).as_deref(), Some("Webcam"), "still not the XDM-100");
        assert_eq!(at(12, None), None);
        assert_eq!(at(13, Some("Laptop")), None, "the wait starts again");
        assert_eq!(at(23, Some("Laptop")).as_deref(), Some("Laptop"));
    }

    #[test]
    fn one_notification_in_each_call_also_after_a_restart() {
        let ((news, _told), (desktop, asked)) = (channel(), channel());
        let mut calls = Calls::new(CallSettings::default(), news, desktop);
        let start = Instant::now();
        let mut call = |saved: Saved, mics: &[(u64, Option<&str>)]| {
            calls.live = Some(Live::new(saved));
            for (secs, mic) in mics {
                calls.live.as_mut().unwrap().found = Some(Found { other_mic: mic.map(Into::into), ..Found::default() });
                calls.warn_of_other_mic(start + Duration::from_secs(*secs));
            }
            let live = calls.live.take().unwrap();
            let Event::Call(Some(shown)) = live.event() else { panic!("no call") };
            let notes: Vec<_> = asked
                .try_iter()
                .map(|ask| match ask {
                    Ask::Notify { title, text } => (title, text),
                    _ => panic!("not a notification"),
                })
                .collect();
            (live.saved, shown.other_mic, notes)
        };
        let teams = || Saved { app: "teams".into(), ..Saved::default() };
        let laptop = Some("Laptop");
        assert!(call(teams(), &[(0, laptop), (9, laptop), (12, None)]).2.is_empty());
        let (saved, shown, notes) = call(teams(), &[(0, laptop), (10, laptop), (11, laptop), (12, None), (13, laptop), (30, laptop)]);
        assert_eq!(shown.as_deref(), laptop);
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].0, "Teams is using another microphone");
        assert!(notes[0].1.contains("Laptop"));
        let saved = serde_json::from_str(&serde_json::to_string(&saved).unwrap()).unwrap();
        let (_, shown, notes) = call(saved, &[(40, laptop), (60, laptop)]);
        assert_eq!((shown.as_deref(), notes.len()), (laptop, 0), "the window still says it");
        assert_eq!(call(teams(), &[(70, laptop), (80, laptop)]).2.len(), 1, "the next call");
    }

    #[test]
    fn a_call_saved_by_an_older_service_goes_on() {
        let saved: Saved = serde_json::from_str(r#"{"app":"teams","started_unix":5,"usual":[-30.0,null],"paused":[]}"#).unwrap();
        assert_eq!((saved.app.as_str(), saved.started_unix, saved.told_other_mic), ("teams", 5, false));
    }
}
