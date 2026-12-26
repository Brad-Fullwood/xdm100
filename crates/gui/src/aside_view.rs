//! Trying things out during a call without the call hearing it.
use crate::{
    app::{Confirm, MicApp},
    controls::{Look, blocked, button, tip},
    theme, tune_view,
};
use gpui::{Context, Div, Stateful, prelude::*};
use xdm100_core::ipc::{Aside, Hears, ListenerStatus, Request};

impl MicApp {
    pub(crate) fn listener_warning(&self) -> Option<&'static str> {
        match self.state.listener_status {
            ListenerStatus::Checking => Some("Checking who can hear you"),
            ListenerStatus::Unavailable => Some("Can’t check who can hear you"),
            ListenerStatus::Ready => None,
        }
    }

    pub(crate) fn safe_to_practise(&self) -> bool {
        self.connected && self.listener_warning().is_none() && !self.other_mic_in_use()
            && (self.private() || (self.state.aside.is_none() && self.hearing().is_empty()))
    }

    /// Privacy changes the XDM-100 and its mixes. Another microphone stays live.
    pub(crate) fn other_mic_in_use(&self) -> bool {
        self.call_elsewhere() || self.state.listeners.iter().any(|l| matches!(l.hears, Hears::Other(_)))
    }

    /// Programs that would hear the mic, also while they are kept away from it.
    pub(crate) fn listening(&self) -> Vec<&str> {
        if self.state.listeners.is_empty() && !self.call_elsewhere() && let Some(call) = &self.call {
            return vec![call.app.as_str()];
        }
        let ours = self.state.listeners.iter().filter(|l| !matches!(l.hears, Hears::Other(_)));
        let mut names: Vec<&str> = ours.map(|l| l.name.as_str()).collect();
        names.sort_unstable();
        names.dedup();
        names
    }

    pub(crate) fn private(&self) -> bool {
        self.state.aside == Some(Aside::On) && self.listener_warning().is_none() && !self.state.listeners.iter().any(|l| l.plain)
    }

    /// What was asked for goes on as soon as nobody hears it any more.
    pub(crate) fn follow_aside(&mut self, cx: &mut Context<Self>) {
        if self.confirm != self.awaiting_private || self.other_mic_in_use() || self.muted() || self.state.mic.is_none() {
            self.awaiting_private = None;
            return;
        }
        if !self.private() || !self.safe_to_practise() {
            return;
        }
        match self.awaiting_private.take() {
            Some(Confirm::TuneInCall) => tune_view::begin(self),
            Some(Confirm::TakeInCall) => self.begin_take(cx),
            _ => {}
        }
    }
}

/// Keeps the programs away. `label` says what else follows.
pub fn keep_out(id: &'static str, label: &'static str, look: Look, app: &MicApp, cx: &mut Context<MicApp>) -> Stateful<Div> {
    keep_out_as(id, Some("unlink"), label, look, app, cx)
}

fn keep_out_as(id: &'static str, glyph: Option<&'static str>, label: &'static str, look: Look, app: &MicApp, cx: &mut Context<MicApp>) -> Stateful<Div> {
    let starting = app.state.aside == Some(Aside::Starting);
    let label = if starting { "Cancel" } else { label };
    let names = app.listening().join(" and ");
    let tip_text = if starting {
        "Cancel the privacy check and let apps hear the mic again.".to_owned()
    } else if names.is_empty() {
        "Keep the XDM-100 private while you try your sound.".to_owned()
    } else {
        format!("{names} will hear nothing from the XDM-100. You switch it back when you are done.")
    };
    button(id, glyph, label, look, cx, move |app, _, cx| {
        if starting {
            app.confirm = None;
        }
        app.awaiting_private = app.confirm.clone().filter(|pending| matches!(pending, Confirm::TakeInCall | Confirm::TuneInCall));
        app.send(Request::Aside(!starting));
        cx.notify();
    })
    .tooltip(tip(tip_text))
}

/// The way into private and out of it again, in one place and at one width, so that nothing beside it moves.
pub fn either(id: &'static str, small: bool, app: &MicApp, cx: &mut Context<MicApp>) -> Option<Stateful<Div>> {
    let wide = if small { 92.0 } else { 118.0 };
    if app.state.aside == Some(Aside::On) {
        return Some(
            button(format!("{id}-resume"), (!small).then_some("mic"), "Resume", Look::Lit(theme::cream()), cx, |app, _, _| app.send(Request::Aside(false)))
                // GPUI keeps the open tooltip by element id across frames.
                .debug_selector(move || id.into())
                .w(gpui::px(wide))
                .tooltip(tip("Let apps hear the XDM-100 again. This does not control other microphones.")),
        );
    }
    if app.hearing().is_empty() && app.state.aside.is_none() && app.listener_warning().is_none() {
        return None;
    }
    // It keeps its place while muted, so that nothing beside it moves.
    Some(if app.muted() {
        blocked(id, "Go private", "The XDM-100 is already muted.").justify_center().w(gpui::px(wide))
    } else {
        keep_out_as(id, (!small).then_some("unlink"), "Go private", Look::Quiet, app, cx).w(gpui::px(wide))
    })
}
