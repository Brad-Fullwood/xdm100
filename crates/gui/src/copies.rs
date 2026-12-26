//! Copies can finish in either order, after navigation, or in another window.
use crate::app::MicApp;
use gpui::Context;
use std::{collections::BTreeMap, path::PathBuf};
use xdm100_core::{ipc::{CopySource, Request, RequestId}, words::TextFormat};

pub(crate) enum Job {
    Saving(RequestId),
    Done(Result<PathBuf, String>),
}

impl Job {
    pub fn saving(&self) -> bool {
        matches!(self, Self::Saving(_))
    }

    pub fn result(&self) -> Option<&Result<PathBuf, String>> {
        match self {
            Self::Saving(_) => None,
            Self::Done(result) => Some(result),
        }
    }
}

type Jobs = BTreeMap<PathBuf, Job>;

#[derive(Default)]
pub(crate) struct Copies {
    pub text: Jobs,
    pub audio: Jobs,
}

impl Copies {
    fn jobs(&mut self, source: &CopySource) -> &mut Jobs {
        match source {
            CopySource::Audio { .. } => &mut self.audio,
            CopySource::Text { .. } => &mut self.text,
        }
    }

    pub fn disconnected(&mut self) {
        for job in self.audio.values_mut().chain(self.text.values_mut()).filter(|job| job.saving()) {
            *job = Job::Done(Err("The service disconnected. Check the copy before sharing it.".into()));
        }
    }

    pub fn retain(&mut self, keep: impl Fn(&PathBuf) -> bool) {
        self.audio.retain(|dir, _| keep(dir));
        self.text.retain(|dir, _| keep(dir));
    }

    pub fn answer(&mut self, id: RequestId, output: Option<PathBuf>, error: Option<String>) {
        for job in self.audio.values_mut().chain(self.text.values_mut()) {
            if matches!(job, Job::Saving(current) if *current == id) {
                *job = Job::Done(match (output, error) {
                    (Some(path), None) => Ok(path),
                    (_, error) => Err(error.unwrap_or_else(|| "No copy was written.".into())),
                });
                break;
            }
        }
    }
}

impl MicApp {
    pub(crate) fn save_copy(&mut self, source: CopySource, cx: &mut Context<Self>) {
        let Some(dir) = self.selected_recording.clone() else { return };
        if self.copies.jobs(&source).get(&dir).is_some_and(Job::saving) {
            return;
        }
        if !self.copy_ready() {
            let why = if self.library_supported() {
                "Wait for the transcript and edits to load before saving a copy."
            } else {
                "Reconnect to the updated service before saving a copy."
            };
            self.copies.jobs(&source).insert(dir, Job::Done(Err(why.into())));
            cx.notify();
            return;
        }
        let extension = match &source {
            CopySource::Audio { format, .. } => format.extension(),
            CopySource::Text { format, .. } => match format {
                TextFormat::Markdown => "md",
                TextFormat::Srt => "srt",
                TextFormat::Plain => "txt",
            },
        };
        let cuts = self.reading.cuts().to_vec();
        self.ask_where(extension, cx, move |app, answer| {
            if app.copies.jobs(&source).get(&dir).is_some_and(Job::saving) {
                return;
            }
            let unchanged = app.copy_ready() && app.selected_recording.as_ref() == Some(&dir)
                && app.reading.cuts() == cuts && app.recording().is_some_and(|entry| match &source {
                    CopySource::Audio { file, .. } => &entry.mix_file == file,
                    CopySource::Text { dir, .. } => &entry.dir == dir,
                });
            match answer {
                Ok(output) if unchanged => {
                    let id = app.edits.next_id();
                    app.copies.jobs(&source).insert(dir, Job::Saving(id));
                    app.send(Request::SaveCopy { id, source, output, cuts });
                }
                _ => {
                    let why = answer.err().unwrap_or_else(|| "The recording or its edits changed. Choose Save again.".into());
                    app.copies.jobs(&source).insert(dir, Job::Done(Err(why)));
                }
            }
        });
    }
}
