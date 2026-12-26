//! Trying things out during a call without the call hearing it.
use crate::{
    app::{Confirm, MicApp},
    controls::{Look, blocked, button, tip},
    theme, tune_view,
};
use gpui::{Context, Div, Stateful, prelude::*};
use xdm100_core::ipc::{Aside, Hears, Request};

impl MicApp {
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
        self.state.aside == Some(Aside::On)
    }

    /// What was asked for goes on as soon as nobody hears it any more.
    pub(crate) fn follow_aside(&mut self, cx: &mut Context<Self>) {
        if !self.private() {
            return;
        }
        match self.confirm {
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
    let label = if starting { "One moment" } else { label };
    button(id, glyph, label, look, cx, move |app, _, cx| {
        if !starting {
            app.send(Request::Aside(true));
        }
        cx.notify();
    })
    .tooltip(tip(format!("{} will hear nothing, and this app still hears you. You switch it back when you are done.", app.listening().join(" and "))))
}

/// The way into private and out of it again, in one place and at one width, so that nothing beside it moves.
pub fn either(id: &'static str, small: bool, app: &MicApp, cx: &mut Context<MicApp>) -> Option<Stateful<Div>> {
    let wide = if small { 92.0 } else { 118.0 };
    if app.private() {
        return Some(
            button(format!("{id}-resume"), (!small).then_some("mic"), "Resume", Look::Lit(theme::cream()), cx, |app, _, _| app.send(Request::Aside(false)))
                // GPUI keeps the open tooltip by element id across frames.
                .debug_selector(move || id.into())
                .w(gpui::px(wide))
                .tooltip(tip("You are private: no app hears you. Press to let them hear you again.")),
        );
    }
    if app.hearing().is_empty() {
        return None;
    }
    // It keeps its place while muted, so that nothing beside it moves.
    Some(if app.muted() {
        blocked(id, "Go private", "You are muted, so nobody hears you already").justify_center().w(gpui::px(wide))
    } else {
        keep_out_as(id, (!small).then_some("unlink"), "Go private", Look::Quiet, app, cx).w(gpui::px(wide))
    })
}
