//! Trying things out during a call without the call hearing it.
use crate::{
    app::{Confirm, MicApp},
    controls::{Look, button, icon, tip, title},
    theme, tune_view,
};
use gpui::{Context, Div, Stateful, div, prelude::*};
use xdm100_core::ipc::{Aside, Hears, Request};

impl MicApp {
    /// Programs that would hear the mic, also while they are kept away from it.
    pub(crate) fn listening(&self) -> Vec<&str> {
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
            button(id, (!small).then_some("mic"), "Resume", Look::Lit(theme::cream()), cx, |app, _, _| app.send(Request::Aside(false)))
                .w(gpui::px(wide))
                .tooltip(tip("You are private: no app hears you. Press to let them hear you again.")),
        );
    }
    (!app.hearing().is_empty()).then(|| keep_out_as(id, (!small).then_some("unlink"), "Go private", Look::Quiet, app, cx).w(gpui::px(wide)))
}

/// On every page, as whoever forgets it talks to a call that hears nothing.
pub fn bar(app: &MicApp, small: bool, cx: &mut Context<MicApp>) -> Option<Div> {
    if !app.private() {
        return None;
    }
    let names = app.listening();
    let who = match names.as_slice() {
        [] => "Private: no app hears you".to_owned(),
        [one] => format!("Private: {one} hears nothing"),
        more => format!("Private: {} hear nothing", more.join(" and ")),
    };
    Some(
        div()
            .debug_selector(|| "private".into())
            .flex_none()
            .flex()
            .items_center()
            .gap_3()
            .px_4()
            .py_2()
            .rounded_md()
            .bg(theme::cream())
            .text_color(theme::ink())
            .child(icon("unlink", 20., theme::ink()))
            .child(title(who, if small { 18. } else { 20. }).flex_none())
            .child(div().flex_1().min_w_0().when(!small, |s| s.child("Only this app hears you, so you can try things out during a call.")))
            .child(button("aside-end", Some("mic"), if small { "End" } else { "Let them hear me again" }, Look::Ink, cx, |app, _, _| app.send(Request::Aside(false)))),
    )
}
