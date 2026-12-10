//! "Sign in to “host”": user name and password for a server that asked for
//! them. A port of SignInDialog.svelte.

use super::connect::{close_if_current, keychain_name, try_connect};
use crate::state::{self, close_dialog};
use crate::theme::Theme;
use crate::ui::modal::{labeled, modal_frame, ModalConfirm};
use crate::ui::text_input::{field, TextInput, TextInputEvent};
use crate::ui::{button, checkbox, ButtonKind};
use cx_core::{Credentials, Secret};
use gpui::{div, prelude::*, px, App, Context, Entity, FocusHandle, Subscription, Window};
use std::rc::Rc;

pub struct SignInDialog {
    uri: String,
    host: String,
    user: Entity<TextInput>,
    password: Entity<TextInput>,
    remember: bool,
    busy: bool,
    error: Option<String>,
    on_done: Option<Rc<dyn Fn(&mut App)>>,
    focus: FocusHandle,
    focused: bool,
    /// Tab was pressed in the user (true) or password (false) field.
    tab_from: Option<bool>,
    _subs: Vec<Subscription>,
}

impl SignInDialog {
    fn submit(&mut self, cx: &mut Context<Self>) {
        let user = self.user.read(cx).text();
        if self.busy || user.is_empty() {
            return;
        }
        self.busy = true;
        self.error = None;
        cx.notify();
        let password = self.password.read(cx).text();
        let secret = if password.is_empty() { Secret::None } else { Secret::Password { password } };
        let creds = Credentials { user, secret };
        let (uri, remember) = (self.uri.clone(), self.remember);
        cx.spawn(async move |this, cx| {
            let r = try_connect(uri, Some(creds), remember, cx).await;
            let _ = this.update(cx, |d, cx| {
                d.busy = false;
                d.focused = false;
                match r {
                    Ok(()) => {
                        let me = cx.entity_id();
                        let done = d.on_done.clone();
                        if close_if_current(me, cx) {
                            if let Some(f) = done {
                                f(cx);
                            }
                        }
                    }
                    Err(e) => {
                        d.error = Some(e.error);
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }
}

impl Render for SignInDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(from_user) = self.tab_from.take() {
            let next = if from_user { self.password.clone() } else { self.user.clone() };
            next.update(cx, |i, cx| {
                i.select_all_text(cx);
                i.focus(window, cx)
            });
        }
        if (!self.focused || !self.focus.contains_focused(window, cx)) && state::ui(cx).menu.is_none() {
            let first = !self.focused;
            self.focused = true;
            if !self.user.read(cx).is_focused(window) && !self.password.read(cx).is_focused(window) {
                // Straight to the password when the user name is known.
                let target = if first && !self.user.read(cx).text().is_empty() { self.password.clone() } else { self.user.clone() };
                target.update(cx, |i, cx| i.focus(window, cx));
            }
        }
        let t = *Theme::get(cx);
        let body = div()
            .flex()
            .flex_col()
            .child(div().mb(px(12.)).child("Enter your name and password for this server."))
            .child(labeled("User", field(&self.user, window, cx), cx))
            .child(labeled("Password", field(&self.password, window, cx), cx))
            .child(div().mb(px(8.)).child(checkbox("remember", self.remember, format!("Remember in the {}", keychain_name()), cx, cx.listener(|d, _, _, cx| {
                d.remember = !d.remember;
                cx.notify();
            }))))
            .when_some(self.error.clone(), |d, e| d.child(div().text_color(t.danger).child(e)));
        let disabled = self.busy || self.user.read(cx).text().is_empty();
        let footer = div()
            .flex()
            .gap(px(8.))
            .child(button("cancel", "Cancel", ButtonKind::Secondary, cx).on_click(|_, _, cx| close_dialog(cx)))
            .child(
                button("signin", if self.busy { "Signing in…" } else { "Sign in" }, ButtonKind::Primary, cx)
                    .when(disabled, |b| b.opacity(0.5))
                    .on_click(cx.listener(|d, _, _, cx| d.submit(cx))),
            )
            .into_any_element();
        modal_frame(format!("Sign in to “{}”", self.host), 440., &self.focus, body, Some(footer), cx)
            .on_action(cx.listener(|d, _: &ModalConfirm, _, cx| d.submit(cx)))
    }
}

/// Ask for a user name and password for `uri`; `on_done` runs once the
/// server accepted them (the credentials are remembered by the engine).
pub fn ask(uri: String, user: Option<String>, reason: String, on_done: Option<Rc<dyn Fn(&mut App)>>, cx: &mut App) {
    let host = {
        let rest = uri.split_once("://").map(|(_, r)| r).unwrap_or(&uri);
        let rest = rest.split('/').next().unwrap_or(rest);
        rest.rsplit_once('@').map(|(_, h)| h).unwrap_or(rest).to_string()
    };
    let view = cx.new(|cx| {
        let mk = |cx: &mut Context<SignInDialog>, text: String, masked: bool| {
            cx.new(|cx| {
                let mut i = TextInput::new(cx).with_text(text);
                i.tab_completes = true;
                if masked {
                    i = i.masked();
                }
                i
            })
        };
        let user_i = mk(cx, user.unwrap_or_default(), false);
        let pass_i = mk(cx, String::new(), true);
        let subs = [(user_i.clone(), true), (pass_i.clone(), false)]
            .into_iter()
            .map(|(input, is_user)| {
                cx.subscribe(&input, move |d: &mut SignInDialog, _, e: &TextInputEvent, cx| match e {
                    TextInputEvent::Submit => d.submit(cx),
                    TextInputEvent::Cancel => close_dialog(cx),
                    TextInputEvent::Complete => {
                        d.tab_from = Some(is_user);
                        cx.notify();
                    }
                    _ => cx.notify(),
                })
            })
            .collect();
        SignInDialog {
            uri,
            host,
            user: user_i,
            password: pass_i,
            remember: true,
            busy: false,
            error: (!reason.is_empty() && reason != "Sign in required").then_some(reason),
            on_done,
            focus: cx.focus_handle(),
            focused: false,
            tab_from: None,
            _subs: subs,
        }
    });
    state::open_dialog(cx, view.into());
}

/// "Sign in as another user…" (sidebar, command): like the web UI, this
/// opens Connect for the same machine with the user field focused.
pub fn show(uri: String, user: Option<String>, _: &mut Window, cx: &mut App) {
    match user {
        Some(u) => ask(uri, Some(u), String::new(), None, cx),
        None => super::connect::sign_in_as_another(&uri, cx),
    }
}
