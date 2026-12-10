//! "Trust this server?": shows an unknown (or changed) SSH host key or FTPS
//! certificate fingerprint for review. A port of HostKeyDialog.svelte; the
//! caller trusts the key (engine `trust_host_key`) when the answer is yes.

use crate::state::{close_dialog, AppState};
use crate::theme::Theme;
use crate::ui::modal::{modal_frame, ModalConfirm};
use crate::ui::{button, ButtonKind};
use futures::channel::oneshot;
use gpui::{div, prelude::*, px, AnyView, App, Context, FocusHandle, Window};

#[derive(Clone, Debug)]
pub struct HostKey {
    pub uri: String,
    pub host: String,
    pub key_type: String,
    pub fingerprint: String,
    pub changed: bool,
}

impl HostKey {
    /// The key a `HostKeyUnknown` error carries.
    pub fn from_error(e: &cx_core::CxError) -> Option<HostKey> {
        match e {
            cx_core::CxError::HostKeyUnknown { uri, host, key_type, fingerprint, changed } => {
                Some(HostKey { uri: uri.clone(), host: host.clone(), key_type: key_type.clone(), fingerprint: fingerprint.clone(), changed: *changed })
            }
            _ => None,
        }
    }
}

pub struct HostKeyDialog {
    key: HostKey,
    answer: Option<oneshot::Sender<bool>>,
    focus: FocusHandle,
    focused: bool,
}

impl HostKeyDialog {
    fn answer(&mut self, yes: bool, cx: &mut Context<Self>) {
        if let Some(tx) = self.answer.take() {
            let _ = tx.send(yes);
        }
        close_dialog(cx);
    }
}

impl Render for HostKeyDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.focused {
            self.focused = true;
            window.focus(&self.focus, cx);
        }
        let t = *Theme::get(cx);
        let k = &self.key;
        let title = if k.changed { format!("Warning: {} has a different identity", k.host) } else { format!("Trust {}?", k.host) };
        let body = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(if k.changed {
                div().text_color(t.danger).child(
                    "The server's key has changed since you last connected. This can mean someone is intercepting the connection — or that the server was reinstalled. Only continue if you know why.",
                )
            } else {
                div().child("This is the first time you connect to this server. Check that the fingerprint below matches the one your server reports (for example with ssh-keygen -lf).")
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .p(px(12.))
                    .rounded(px(6.))
                    .bg(t.layer2)
                    .border_1()
                    .border_color(t.stroke)
                    .child(div().text_color(t.text3).child(k.key_type.clone()))
                    .child(div().font_family(crate::theme::mono_font()).text_size(px(12.)).child(k.fingerprint.clone())),
            );
        let changed = k.changed;
        let footer = div()
            .flex()
            .gap(px(8.))
            .child(button("cancel", "Cancel", ButtonKind::Secondary, cx).on_click(cx.listener(|d, _, _, cx| d.answer(false, cx))))
            .child(
                button("trust", if changed { "Trust new key" } else { "Trust and connect" }, if changed { ButtonKind::Danger } else { ButtonKind::Primary }, cx)
                    .on_click(cx.listener(|d, _, _, cx| d.answer(true, cx))),
            )
            .into_any_element();
        modal_frame(title, 500., &self.focus, body, Some(footer), cx).on_action(cx.listener(|d, _: &ModalConfirm, _, cx| d.answer(true, cx)))
    }
}

/// Show a dialog above the one that's open (which comes back when it closes),
/// for prompts that interrupt another dialog's work (Connect → host key).
pub fn open_on_top(cx: &mut App, view: AnyView) {
    let ui = AppState::get(cx).ui.clone();
    ui.update(cx, |u, cx| {
        if let Some(cur) = u.dialog.take() {
            u.dialog_queue.insert(0, cur);
        }
        u.dialog = Some(view);
        u.menu = None;
        cx.notify();
    });
}

/// Ask whether to trust `key`. Resolves to false when cancelled or dismissed.
pub fn ask(cx: &mut App, key: HostKey) -> impl std::future::Future<Output = bool> + 'static {
    let (tx, rx) = oneshot::channel();
    let view = cx.new(|cx| HostKeyDialog { key, answer: Some(tx), focus: cx.focus_handle(), focused: false });
    open_on_top(cx, view.into());
    async move { rx.await.unwrap_or(false) }
}
