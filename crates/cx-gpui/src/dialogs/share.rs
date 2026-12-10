//! Share a local folder with my other devices: the name they see, view or
//! edit, which devices, and the link to open it from another device. Also
//! used to change or stop an existing share. A port of ShareDialog.svelte.

use crate::backend::{self, error_text};
use crate::file_icon::file_icon;
use crate::format::uri_name;
use crate::icons::{icon, Icon};
use crate::state::{toast, toast_error, AppState};
use crate::theme::{mono_font, with_alpha, Theme};
use crate::ui::modal::{labeled, modal_frame, ModalConfirm};
use crate::ui::text_input::{field, TextInput, TextInputEvent};
use crate::ui::{button, ButtonKind};
use crate::views::sharing::{
    close_dialog_of, copy_text, dialog_focus, icon_text_button, is_connected, local_path_of, open_on_top, peer, peer_kind, refresh_extras,
    set_peer, share_link, share_of, stop_sharing, trusted_os, unique_name,
};
use crate::workspace::ws;
use cx_peer::Share;
use gpui::{div, prelude::*, px, AnyElement, App, Context, Div, ElementId, Entity, FocusHandle, SharedString, Stateful, Subscription, Window};
use std::path::PathBuf;

pub struct ShareDialog {
    /// The folder it was opened for (None: pick one here).
    given: Option<String>,
    uri: String,
    /// The share being changed, when the folder is already shared.
    original: Option<Share>,
    name: Entity<TextInput>,
    can_edit: bool,
    everyone: bool,
    chosen: Vec<String>,
    busy: bool,
    focus: FocusHandle,
    focused: bool,
    _subs: Vec<Subscription>,
}

const BAD_CHARS: &str = r#"\/:*?"<>|"#;

impl ShareDialog {
    fn name_text(&self, cx: &App) -> String {
        self.name.read(cx).text().trim().to_string()
    }

    fn name_error(&self, cx: &App) -> Option<String> {
        let n = self.name_text(cx);
        if n.is_empty() {
            return Some("Give the share a name".into());
        }
        if n.chars().any(|c| BAD_CHARS.contains(c)) || n == "." || n == ".." {
            return Some(r#"Names can't contain \ / : * ? " < > |"#.into());
        }
        let orig = self.original.as_ref().map(|o| o.name.as_str());
        if peer(cx).is_some_and(|p| p.shares.iter().any(|s| s.name.to_lowercase() == n.to_lowercase() && Some(s.name.as_str()) != orig)) {
            return Some(format!("“{n}” is already the name of another share"));
        }
        None
    }

    fn draft(&self, cx: &App) -> Share {
        Share {
            name: self.name_text(cx),
            path: PathBuf::from(local_path_of(&self.uri).unwrap_or_default()),
            read_only: !self.can_edit,
            devices: if self.everyone { None } else { Some(self.chosen.clone()) },
        }
    }

    fn valid(&self, cx: &App) -> bool {
        !self.uri.is_empty() && self.name_error(cx).is_none() && (self.everyone || !self.chosen.is_empty())
    }

    /// Folders to pick from when opened without one.
    fn candidates(&self, cx: &App) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = Vec::new();
        let status = peer(cx);
        let mut add = |uri: String, name: String| {
            if uri.starts_with("file://") && !out.iter().any(|c| c.0 == uri) && share_of(&uri, status.as_ref()).is_none() {
                out.push((uri, name));
            }
        };
        let w = ws(cx);
        let w = w.read(cx);
        let tab = w.active_tab(cx);
        if tab.source(cx).info.as_ref().is_some_and(|i| i.local) {
            let cur = tab.dir_uri(cx);
            let name = format!("Current folder — {}", uri_name(&cur));
            add(cur, name);
        }
        if let Some(p) = &w.places {
            for f in &p.favorites {
                add(f.uri.clone(), f.name.clone());
            }
            add(p.home.uri.clone(), p.home.name.clone());
        }
        for b in &crate::settings::Settings::get(cx).bookmarks {
            add(b.uri.clone(), b.name.clone());
        }
        out
    }

    fn pick(&mut self, uri: String, cx: &mut Context<Self>) {
        let name = unique_name(&uri_name(&uri), None, peer(cx).as_ref());
        self.uri = uri;
        self.name.update(cx, |i, cx| i.set_text(name, cx));
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(status) = peer(cx) else { return };
        if !self.valid(cx) || self.busy {
            return;
        }
        self.busy = true;
        cx.notify();
        let draft = self.draft(cx);
        let original = self.original.as_ref().map(|o| o.name.clone());
        let enabled = status.enabled;
        let who = if self.everyone {
            "all your devices".to_string()
        } else if self.chosen.len() == 1 {
            status.trusted.iter().find(|t| t.id == self.chosen[0]).map(|t| t.name.clone()).unwrap_or_else(|| "1 device".into())
        } else {
            format!("{} devices", self.chosen.len())
        };
        let msg = match &original {
            Some(_) => format!("Updated “{}”", draft.name),
            None => format!("Sharing “{}” with {who}", draft.name),
        };
        let fut = backend::run(cx, move |e| async move {
            if !enabled {
                e.peer_set_enabled(true).await?;
            }
            let cur = e.peer_status().await?;
            let shares: Vec<Share> = match original {
                Some(n) => cur.shares.into_iter().map(|s| if s.name == n { draft.clone() } else { s }).collect(),
                None => cur.shares.into_iter().chain(std::iter::once(draft)).collect(),
            };
            e.peer_set_shares(shares).await
        });
        let me = cx.entity_id();
        cx.spawn(async move |this, cx| {
            let r = fut.await;
            let _ = this.update(cx, |d, cx| match r {
                Ok(s) => {
                    set_peer(cx, s);
                    refresh_extras(cx);
                    toast(cx, msg);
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

    fn stop(&mut self, cx: &mut Context<Self>) {
        let Some(original) = self.original.clone() else { return };
        let me = cx.entity_id();
        stop_sharing(cx, original, move |cx| close_dialog_of(cx, me));
    }
}

fn section_label(text: &'static str, cx: &App) -> Div {
    let t = Theme::get(cx);
    div().mt(px(14.)).mb(px(6.)).text_size(px(12.)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(t.text2).child(text)
}

fn muted(text: impl Into<SharedString>, cx: &App) -> Div {
    let t = Theme::get(cx);
    div().text_size(px(12.)).text_color(t.text3).child(text.into())
}

/// A radio dot.
fn radio(on: bool, disabled: bool, cx: &App) -> Div {
    let t = *Theme::get(cx);
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .mt(px(2.))
        .size(px(16.))
        .rounded_full()
        .border_1()
        .border_color(if on { t.accent } else { t.stroke_strong })
        .bg(t.layer2)
        .when(disabled, |d| d.opacity(0.5))
        .when(on, |d| d.child(div().size(px(8.)).rounded_full().bg(t.accent)))
}

/// A checkbox square.
fn check(on: bool, cx: &App) -> Div {
    let t = *Theme::get(cx);
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(16.))
        .rounded(px(4.))
        .border_1()
        .border_color(if on { t.accent } else { t.stroke_strong })
        .bg(if on { t.accent } else { t.layer2 })
        .when(on, |d| d.child(icon(Icon::Check, px(12.), t.accent_text)))
}

fn link_button(id: impl Into<ElementId>, i: Option<Icon>, label: &'static str, cx: &App) -> Stateful<Div> {
    let t = *Theme::get(cx);
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.))
        .h(px(26.))
        .px(px(8.))
        .rounded(px(6.))
        .text_size(px(12.5))
        .text_color(t.accent)
        .cursor_pointer()
        .hover(move |s| s.bg(t.hover))
        .when_some(i, |d, i| d.child(icon(i, px(13.), t.accent)))
        .child(label)
}

impl Render for ShareDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let first = (!self.uri.is_empty()).then(|| self.name.clone());
        dialog_focus(&self.focus, &mut self.focused, first.as_ref(), window, cx);
        let t = *Theme::get(cx);
        let status = peer(cx);
        let title = match (&self.original, self.uri.is_empty()) {
            (Some(o), _) => format!("Sharing “{}”", o.name),
            (None, false) => format!("Share “{}”", uri_name(&self.uri)),
            (None, true) => "Share a folder".to_string(),
        };

        let body: AnyElement = match &status {
            None => div().child("Sharing with your devices isn't available in this build.").into_any_element(),
            Some(peer) => {
                let mut b = div().flex().flex_col();
                if !self.uri.is_empty() {
                    let path = local_path_of(&self.uri).unwrap_or_default();
                    b = b.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .p(px(12.))
                            .mb(px(14.))
                            .rounded(px(8.))
                            .bg(t.layer2)
                            .border_1()
                            .border_color(t.stroke)
                            .child(file_icon("", true, false, 36., cx))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w_0()
                                    .child(div().font_weight(gpui::FontWeight::SEMIBOLD).truncate().child(uri_name(&self.uri)))
                                    .child(div().text_size(px(11.5)).text_color(t.text3).truncate().child(path)),
                            )
                            .when(self.given.is_none(), |d| {
                                d.child(link_button("share-change", None, "Change", cx).on_click(cx.listener(|d, _, _, cx| {
                                    d.uri.clear();
                                    cx.notify();
                                })))
                            }),
                    );
                } else {
                    let cands = self.candidates(cx);
                    let mut picks = div().id("share-picks").flex().flex_col().gap(px(2.)).max_h(px(260.)).overflow_y_scroll();
                    if cands.is_empty() {
                        picks = picks.child(muted("Open the folder you want to share and choose Share… from its menu.", cx));
                    }
                    for (i, (uri, name)) in cands.into_iter().enumerate() {
                        let path = local_path_of(&uri).unwrap_or_default();
                        picks = picks.child(
                            div()
                                .id(("share-pick", i))
                                .flex()
                                .flex_none()
                                .items_center()
                                .gap(px(10.))
                                .h(px(36.))
                                .px(px(10.))
                                .rounded(px(6.))
                                .cursor_pointer()
                                .hover(move |s| s.bg(t.hover))
                                .child(file_icon("", true, false, 20., cx))
                                .child(div().flex_none().min_w(px(90.)).font_weight(gpui::FontWeight::MEDIUM).child(name))
                                .child(div().flex_1().min_w_0().text_size(px(11.5)).text_color(t.text3).truncate().child(path))
                                .on_click(cx.listener(move |d, _, w, cx| {
                                    d.pick(uri.clone(), cx);
                                    let h = gpui::Focusable::focus_handle(d.name.read(cx), cx);
                                    w.focus(&h, cx);
                                })),
                        );
                    }
                    b = b.child(section_label("Choose a folder", cx)).child(picks).child(
                        div()
                            .mt(px(10.))
                            .flex()
                            .flex_wrap()
                            .gap(px(4.))
                            .text_size(px(12.))
                            .text_color(t.text3)
                            .child("Tip: right-click any folder and choose")
                            .child(div().font_weight(gpui::FontWeight::BOLD).child("Share…"))
                            .child(", or drop folders on the Sharing page."),
                    );
                }

                if !self.uri.is_empty() {
                    if !peer.enabled {
                        b = b.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(10.))
                                .px(px(12.))
                                .py(px(10.))
                                .mb(px(12.))
                                .rounded(px(8.))
                                .bg(t.accent_soft)
                                .text_size(px(12.5))
                                .child(icon(Icon::Info, px(16.), t.accent))
                                .child(div().flex_1().child("Sharing is off on this device. It will be turned on so your devices can connect.")),
                        );
                    }
                    let name_err = self.name_error(cx);
                    let has_name = !self.name.read(cx).text().is_empty();
                    b = b
                        .child(labeled("Shared as", field(&self.name, window, cx), cx).mb(px(4.)))
                        .when_some(name_err.filter(|_| has_name), |d, e| d.child(div().text_size(px(12.5)).text_color(t.danger).child(e)));

                    // Access
                    let mut cards = div().flex().gap(px(8.));
                    for (edit, i, title_, hint) in [(false, Icon::Eye, "Can view", "Open, preview and copy files"), (true, Icon::Rename, "Can edit", "Also add, change and delete")] {
                        let on = self.can_edit == edit;
                        cards = cards.child(
                            div()
                                .id(if edit { "access-edit" } else { "access-view" })
                                .flex()
                                .flex_1()
                                .items_center()
                                .gap(px(8.))
                                .px(px(12.))
                                .py(px(10.))
                                .rounded(px(8.))
                                .cursor_pointer()
                                .map(|d| {
                                    if on {
                                        d.bg(t.accent_soft).border_2().border_color(t.accent)
                                    } else {
                                        d.bg(t.layer2).border_1().border_color(t.stroke_strong).hover(move |s| s.bg(t.hover))
                                    }
                                })
                                .child(
                                    div()
                                        .flex()
                                        .flex_none()
                                        .items_center()
                                        .justify_center()
                                        .size(px(28.))
                                        .rounded(px(8.))
                                        .bg(if on { t.accent } else { t.hover })
                                        .child(icon(i, px(16.), if on { t.accent_text } else { t.accent })),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .min_w_0()
                                        .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(title_))
                                        .child(div().text_size(px(11.5)).text_color(t.text3).child(hint)),
                                )
                                .on_click(cx.listener(move |d, _, _, cx| {
                                    d.can_edit = edit;
                                    cx.notify();
                                })),
                        );
                    }
                    b = b.child(section_label("Access", cx)).child(cards);

                    // Who can open it
                    let trusted = peer.trusted.clone();
                    let all_sub = if !trusted.is_empty() {
                        format!("{} paired{}", trusted.len(), if peer.tailnet_auto_trust { ", plus your devices on Tailscale" } else { "" })
                    } else if peer.tailnet_auto_trust {
                        "Your devices on Tailscale, and any you pair later".to_string()
                    } else {
                        "Any device you pair".to_string()
                    };
                    let no_devices = trusted.is_empty();
                    let mut who = div()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(
                            div()
                                .id("who-all")
                                .flex()
                                .items_start()
                                .gap(px(10.))
                                .px(px(4.))
                                .py(px(6.))
                                .cursor_pointer()
                                .child(radio(self.everyone, false, cx))
                                .child(div().flex().flex_col().gap(px(1.)).child("All my devices").child(muted(all_sub, cx)))
                                .on_click(cx.listener(|d, _, _, cx| {
                                    d.everyone = true;
                                    cx.notify();
                                })),
                        )
                        .child(
                            div()
                                .id("who-some")
                                .flex()
                                .items_start()
                                .gap(px(10.))
                                .px(px(4.))
                                .py(px(6.))
                                .when(!no_devices, |d| d.cursor_pointer())
                                .child(radio(!self.everyone, no_devices, cx))
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(1.))
                                        .when(no_devices, |d| d.text_color(t.text3))
                                        .child("Only the devices I choose")
                                        .when(no_devices, |d| d.child(muted("Pair a device first", cx))),
                                )
                                .on_click(cx.listener(move |d, _, _, cx| {
                                    if !no_devices {
                                        d.everyone = false;
                                        cx.notify();
                                    }
                                })),
                        );
                    if !self.everyone {
                        let devices_list = AppState::get(cx).devices.read(cx).list.clone();
                        let mut list = div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .ml(px(26.))
                            .mb(px(4.))
                            .p(px(4.))
                            .rounded(px(8.))
                            .bg(t.layer2)
                            .border_1()
                            .border_color(t.stroke);
                        for (i, x) in trusted.iter().enumerate() {
                            let on = self.chosen.contains(&x.id);
                            let id = x.id.clone();
                            list = list.child(
                                div()
                                    .id(("who-dev", i))
                                    .flex()
                                    .items_center()
                                    .gap(px(10.))
                                    .h(px(32.))
                                    .px(px(8.))
                                    .rounded(px(6.))
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(t.hover))
                                    .child(check(on, cx))
                                    .child(icon(crate::views::sidebar::device_icon(peer_kind(&x.id, &trusted_os(&x.id, cx), &devices_list)), px(16.), t.accent))
                                    .child(div().flex_1().truncate().child(x.name.clone()))
                                    .when(is_connected(&x.id, cx), |d| {
                                        d.child(
                                            div()
                                                .text_size(px(11.))
                                                .px(px(7.))
                                                .py(px(1.))
                                                .rounded(px(8.))
                                                .bg(with_alpha(t.live, 0.18))
                                                .text_color(t.live)
                                                .child("Connected"),
                                        )
                                    })
                                    .on_click(cx.listener(move |d, _, _, cx| {
                                        if let Some(p) = d.chosen.iter().position(|c| *c == id) {
                                            d.chosen.remove(p);
                                        } else {
                                            d.chosen.push(id.clone());
                                        }
                                        cx.notify();
                                    })),
                            );
                        }
                        if self.chosen.is_empty() {
                            list = list.child(div().px(px(8.)).text_size(px(12.5)).text_color(t.danger).child("Choose at least one device"));
                        }
                        who = who.child(list);
                    }
                    who = who.child(
                        link_button("share-pair", Some(Icon::Plus), "Pair another device…", cx)
                            .mt(px(2.))
                            .on_click(|_, w, cx| open_on_top(cx, |cx| crate::dialogs::pair::show(None, w, cx))),
                    );
                    b = b.child(section_label("Who can open it", cx)).child(who);

                    // Link
                    if self.name_error(cx).is_none() {
                        let link = share_link(&self.name_text(cx), peer);
                        let copy = link.clone();
                        b = b
                            .child(section_label("Link for your devices", cx))
                            .child(
                                div()
                                    .flex()
                                    .gap(px(8.))
                                    .mb(px(6.))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_1()
                                            .min_w_0()
                                            .items_center()
                                            .h(px(32.))
                                            .px(px(10.))
                                            .rounded(px(6.))
                                            .bg(t.layer2)
                                            .border_1()
                                            .border_color(t.stroke_strong)
                                            .font_family(mono_font())
                                            .text_size(px(12.))
                                            .child(div().truncate().child(link)),
                                    )
                                    .child(icon_text_button("share-copy", Some(Icon::Copy), "Copy", false, cx).on_click(move |_, _, cx| copy_text(cx, &copy, "Link"))),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap(px(4.))
                                    .text_size(px(12.))
                                    .text_color(t.text3)
                                    .child("On a paired device, paste it in the address bar — or find")
                                    .child(div().font_weight(gpui::FontWeight::BOLD).child(peer.name.clone()))
                                    .child("under Network."),
                            );
                    }
                }
                b.into_any_element()
            }
        };

        let valid = self.valid(cx);
        let footer = div()
            .flex()
            .flex_1()
            .gap(px(8.))
            .when(self.original.is_some(), |d| {
                d.child(
                    div()
                        .id("share-stop")
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .h(px(32.))
                        .px(px(14.))
                        .rounded(px(6.))
                        .bg(t.layer2)
                        .border_1()
                        .border_color(t.stroke_strong)
                        .text_color(t.danger)
                        .cursor_pointer()
                        .hover(move |s| s.bg(t.hover))
                        .child("Stop sharing")
                        .on_click(cx.listener(|d, _, _, cx| d.stop(cx))),
                )
            })
            .child(div().flex_1())
            .child(button("share-cancel", "Cancel", ButtonKind::Secondary, cx).on_click(cx.listener(|_, _, _, cx| {
                let me = cx.entity_id();
                close_dialog_of(cx, me);
            })))
            .when(status.is_some() && !self.uri.is_empty(), |d| {
                let label = if self.busy {
                    "Saving…"
                } else if self.original.is_some() {
                    "Save"
                } else {
                    "Share"
                };
                d.child(
                    button("share-ok", label, ButtonKind::Primary, cx)
                        .when(!valid || self.busy, |b| b.opacity(0.5))
                        .on_click(cx.listener(|d, _, _, cx| d.save(cx))),
                )
            })
            .into_any_element();
        modal_frame(title, 520., &self.focus, body, Some(footer), cx).on_action(cx.listener(|d, _: &ModalConfirm, _, cx| d.save(cx)))
    }
}

/// Open the share dialog for the local folder `uri` (empty: pick a folder in the dialog).
pub fn show(uri: String, _: &mut Window, cx: &mut App) {
    let status = peer(cx);
    let given = (!uri.is_empty()).then(|| uri.clone());
    let original = given.as_deref().and_then(|u| share_of(u, status.as_ref()));
    let name = match (&original, &given) {
        (Some(o), _) => o.name.clone(),
        (None, Some(u)) => unique_name(&uri_name(u), None, status.as_ref()),
        (None, None) => String::new(),
    };
    let view = cx.new(|cx| {
        let input = cx.new(|cx| TextInput::new(cx).with_text(name));
        let devices = AppState::get(cx).devices.clone();
        let subs = vec![
            cx.subscribe(&input, |d: &mut ShareDialog, _, e: &TextInputEvent, cx| match e {
                TextInputEvent::Submit => d.save(cx),
                TextInputEvent::Cancel => {
                    let me = cx.entity_id();
                    close_dialog_of(cx, me);
                }
                _ => cx.notify(),
            }),
            cx.observe(&devices, |_, _, cx| cx.notify()),
            cx.observe_global::<crate::views::sharing::PeerExtras>(|_, cx| cx.notify()),
        ];
        ShareDialog {
            given,
            uri,
            can_edit: original.as_ref().is_some_and(|o| !o.read_only),
            everyone: original.as_ref().is_none_or(|o| o.devices.is_none()),
            chosen: original.as_ref().and_then(|o| o.devices.clone()).unwrap_or_default(),
            original,
            name: input,
            busy: false,
            focus: cx.focus_handle(),
            focused: false,
            _subs: subs,
        }
    });
    crate::state::open_dialog(cx, view.into());
    refresh_extras(cx);
}
