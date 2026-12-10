//! Another device wants to send files: accept (into Downloads, or a folder
//! the user picks) or decline. Opened from an engine event, so without a
//! window. A port of OfferDialog.svelte.

use crate::backend::{self, error_text};
use crate::format::{format_size, uri_to_path};
use crate::state::{toast, toast_error, AppState};
use crate::theme::Theme;
use crate::ui::modal::{modal_frame, ModalConfirm};
use crate::ui::{button, ButtonKind};
use crate::views::sharing::{close_dialog_of, dialog_focus, path_to_file_uri};
use crate::workspace::ws;
use cx_engine::events::IncomingOffer;
use gpui::{div, prelude::*, px, App, Context, FocusHandle, PathPromptOptions, Window};

pub struct OfferDialog {
    offer: IncomingOffer,
    /// Where accepted files go (a `file://` URI); empty = the engine's default.
    dest: String,
    busy: bool,
    focus: FocusHandle,
    focused: bool,
}

impl OfferDialog {
    fn respond(&mut self, accept: bool, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        cx.notify();
        let id = self.offer.id.clone();
        let from = self.offer.from.name.clone();
        let dest = (accept && !self.dest.is_empty()).then(|| self.dest.clone());
        let fut = backend::run(cx, move |e| async move { e.peer_respond(&id, accept, dest.as_deref()).await });
        let me = cx.entity_id();
        let offer_id = self.offer.id.clone();
        cx.spawn(async move |this, cx| {
            let r = fut.await;
            let _ = this.update(cx, |d, cx| match r {
                Ok(()) => {
                    let devices = AppState::get(cx).devices.clone();
                    devices.update(cx, |dv, cx| {
                        dv.offers.retain(|o| o.id != offer_id);
                        cx.notify();
                    });
                    if accept {
                        toast(cx, format!("Receiving from {from}…"));
                    }
                    close_dialog_of(cx, me);
                }
                Err(e) => {
                    toast_error(cx, error_text(&e));
                    d.busy = false;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn choose_dest(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some("Save here".into()) });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                if let Some(p) = paths.into_iter().next() {
                    let _ = this.update(cx, |d, cx| {
                        d.dest = path_to_file_uri(&p);
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }
}

impl Render for OfferDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        dialog_focus(&self.focus, &mut self.focused, None, window, cx);
        let t = *Theme::get(cx);
        let n = self.offer.files.len();
        let title = format!("{} wants to send you {}", self.offer.from.name, if n == 1 { "a file".to_string() } else { format!("{n} files") });
        let mut files = div().flex().flex_col().gap(px(2.)).mb(px(10.));
        for f in self.offer.files.iter().take(8) {
            files = files.child(
                div()
                    .flex()
                    .justify_between()
                    .gap(px(12.))
                    .text_size(px(12.5))
                    .child(div().min_w_0().truncate().child(f.name.clone()))
                    .child(div().flex_none().text_color(t.text3).child(format_size(f.size))),
            );
        }
        if n > 8 {
            files = files.child(div().text_size(px(12.)).text_color(t.text3).child(format!("and {} more", n - 8)));
        }
        let where_ = if self.dest.is_empty() { "Downloads".to_string() } else { uri_to_path(&self.dest) };
        let body = div().flex().flex_col().child(files).child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.))
                .text_size(px(12.))
                .text_color(t.text3)
                .child(format!("Total {} · saved to {where_}", format_size(self.offer.total)))
                .child(
                    div()
                        .id("offer-dest")
                        .px(px(6.))
                        .rounded(px(4.))
                        .text_color(t.accent)
                        .cursor_pointer()
                        .hover(move |s| s.bg(t.hover))
                        .child("Change…")
                        .on_click(cx.listener(|d, _, _, cx| d.choose_dest(cx))),
                ),
        );
        let footer = div()
            .flex()
            .gap(px(8.))
            .child(button("offer-decline", "Decline", ButtonKind::Secondary, cx).on_click(cx.listener(|d, _, _, cx| d.respond(false, cx))))
            .child(
                button("offer-accept", "Accept", ButtonKind::Primary, cx)
                    .when(self.busy, |b| b.opacity(0.5))
                    .on_click(cx.listener(|d, _, _, cx| d.respond(true, cx))),
            )
            .into_any_element();
        modal_frame(title, 440., &self.focus, body, Some(footer), cx).on_action(cx.listener(|d, _: &ModalConfirm, _, cx| d.respond(true, cx)))
    }
}

/// The default destination: Downloads, else home.
fn default_dest(cx: &App) -> String {
    let w = ws(cx);
    let w = w.read(cx);
    w.places
        .as_ref()
        .map(|p| p.favorites.iter().find(|f| f.icon == "downloads").map(|f| f.uri.clone()).unwrap_or_else(|| p.home.uri.clone()))
        .unwrap_or_default()
}

/// Ask whether to accept files another device offers.
pub fn show(offer: IncomingOffer, cx: &mut App) {
    let dest = default_dest(cx);
    let view = cx.new(|cx| OfferDialog { offer, dest, busy: false, focus: cx.focus_handle(), focused: false });
    crate::state::open_dialog(cx, view.into());
}
