//! The Home page: pinned and recent folders, drives, nearby devices, servers
//! and recent transfers — Explorer's Home and Finder's Recents in one place.
//! A port of HomeView.svelte.

use super::file_list::FileList;
use crate::file_icon::file_icon;
use crate::format::{format_size, uri_name, uri_to_path};
use crate::icons::{icon, Icon};
use crate::settings::Settings;
use crate::state::{job_title, AppState};
use crate::theme::Theme;
use crate::ui::tooltip;
use crate::views::sidebar::{device_icon, device_target};
use crate::workspace::ws;
use gpui::{div, prelude::*, px, AnyElement, App, Context, ElementId, MouseButton, SharedString, Window};

/// "~/Documents", "smb · host/share", or the plain path.
fn pretty(uri: &str, home: Option<&str>) -> String {
    if !uri.starts_with("file://") {
        if let Some(i) = uri.find("://") {
            if uri[..i].chars().all(|c| c.is_alphanumeric() || c == '_') {
                return format!("{} · {}", &uri[..i], &uri[i + 3..]);
            }
        }
        return uri.to_string();
    }
    if let Some(h) = home.map(|h| h.trim_end_matches('/')) {
        if uri == h || uri.starts_with(&format!("{h}/")) {
            let rest = percent_encoding::percent_decode_str(&uri[h.len()..]).decode_utf8_lossy().into_owned();
            return format!("~{rest}");
        }
    }
    uri_to_path(uri)
}

/// Navigate this pane's tab, or open a background tab with ⌘/Ctrl or the middle button.
fn open(pane: usize, uri: &str, new_tab: bool, cx: &mut App) {
    let uri = uri.to_string();
    ws(cx).update(cx, |w, cx| {
        if new_tab {
            w.new_tab(Some(uri), false, cx);
        } else {
            let id = w.panes[pane].active;
            w.navigate(id, &uri, None, cx);
        }
    });
}

/// A clickable element that opens `uri` (click, ⌘/Ctrl-click and middle-click).
fn clickable<E: StatefulInteractiveElement + InteractiveElement>(el: E, pane: usize, uri: String) -> E {
    let u2 = uri.clone();
    el.on_click(move |e, _, cx| open(pane, &uri, e.modifiers().secondary(cx), cx))
        .on_mouse_down(MouseButton::Middle, move |_, _, cx| open(pane, &u2, true, cx))
}

fn heading(title: &str, cx: &App) -> gpui::Div {
    let t = Theme::get(cx);
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .mb(px(10.))
        .text_size(px(13.))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(t.text)
        .child(title.to_string())
}

fn section(cx: &App) -> gpui::Div {
    let _ = cx;
    div().flex().flex_col().mt(px(14.))
}

fn tiles() -> gpui::Div {
    div().flex().flex_wrap().gap(px(8.))
}

/// A card: icon on top, name, a dim line below.
fn tile(id: impl Into<ElementId>, cx: &App) -> gpui::Stateful<gpui::Div> {
    let t = *Theme::get(cx);
    div()
        .id(id)
        .relative()
        .flex()
        .flex_col()
        .items_start()
        .gap(px(4.))
        .w(px(180.))
        .min_w_0()
        .p(px(12.))
        .rounded(px(8.))
        .bg(t.layer2)
        .border_1()
        .border_color(t.stroke)
        .cursor_pointer()
        .hover(|s| s.border_color(t.stroke_strong).shadow_sm())
        .text_size(px(13.))
        .text_color(t.text)
}

fn name_el(name: impl Into<SharedString>) -> gpui::Div {
    div().w_full().truncate().font_weight(gpui::FontWeight::MEDIUM).child(name.into())
}

fn sub_el(text: impl Into<SharedString>, cx: &App) -> gpui::Div {
    let t = Theme::get(cx);
    div().w_full().truncate().text_size(px(11.5)).text_color(t.text3).child(text.into())
}

/// The rounded accent square devices and drives show.
fn dicon(i: Icon, cx: &App) -> gpui::Div {
    let t = Theme::get(cx);
    div().flex().items_center().justify_center().size(px(40.)).mb(px(2.)).rounded(px(10.)).bg(t.accent_soft).child(icon(i, px(22.), t.accent))
}

/// A list row: icon, name, path.
fn row(id: impl Into<ElementId>, lead: AnyElement, name: String, sub: String, cx: &App) -> gpui::Stateful<gpui::Div> {
    let t = *Theme::get(cx);
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(10.))
        .h(px(32.))
        .px(px(10.))
        .rounded(px(6.))
        .cursor_pointer()
        .hover(|s| s.bg(t.hover))
        .child(div().w(px(22.)).flex_none().flex().justify_center().child(lead))
        .child(div().w(px(280.)).min_w(px(120.)).flex_none().truncate().child(name))
        .child(div().flex_1().min_w_0().truncate().text_size(px(11.5)).text_color(t.text3).child(sub))
}

/// A small header action ("Scan", "Connect to server").
fn head_action(id: &'static str, i: Icon, label: &str, enabled: bool, cx: &App) -> gpui::Stateful<gpui::Div> {
    let t = *Theme::get(cx);
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(6.))
        .h(px(28.))
        .px(px(10.))
        .rounded(px(6.))
        .font_weight(gpui::FontWeight::NORMAL)
        .text_color(t.text2)
        .when(enabled, |d| d.cursor_pointer().hover(|s| s.bg(t.hover).text_color(t.text)))
        .when(!enabled, |d| d.opacity(0.6))
        .child(icon(i, px(14.), t.text2))
        .child(label.to_string())
}

pub fn render(list: &mut FileList, _window: &mut Window, cx: &mut Context<FileList>) -> AnyElement {
    let t = *Theme::get(cx);
    let pane = list.pane;
    let s = Settings::get(cx).clone();
    let places = ws(cx).read(cx).places.clone();
    let home = places.as_ref().map(|p| p.home.uri.clone());
    let home = home.as_deref();

    // Quick access: the standard folders, then Favorites.
    let mut pinned: Vec<(String, String)> = places.as_ref().map(|p| p.favorites.iter().map(|f| (f.name.clone(), f.uri.clone())).collect()).unwrap_or_default();
    pinned.extend(s.bookmarks.iter().map(|b| (b.name.clone(), b.uri.clone())));
    let recent: Vec<String> = s.recent.iter().filter(|u| !pinned.iter().any(|(_, p)| p == *u)).take(8).cloned().collect();
    let finished: Vec<cx_engine::JobView> = AppState::get(cx).transfers.read(cx).jobs.iter().filter(|j| j.state == "done").take(4).cloned().collect();
    let (nearby, scanning) = {
        let d = AppState::get(cx).devices.read(cx);
        (d.list.iter().filter(|d| !d.is_self()).cloned().collect::<Vec<_>>(), d.scanning)
    };

    let mut root = div()
        .id(("home", pane))
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .px(px(24.))
        .pt(px(12.))
        .pb(px(32.))
        .text_color(t.text);

    // ---- quick access ----
    root = root.child(
        section(cx).child(heading("Quick access", cx)).child(tiles().children(pinned.iter().map(|(name, uri)| {
            let p = pretty(uri, home);
            clickable(tile(SharedString::from(format!("pin-{uri}")), cx), pane, uri.clone())
                .tooltip(tooltip(p.clone()))
                .child(file_icon("", true, false, 40., cx))
                .child(name_el(name.clone()))
                .child(sub_el(p, cx))
                .into_any_element()
        }))),
    );

    // ---- recent folders ----
    if !recent.is_empty() {
        root = root.child(
            section(cx).child(heading("Recent folders", cx)).child(div().flex().flex_col().children(recent.iter().map(|uri| {
                let name = uri_name(uri);
                clickable(
                    row(SharedString::from(format!("recent-{uri}")), file_icon("", true, false, 18., cx), if name.is_empty() { uri.clone() } else { name }, pretty(uri, home), cx),
                    pane,
                    uri.clone(),
                )
                .into_any_element()
            }))),
        );
    }

    // ---- devices & network ----
    let mut net = tiles();
    if let Some(p) = &places {
        for v in &p.volumes {
            let used = if v.total > 0 { 1. - v.free as f32 / v.total as f32 } else { 0. };
            net = net.child(
                clickable(tile(SharedString::from(format!("vol-{}", v.uri)), cx), pane, v.uri.clone())
                    .child(dicon(if v.removable { Icon::External } else { Icon::Drive }, cx))
                    .child(name_el(v.name.clone()))
                    .child(
                        div()
                            .w_full()
                            .h(px(4.))
                            .rounded(px(2.))
                            .bg(t.stroke_strong)
                            .overflow_hidden()
                            .child(div().h_full().bg(t.accent).w(gpui::relative(used.clamp(0., 1.)))),
                    )
                    .child(sub_el(format!("{} free of {}", format_size(v.free), format_size(v.total)), cx)),
            );
        }
    }
    for d in &nearby {
        let offline = d.tailnet.as_ref().is_some_and(|tn| !tn.online);
        let target = device_target(d);
        let host = d.hostname.clone().or_else(|| d.addresses.first().map(|a| a.to_string()));
        let tailnet = d.tailnet.is_some();
        let sub = if offline {
            "Offline".to_string()
        } else {
            let labels: Vec<&str> = d.services.iter().map(|s| s.label.as_str()).collect();
            if !labels.is_empty() {
                labels.join(" · ")
            } else if tailnet {
                "Tailnet device".into()
            } else {
                "Nearby".into()
            }
        };
        let mut card = tile(SharedString::from(format!("dev-{}", d.id)), cx)
            .when(offline, |c| c.opacity(0.55).cursor_default())
            .child(dicon(device_icon(d.kind), cx))
            .child(name_el(d.name.clone()))
            .child(sub_el(sub, cx));
        if !offline {
            card = card.on_click(move |_, w, cx| match &target {
                Some(uri) => open(pane, uri, false, cx),
                None if tailnet => crate::dialogs::connect::show(host.clone(), w, cx),
                None => {}
            });
        }
        if !d.shares.is_empty() {
            card = card.child(div().flex().flex_wrap().gap(px(4.)).mt(px(4.)).children(d.shares.iter().take(4).map(|sh| {
                let uri = sh.uri.clone();
                let u2 = uri.clone();
                div()
                    .id(SharedString::from(format!("share-{}", sh.uri)))
                    .px(px(8.))
                    .py(px(2.))
                    .rounded(px(10.))
                    .text_size(px(11.5))
                    .bg(t.hover)
                    .hover(|s| s.bg(t.accent_soft).text_color(t.accent))
                    .child(sh.name.clone())
                    .on_click(move |e, _, cx| {
                        cx.stop_propagation();
                        open(pane, &uri, e.modifiers().secondary(cx), cx)
                    })
                    .on_mouse_down(MouseButton::Middle, move |_, _, cx| open(pane, &u2, true, cx))
            })));
        }
        if tailnet {
            card = card.child(
                div()
                    .absolute()
                    .top(px(10.))
                    .right(px(10.))
                    .px(px(6.))
                    .py(px(1.))
                    .rounded(px(8.))
                    .text_size(px(10.))
                    .bg(t.accent_soft)
                    .text_color(t.accent)
                    .child("tailnet"),
            );
        }
        net = net.child(card);
    }
    for sv in &s.servers {
        let cloud = ["gdrive:", "dropbox:", "onedrive:"].iter().any(|p| sv.uri.starts_with(p));
        net = net.child(
            clickable(tile(SharedString::from(format!("srv-{}", sv.uri)), cx), pane, sv.uri.clone())
                .child(dicon(if cloud { Icon::Cloud } else { Icon::Server }, cx))
                .child(name_el(sv.name.clone()))
                .child(sub_el(pretty(&sv.uri, home), cx)),
        );
    }
    root = root.child(
        section(cx)
            .child(
                heading("Devices & network", cx).child(
                    div()
                        .flex()
                        .gap(px(4.))
                        .ml_auto()
                        .child(head_action("home-scan", Icon::Radar, if scanning { "Scanning…" } else { "Scan" }, !scanning, cx).when(!scanning, |d| {
                            d.on_click(|_, _, cx| {
                                let dv = AppState::get(cx).devices.clone();
                                dv.update(cx, |d, cx| d.scan(cx))
                            })
                        }))
                        .child(head_action("home-connect", Icon::Server, "Connect to server", true, cx).on_click(|_, w, cx| crate::dialogs::connect::show(None, w, cx))),
                ),
            )
            .child(net),
    );

    // ---- saved searches & workspaces ----
    if !s.saved_searches.is_empty() || !s.workspaces.is_empty() {
        let mut saved = tiles();
        for ss in &s.saved_searches {
            let uri = crate::folder::search_uri(&ss.root, &ss.text, false);
            saved = saved.child(
                clickable(tile(SharedString::from(format!("ss-{}-{}", ss.root, ss.text)), cx), pane, uri)
                    .child(dicon(Icon::Search, cx))
                    .child(name_el(ss.name.clone()))
                    .child(sub_el(format!("“{}” in {}", ss.text, pretty(&ss.root, home)), cx)),
            );
        }
        for wsp in &s.workspaces {
            let snap = wsp.clone();
            let tabs: usize = wsp.panes.iter().map(|p| p.tabs.len()).sum();
            saved = saved.child(
                tile(SharedString::from(format!("wsp-{}", wsp.name)), cx)
                    .on_click(move |_, _, cx| {
                        let snap = snap.clone();
                        ws(cx).update(cx, |w, cx| w.restore(&snap, cx))
                    })
                    .child(dicon(Icon::Columns, cx))
                    .child(name_el(wsp.name.clone()))
                    .child(sub_el(format!("{}{}", crate::format::plural(tabs, "tab", "tabs"), if wsp.dual { " · dual pane" } else { "" }), cx)),
            );
        }
        root = root.child(section(cx).child(heading("Saved searches & workspaces", cx)).child(saved));
    }

    // ---- recent transfers ----
    if !finished.is_empty() {
        root = root.child(
            section(cx).child(heading("Recent transfers", cx)).child(div().flex().flex_col().children(finished.iter().map(|j| {
                let dest = j.dest.clone();
                let sub = dest.as_ref().map(|d| format!("to {}", pretty(d, home))).unwrap_or_default();
                row(("job", j.id as usize), icon(Icon::Transfer, px(16.), t.text2).into_any_element(), job_title(j), sub, cx)
                    .on_click(move |_, _, cx| {
                        if let Some(d) = &dest {
                            open(pane, d, false, cx)
                        }
                    })
                    .into_any_element()
            }))),
        );
    }

    root.into_any_element()
}
