//! Send to device: offer local files to a nearby or paired Cross Explore
//! device; they arrive once it accepts. A port of SendToDialog.svelte.

use crate::backend::{self, error_text};
use crate::format::uri_name;
use crate::icons::icon;
use crate::state::{toast, toast_error, AppState};
use crate::theme::Theme;
use crate::ui::modal::modal_frame;
use crate::ui::{button, ButtonKind};
use crate::views::sharing::{close_dialog_of, dialog_focus, nearby_peers, open_on_top, peer_service};
use crate::views::sidebar::device_icon;
use gpui::{div, prelude::*, px, App, Context, FocusHandle, Subscription, Window};

pub struct SendToDialog {
    uris: Vec<String>,
    /// The peer URI being sent to.
    busy: Option<String>,
    focus: FocusHandle,
    focused: bool,
    _sub: Subscription,
}

impl SendToDialog {
    fn what(&self) -> String {
        if self.uris.len() == 1 {
            format!("“{}”", uri_name(&self.uris[0]))
        } else {
            format!("{} items", self.uris.len())
        }
    }

    fn send(&mut self, device: String, name: String, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        self.busy = Some(device.clone());
        cx.notify();
        let uris = self.uris.clone();
        let what = self.what();
        let fut = backend::run(cx, move |e| async move { e.peer_send(&device, &uris).await });
        let me = cx.entity_id();
        cx.spawn(async move |this, cx| {
            let r = fut.await;
            let _ = this.update(cx, |d, cx| match r {
                Ok(_) => {
                    toast(cx, format!("Offered {what} to {name}"));
                    close_dialog_of(cx, me);
                }
                Err(e) => {
                    toast_error(cx, error_text(&e));
                    d.busy = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

impl Render for SendToDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        dialog_focus(&self.focus, &mut self.focused, None, window, cx);
        let t = *Theme::get(cx);
        let targets = nearby_peers(cx);
        let mut list = div().flex().flex_col().gap(px(6.));
        if targets.is_empty() {
            list = list.child(div().text_size(px(12.)).text_color(t.text3).child(
                "No devices running Cross Explore were found. Turn on sharing on your other device (Settings → Sharing & devices) and pair it.",
            ));
        }
        for (i, d) in targets.iter().enumerate() {
            let Some(svc) = peer_service(d) else { continue };
            let uri = svc.uri.clone();
            let offline = d.tailnet.as_ref().is_some_and(|x| !x.online);
            let disabled = self.busy.is_some() || offline;
            let label = if self.busy.as_deref() == Some(uri.as_str()) {
                "Sending…"
            } else if d.tailnet.is_some() {
                "tailnet"
            } else {
                "nearby"
            };
            let name = d.name.clone();
            list = list.child(
                div()
                    .id(("send-dev", i))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .h(px(48.))
                    .px(px(12.))
                    .rounded(px(8.))
                    .bg(t.layer2)
                    .border_1()
                    .border_color(t.stroke_strong)
                    .when(disabled, |d| d.opacity(0.5))
                    .when(!disabled, |d| d.cursor_pointer().hover(move |s| s.border_color(t.accent)))
                    .child(icon(device_icon(d.kind), px(22.), t.accent))
                    .child(div().flex_1().font_weight(gpui::FontWeight::MEDIUM).truncate().child(d.name.clone()))
                    .child(div().text_size(px(12.)).text_color(t.text3).child(label))
                    .when(!disabled, |el| el.on_click(cx.listener(move |this, _, _, cx| this.send(uri.clone(), name.clone(), cx)))),
            );
        }
        let body = div()
            .flex()
            .flex_col()
            .child(div().mb(px(12.)).child(format!("{} will be offered to the device. It arrives once they accept.", self.what())))
            .child(list);
        let footer = div()
            .flex()
            .gap(px(8.))
            .child(button("send-pair", "Pair a device…", ButtonKind::Secondary, cx).on_click(|_, w, cx| open_on_top(cx, |cx| crate::dialogs::pair::show(None, w, cx))))
            .child(button("send-cancel", "Cancel", ButtonKind::Secondary, cx).on_click(cx.listener(|_, _, _, cx| {
                let me = cx.entity_id();
                close_dialog_of(cx, me);
            })))
            .into_any_element();
        modal_frame("Send to device", 440., &self.focus, body, Some(footer), cx)
    }
}

/// Offer `uris` (local files) to a device the user picks.
pub fn show(uris: Vec<String>, _: &mut Window, cx: &mut App) {
    if uris.is_empty() {
        return;
    }
    let view = cx.new(|cx| {
        let devices = AppState::get(cx).devices.clone();
        let sub = cx.observe(&devices, |_, _, cx| cx.notify());
        SendToDialog { uris, busy: None, focus: cx.focus_handle(), focused: false, _sub: sub }
    });
    crate::state::open_dialog(cx, view.into());
}
