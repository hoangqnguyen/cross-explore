//! Pair a device: type the 6-digit code another device shows, or show this
//! device's code. A port of PairDialog.svelte.

use crate::backend::{self, error_text};
use crate::state::{toast, AppState};
use crate::theme::Theme;
use crate::ui::modal::{labeled, modal_frame, ModalConfirm};
use crate::ui::text_input::{field, TextInput, TextInputEvent};
use crate::ui::{button, ButtonKind};
use crate::views::sharing::{chip, close_dialog_of, dialog_focus, nearby_peers, pair_address, peer, refresh_extras, set_peer};
use gpui::{div, prelude::*, px, App, Context, Entity, FocusHandle, SharedString, Subscription, Window};

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Enter,
    Show,
}

pub struct PairDialog {
    mode: Mode,
    address: Entity<TextInput>,
    code: Entity<TextInput>,
    my_code: Option<String>,
    busy: bool,
    error: Option<String>,
    prefilled: bool,
    focus: FocusHandle,
    focused: bool,
    _subs: Vec<Subscription>,
}

fn digits(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace()).collect()
}

impl PairDialog {
    fn can_pair(&self, cx: &App) -> bool {
        !self.busy && !self.address.read(cx).text().trim().is_empty() && digits(&self.code.read(cx).text()).chars().count() >= 6
    }

    fn pair(&mut self, cx: &mut Context<Self>) {
        if self.mode != Mode::Enter || !self.can_pair(cx) {
            return;
        }
        self.busy = true;
        self.error = None;
        cx.notify();
        let address = self.address.read(cx).text().trim().to_string();
        let code = digits(&self.code.read(cx).text());
        let fut = backend::run(cx, move |e| async move {
            let d = e.peer_pair(&address, &code).await?;
            let s = e.peer_status().await?;
            Ok::<_, cx_core::CxError>((d, s))
        });
        let me = cx.entity_id();
        cx.spawn(async move |this, cx| {
            let r = fut.await;
            let _ = this.update(cx, |d, cx| match r {
                Ok((paired, status)) => {
                    set_peer(cx, status);
                    refresh_extras(cx);
                    toast(cx, format!("Paired with {}", paired.name));
                    close_dialog_of(cx, me);
                }
                Err(e) => {
                    d.error = Some(error_text(&e));
                    d.busy = false;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn show_code(&mut self, cx: &mut Context<Self>) {
        self.mode = Mode::Show;
        cx.notify();
        let fut = backend::run(cx, |e| async move { e.peer_pair_code().await });
        cx.spawn(async move |this, cx| {
            let r = fut.await;
            let _ = this.update(cx, |d, cx| {
                match r {
                    Ok(c) => d.my_code = Some(c),
                    Err(e) => d.error = Some(error_text(&e)),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for PairDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let first = if self.prefilled { self.code.clone() } else { self.address.clone() };
        dialog_focus(&self.focus, &mut self.focused, Some(&first), window, cx);
        let t = *Theme::get(cx);
        let mode = self.mode;

        let tab = |id: &'static str, label: &'static str, on: bool| {
            div()
                .id(id)
                .flex()
                .flex_1()
                .items_center()
                .justify_center()
                .h(px(28.))
                .rounded(px(6.))
                .cursor_pointer()
                .when(on, |d| d.bg(t.layer2).shadow_sm())
                .child(label)
        };
        let tabs = div()
            .flex()
            .gap(px(4.))
            .p(px(3.))
            .mb(px(14.))
            .rounded(px(8.))
            .bg(t.hover)
            .child(tab("pair-enter", "Enter a code", mode == Mode::Enter).on_click(cx.listener(|d, _, _, cx| {
                d.mode = Mode::Enter;
                cx.notify();
            })))
            .child(tab("pair-show", "Show my code", mode == Mode::Show).on_click(cx.listener(|d, _, _, cx| d.show_code(cx))));

        let mut body = div().flex().flex_col().child(tabs);
        if mode == Mode::Enter {
            let peers = nearby_peers(cx);
            body = body
                .child(div().mb(px(12.)).child("On the other device, open Settings → Sharing & devices → Show pairing code."))
                .child(labeled(
                    "Device",
                    div().flex().flex_col().gap(px(6.)).child(field(&self.address, window, cx)).when(!peers.is_empty(), |d| {
                        let mut row = div().flex().flex_wrap().gap(px(6.));
                        for (i, p) in peers.iter().enumerate() {
                            let addr = pair_address(p);
                            let input = self.address.clone();
                            row = row.child(
                                chip(("pair-peer", i), cx)
                                    .on_click(move |_, _, cx| input.update(cx, |i, cx| i.set_text_and_emit(addr.clone(), cx)))
                                    .child(icon_for(p, cx))
                                    .child(p.name.clone()),
                            );
                        }
                        d.child(row)
                    }),
                    cx,
                ))
                .child(labeled("Pairing code", field(&self.code, window, cx), cx))
                .when_some(self.error.clone(), |d, e| d.child(div().text_color(t.danger).text_size(px(12.5)).child(e)));
        } else {
            let off = peer(cx).is_some_and(|p| !p.enabled);
            body = body
                .child(div().child("Enter this code on your other device. It's valid for 2 minutes."))
                .child(
                    div()
                        .p(px(16.))
                        .text_center()
                        .text_size(px(40.))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(SharedString::from(self.my_code.clone().unwrap_or_else(|| "…".into()))),
                )
                .when(off, |d| {
                    d.child(div().text_color(t.danger).child("Sharing is off on this device — turn it on in Settings so the other device can reach it."))
                })
                .when_some(self.error.clone(), |d, e| d.child(div().text_color(t.danger).text_size(px(12.5)).child(e)));
        }

        let can = self.can_pair(cx);
        let footer = div()
            .flex()
            .gap(px(8.))
            .child(button("pair-cancel", if mode == Mode::Show { "Done" } else { "Cancel" }, ButtonKind::Secondary, cx).on_click(cx.listener(|_, _, _, cx| {
                let me = cx.entity_id();
                close_dialog_of(cx, me);
            })))
            .when(mode == Mode::Enter, |d| {
                d.child(
                    button("pair-ok", if self.busy { "Pairing…" } else { "Pair" }, ButtonKind::Primary, cx)
                        .when(!can, |b| b.opacity(0.5))
                        .on_click(cx.listener(|d, _, _, cx| d.pair(cx))),
                )
            })
            .into_any_element();
        modal_frame("Pair a device", 440., &self.focus, body, Some(footer), cx).on_action(cx.listener(|d, _: &ModalConfirm, _, cx| d.pair(cx)))
    }
}

fn icon_for(d: &cx_discovery::Device, cx: &App) -> impl IntoElement {
    let t = Theme::get(cx);
    crate::icons::icon(crate::views::sidebar::device_icon(d.kind), px(14.), t.accent)
}

/// Open the pair dialog; `device` pre-fills the address (a nearby device's name or IP).
pub fn show(device: Option<String>, _: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| {
        let prefilled = device.as_deref().is_some_and(|d| !d.trim().is_empty());
        let address = cx.new(|cx| TextInput::new(cx).with_placeholder("Name, IP or host.tailnet.ts.net").with_text(device.clone().unwrap_or_default()));
        let code = cx.new(|cx| TextInput::new(cx).with_placeholder("123 456"));
        let devices = AppState::get(cx).devices.clone();
        let on_input = |d: &mut PairDialog, _: Entity<TextInput>, e: &TextInputEvent, cx: &mut Context<PairDialog>| match e {
            TextInputEvent::Submit => d.pair(cx),
            TextInputEvent::Cancel => {
                let me = cx.entity_id();
                close_dialog_of(cx, me);
            }
            _ => cx.notify(),
        };
        let subs = vec![cx.subscribe(&address, on_input), cx.subscribe(&code, on_input), cx.observe(&devices, |_, _, cx| cx.notify())];
        PairDialog { mode: Mode::Enter, address, code, my_code: None, busy: false, error: None, prefilled, focus: cx.focus_handle(), focused: false, _subs: subs }
    });
    crate::state::open_dialog(cx, view.into());
}
