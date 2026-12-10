//! "Copy to…" / "Move to…": a port of DestinationDialog.svelte. Pick
//! destinations from everywhere the app knows about (other pane, recent
//! destinations, tabs, favorites, recent folders, servers, devices, drives)
//! or browse to one. Copy can go to several places at once: one job each.

use super::controls::select;
use crate::backend::{self, error_text};
use crate::file_icon::file_icon;
use crate::folder::SourceKind;
use crate::format::{child_uri, uri_name, uri_to_path};
use crate::icons::{icon, icon_bold, Icon};
use crate::settings::Settings;
use crate::sort::natural_cmp;
use crate::state::{self, close_dialog, toast, AppState};
use crate::theme::Theme;
use crate::ui::modal::{labeled, modal_frame, ModalConfirm};
use crate::ui::text_input::{field, TextInput, TextInputEvent};
use crate::ui::{button, spinner, ButtonKind};
use crate::views::sidebar::{device_icon, device_target};
use crate::workspace::ws;
use cx_core::{CxError, Entry, Scheme};
use cx_engine::ListEvent;
use cx_transfer::ConflictPolicy;
use gpui::{div, prelude::*, px, AnyElement, App, Context, Entity, FocusHandle, FontWeight, SharedString, Subscription, Window};
use std::collections::HashSet;

/// Pseudo location: the list of drives (plus home and the network).
const DRIVES: &str = "cx:drives";

#[derive(Clone)]
struct Place {
    uri: String,
    label: String,
    detail: String,
    icon: Icon,
}

/// A row of the Drives list.
struct Spot {
    uri: Option<String>,
    label: String,
    detail: String,
    icon: Icon,
    offline: bool,
}

pub struct DestinationDialog {
    uris: Vec<String>,
    mv: bool,
    chosen: Vec<String>,
    custom: Vec<Place>,
    conflict: ConflictPolicy,
    busy: bool,
    // The inline folder browser.
    browsing: bool,
    browse_uri: String,
    browse_dirs: Option<Vec<Entry>>,
    browse_error: Option<String>,
    browse_problem: Option<CxError>,
    browse_seq: u64,
    path_input: Entity<TextInput>,
    sign_user: Entity<TextInput>,
    sign_pass: Entity<TextInput>,
    signing: bool,
    focus: FocusHandle,
    focused: bool,
    _subs: Vec<Subscription>,
}

pub fn show(uris: Vec<String>, mv: bool, _: &mut Window, cx: &mut App) {
    if uris.is_empty() {
        return;
    }
    let start = {
        let w = ws(cx);
        let w = w.read(cx);
        let t = w.active_tab(cx);
        if t.source(cx).kind == SourceKind::Folder {
            t.dir_uri(cx)
        } else {
            w.places.as_ref().map(|p| p.home.uri.clone()).unwrap_or_else(crate::workspace::user_home_uri)
        }
    };
    let view = cx.new(|cx: &mut Context<DestinationDialog>| {
        let path_input = cx.new(|cx| TextInput::new(cx));
        let sign_user = cx.new(|cx| TextInput::new(cx));
        let sign_pass = cx.new(|cx| TextInput::new(cx).masked());
        let subs = vec![
            cx.subscribe(&path_input, |d: &mut DestinationDialog, input, e: &TextInputEvent, cx| match e {
                TextInputEvent::Submit => {
                    let v = input.read(cx).text().trim().to_string();
                    if !v.is_empty() {
                        d.browse_to(v, cx);
                    }
                }
                TextInputEvent::Cancel => close_dialog(cx),
                _ => cx.notify(),
            }),
            cx.subscribe(&sign_user, |_, _, e: &TextInputEvent, cx| match e {
                TextInputEvent::Cancel => close_dialog(cx),
                _ => cx.notify(),
            }),
            cx.subscribe(&sign_pass, |d: &mut DestinationDialog, _, e: &TextInputEvent, cx| match e {
                TextInputEvent::Submit => d.fix_access(cx),
                TextInputEvent::Cancel => close_dialog(cx),
                _ => cx.notify(),
            }),
            cx.observe(&Settings::entity(cx), |_, _, cx| cx.notify()),
            cx.observe(&AppState::get(cx).devices.clone(), |_, _, cx| cx.notify()),
        ];
        DestinationDialog {
            uris,
            mv,
            chosen: vec![],
            custom: vec![],
            conflict: ConflictPolicy::Ask,
            busy: false,
            browsing: false,
            browse_uri: start,
            browse_dirs: None,
            browse_error: None,
            browse_problem: None,
            browse_seq: 0,
            path_input,
            sign_user,
            sign_pass,
            signing: false,
            focus: cx.focus_handle(),
            focused: false,
            _subs: subs,
        }
    });
    state::open_dialog(cx, view.into());
}

fn norm(u: &str) -> &str {
    u.trim_end_matches('/')
}

/// "~/Documents" for places under home, a plain path for other local
/// folders, the URI for anything else.
fn pretty(uri: &str, cx: &App) -> String {
    if !uri.starts_with("file://") {
        return uri.to_string();
    }
    let home = ws(cx).read(cx).places.as_ref().map(|p| norm(&p.home.uri).to_string());
    if let Some(home) = home {
        let n = norm(uri);
        if n == home || uri.starts_with(&format!("{home}/")) {
            return format!("~{}", percent_encoding::percent_decode_str(&n[home.len()..]).decode_utf8_lossy());
        }
    }
    uri_to_path(uri)
}

/// One level up; above a drive's (or a server's) root come the drives.
fn up_of(uri: &str) -> Option<String> {
    if uri == DRIVES {
        return None;
    }
    let n = norm(uri);
    let scheme_end = n.find("://").map(|i| i as isize + 2).unwrap_or(-1);
    match n.rfind('/') {
        Some(i) if i as isize > scheme_end => Some(n[..i].to_string()),
        _ => Some(DRIVES.to_string()),
    }
}

fn label_of(uri: &str) -> String {
    let n = uri_name(uri);
    if n.is_empty() {
        uri.to_string()
    } else {
        n
    }
}

impl DestinationDialog {
    fn what(&self) -> String {
        if self.uris.len() == 1 {
            format!("“{}”", uri_name(&self.uris[0]))
        } else {
            format!("{} items", self.uris.len())
        }
    }

    /// The pickable places, grouped, each listed once.
    fn groups(&self, cx: &App) -> Vec<(&'static str, Vec<Place>)> {
        let mut seen: HashSet<String> = HashSet::new();
        let mut out = vec![];
        let sources: Vec<&str> = self.uris.iter().map(|u| norm(u)).collect();
        let source_dirs: HashSet<String> = self.uris.iter().map(|u| norm(&crate::format::uri_parent(u)).to_string()).collect();
        let mut group = |title: &'static str, places: Vec<Place>| {
            let fresh: Vec<Place> = places
                .into_iter()
                .filter(|p| {
                    let k = norm(&p.uri).to_string();
                    if sources.contains(&k.as_str()) || !seen.insert(k) {
                        return false;
                    }
                    true
                })
                .collect();
            if !fresh.is_empty() {
                out.push((title, fresh));
            }
        };
        let w = ws(cx).read(cx);
        let s = Settings::get(cx);
        let place = |uri: &str, label: String, i: Icon| Place { uri: uri.to_string(), label, detail: pretty(uri, cx), icon: i };

        if let Some(o) = w.other_tab(cx).filter(|o| o.source(cx).kind == SourceKind::Folder) {
            group("Other pane", vec![place(&o.dir_uri(cx), o.title(cx), Icon::Columns)]);
        }
        group("Recent destinations", s.recent_destinations.iter().map(|u| place(u, label_of(u), Icon::Transfer)).collect());
        group(
            "Open tabs",
            w.all_tabs()
                .filter(|t| t.source(cx).kind == SourceKind::Folder && !source_dirs.contains(norm(&t.dir_uri(cx))))
                .map(|t| place(&t.dir_uri(cx), t.title(cx), Icon::Folder))
                .collect(),
        );
        let mut favs: Vec<Place> = w
            .places
            .as_ref()
            .map(|p| p.favorites.iter().map(|f| place(&f.uri, f.name.clone(), Icon::from_key(f.icon).unwrap_or(Icon::Folder))).collect())
            .unwrap_or_default();
        favs.extend(s.bookmarks.iter().map(|b| place(&b.uri, b.name.clone(), Icon::Star)));
        group("Favorites", favs);
        group("Recent folders", s.recent.iter().take(8).map(|u| place(u, label_of(u), Icon::Folder)).collect());
        let mut net: Vec<Place> = s.servers.iter().map(|srv| Place { uri: srv.uri.clone(), label: srv.name.clone(), detail: srv.uri.clone(), icon: Icon::Server }).collect();
        for d in &AppState::get(cx).devices.read(cx).list {
            for svc in d.services.iter().filter(|s| matches!(s.scheme, Scheme::Peer | Scheme::Smb)) {
                net.push(Place { uri: svc.uri.clone(), label: d.name.clone(), detail: svc.label.clone(), icon: Icon::Server });
            }
        }
        group("Network", net);
        group("Drives", w.places.as_ref().map(|p| p.volumes.iter().map(|v| place(&v.uri, v.name.clone(), Icon::Drive)).collect()).unwrap_or_default());
        out
    }

    /// The Drives pseudo-folder: local drives, then the network.
    fn drives(&self, cx: &App) -> Vec<(&'static str, Vec<Spot>)> {
        let w = ws(cx).read(cx);
        let mut local = vec![];
        if let Some(p) = &w.places {
            local.push(Spot { uri: Some(p.home.uri.clone()), label: p.home.name.clone(), detail: "Home".into(), icon: Icon::Home, offline: false });
            for v in &p.volumes {
                local.push(Spot { uri: Some(v.uri.clone()), label: v.name.clone(), detail: pretty(&v.uri, cx), icon: if v.removable { Icon::External } else { Icon::Drive }, offline: false });
            }
        }
        let mut seen: HashSet<String> = HashSet::new();
        let mut net = vec![];
        let mut add = |s: Spot| {
            let k = s.uri.as_deref().map(|u| norm(u).to_string()).unwrap_or_else(|| s.label.clone());
            if seen.insert(k) {
                net.push(s);
            }
        };
        for srv in &Settings::get(cx).servers {
            let cloud = ["gdrive://", "dropbox://", "onedrive://"].iter().any(|p| srv.uri.starts_with(p));
            let scheme = srv.uri.split("://").next().unwrap_or("").to_uppercase();
            add(Spot { uri: Some(srv.uri.clone()), label: srv.name.clone(), detail: scheme, icon: if cloud { Icon::Cloud } else { Icon::Server }, offline: false });
        }
        for d in &AppState::get(cx).devices.read(cx).list {
            let target = device_target(d);
            let offline = d.tailnet.as_ref().is_some_and(|t| !t.online);
            let svc = d.services.iter().find(|s| Some(&s.uri) == target.as_ref());
            let detail = if offline { "Offline".to_string() } else { svc.map(|s| s.label.clone()).unwrap_or_else(|| "No file sharing found".into()) };
            add(Spot { offline: offline || target.is_none(), uri: target, label: d.name.clone(), detail, icon: device_icon(d.kind) });
            for sh in &d.shares {
                add(Spot { uri: Some(sh.uri.clone()), label: format!("{} › {}", d.name, sh.name), detail: "Share".into(), icon: Icon::Folder, offline: false });
            }
        }
        vec![("Drives", local), ("Network", net)]
    }

    fn toggle(&mut self, uri: &str) {
        if self.mv {
            self.chosen = if self.chosen.iter().any(|u| u == uri) { vec![] } else { vec![uri.to_string()] };
        } else if self.chosen.iter().any(|u| u == uri) {
            self.chosen.retain(|u| u != uri);
        } else {
            self.chosen.push(uri.to_string());
        }
    }

    // ---- browser ----

    fn open_browser(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.browsing = true;
        let uri = self.browse_uri.clone();
        self.browse_to(uri, cx);
        self.path_input.update(cx, |i, cx| i.focus(window, cx));
    }

    fn browse_to(&mut self, uri: String, cx: &mut Context<Self>) {
        self.browse_uri = uri.clone();
        self.browse_problem = None;
        self.browse_error = None;
        self.browse_seq += 1;
        let placeholder: SharedString = if uri == DRIVES { "Drives — or type a path / server URL".into() } else { pretty(&uri, cx).into() };
        self.path_input.update(cx, |i, cx| {
            i.placeholder = placeholder;
            i.set_text("", cx);
        });
        cx.notify();
        if uri == DRIVES {
            self.browse_dirs = Some(vec![]);
            return;
        }
        self.browse_dirs = None;
        let seq = self.browse_seq;
        let hidden = Settings::get(cx).show_hidden;
        let fut = backend::run(cx, move |e| async move {
            let mut dirs: Vec<Entry> = vec![];
            let mut real: Option<String> = None;
            let r = e
                .list_dir(&uri, |ev| {
                    match ev {
                        ListEvent::Meta { info, .. } => real = Some(info.uri),
                        ListEvent::Batch { entries } => dirs.extend(entries.into_iter().filter(|e| e.is_dir && (hidden || !e.hidden))),
                        _ => {}
                    }
                    true
                })
                .await;
            r.map(|_| (real, dirs))
        });
        cx.spawn(async move |this, cx| {
            let r = fut.await;
            let _ = this.update(cx, |d: &mut DestinationDialog, cx| {
                if d.browse_seq != seq {
                    return;
                }
                match r {
                    Ok((real, mut dirs)) => {
                        if let Some(real) = real {
                            if real != d.browse_uri {
                                let p: SharedString = pretty(&real, cx).into();
                                d.path_input.update(cx, |i, _| i.placeholder = p);
                                d.browse_uri = real;
                            }
                        }
                        dirs.sort_by(|a, b| natural_cmp(&a.name, &b.name));
                        d.browse_dirs = Some(dirs);
                    }
                    Err(e) => {
                        d.browse_error = Some(error_text(&e));
                        if let CxError::AuthRequired { user, .. } = &e {
                            let u = user.clone().unwrap_or_default();
                            d.sign_user.update(cx, |i, cx| i.set_text(u, cx));
                        }
                        if matches!(e, CxError::AuthRequired { .. } | CxError::HostKeyUnknown { .. }) {
                            d.browse_problem = Some(e);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Sign in (or trust the SSH key) right here, then list again.
    fn fix_access(&mut self, cx: &mut Context<Self>) {
        let Some(p) = self.browse_problem.clone() else { return };
        if self.signing {
            return;
        }
        self.signing = true;
        cx.notify();
        let user = self.sign_user.read(cx).text();
        let pass = self.sign_pass.read(cx).text();
        let fut = backend::run(cx, move |e| async move {
            match p {
                CxError::AuthRequired { uri, .. } => {
                    let creds = if pass.is_empty() { cx_core::Credentials { user, secret: cx_core::Secret::None } } else { cx_core::Credentials::password(user, pass) };
                    e.connect_server(&uri, Some(creds), true).await
                }
                CxError::HostKeyUnknown { uri, key_type, fingerprint, .. } => e.trust_host_key(&uri, &key_type, &fingerprint),
                _ => Ok(()),
            }
        });
        cx.spawn(async move |this, cx| {
            let r = fut.await;
            let _ = this.update(cx, |d: &mut DestinationDialog, cx| {
                d.signing = false;
                match r {
                    Ok(()) => {
                        d.sign_pass.update(cx, |i, cx| i.set_text("", cx));
                        let uri = d.browse_uri.clone();
                        d.browse_to(uri, cx);
                    }
                    Err(e) => {
                        d.browse_error = Some(error_text(&e));
                        if matches!(e, CxError::AuthRequired { .. } | CxError::HostKeyUnknown { .. }) {
                            d.browse_problem = Some(e);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn add_custom(&mut self, cx: &mut Context<Self>) {
        let uri = self.browse_uri.clone();
        let known = self.custom.iter().any(|c| norm(&c.uri) == norm(&uri)) || self.groups(cx).iter().any(|(_, ps)| ps.iter().any(|p| norm(&p.uri) == norm(&uri)));
        if !known {
            self.custom.push(Place { label: label_of(&uri), detail: pretty(&uri, cx), uri: uri.clone(), icon: Icon::Folder });
        }
        if !self.chosen.contains(&uri) {
            self.toggle(&uri);
        }
        self.browsing = false;
        cx.notify();
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if self.chosen.is_empty() || self.busy || self.browsing {
            return;
        }
        self.busy = true;
        let kind = if self.mv { "move" } else { "copy" };
        let policy = (self.conflict != ConflictPolicy::Ask).then_some(self.conflict);
        let mut ok = 0;
        for dest in &self.chosen {
            if state::submit(cx, kind, self.uris.clone(), Some(dest.clone()), policy).is_some() {
                ok += 1;
            }
        }
        let chosen = self.chosen.clone();
        Settings::update(cx, |d| {
            let mut next = chosen.clone();
            next.extend(d.recent_destinations.iter().filter(|u| !chosen.contains(u)).cloned());
            next.truncate(8);
            d.recent_destinations = next;
        });
        self.busy = false;
        if ok > 0 {
            let t = AppState::get(cx).transfers.clone();
            t.update(cx, |t, cx| {
                t.flyout_open = true;
                cx.notify();
            });
            let to = if chosen.len() == 1 { format!("“{}”", label_of(&chosen[0])) } else { format!("{} places", chosen.len()) };
            toast(cx, format!("{} {} to {to}", if self.mv { "Moving" } else { "Copying" }, self.what()));
            close_dialog(cx);
        }
        cx.notify();
    }

    // ---- rendering ----

    fn place_row(&self, p: &Place, cx: &mut Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        let on = self.chosen.contains(&p.uri);
        let uri = p.uri.clone();
        div()
            .id(SharedString::from(format!("place-{}", p.uri)))
            .flex()
            .items_center()
            .gap(px(10.))
            .w_full()
            .h(px(34.))
            .px(px(8.))
            .rounded(px(6.))
            .flex_none()
            .cursor_pointer()
            .when(on, |d| d.bg(t.sel))
            .when(!on, |d| d.hover(|s| s.bg(t.hover)))
            .tooltip(crate::ui::tooltip(p.uri.clone()))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(16.))
                    .when(self.mv, |d| d.rounded_full())
                    .when(!self.mv, |d| d.rounded(px(4.)))
                    .when(on, |d| d.bg(t.accent).child(icon_bold(Icon::Check, px(12.), t.accent_text)))
                    .when(!on, |d| d.border_1().border_color(t.stroke_strong)),
            )
            .child(icon(p.icon, px(15.), t.accent))
            .child(div().flex_none().font_weight(FontWeight::MEDIUM).whitespace_nowrap().child(p.label.clone()))
            .child(div().flex_1().min_w_0().truncate().text_right().text_size(px(12.)).text_color(t.text3).child(p.detail.clone()))
            .on_click(cx.listener(move |d, _, _, cx| {
                d.toggle(&uri);
                cx.notify();
            }))
            .into_any_element()
    }

    fn gtitle(title: &str, cx: &App) -> gpui::Div {
        let t = Theme::get(cx);
        div().pt(px(8.)).pb(px(3.)).px(px(8.)).text_size(px(11.)).font_weight(FontWeight::SEMIBOLD).text_color(t.text3).child(title.to_uppercase())
    }

    fn render_places(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        let mut list = div().id("places").flex().flex_col().max_h(px(440.)).overflow_y_scroll().rounded(px(6.)).border_1().border_color(t.stroke).p(px(4.));
        if !self.custom.is_empty() {
            list = list.child(Self::gtitle("Chosen", cx));
            for p in self.custom.clone() {
                list = list.child(self.place_row(&p, cx));
            }
        }
        for (title, places) in self.groups(cx) {
            list = list.child(Self::gtitle(title, cx));
            for p in &places {
                list = list.child(self.place_row(p, cx));
            }
        }
        div()
            .flex()
            .flex_col()
            .child(div().mb(px(8.)).child(if self.mv { "Choose where to move them." } else { "Tick one or more destinations. Each gets its own copy." }))
            .child(list)
            .child(
                div()
                    .id("browse")
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .mt(px(10.))
                    .text_color(t.accent)
                    .cursor_pointer()
                    .hover(|s| s.underline())
                    .child(icon(Icon::Folder, px(15.), t.accent))
                    .child("Choose another folder or type a path / server URL…")
                    .on_click(cx.listener(|d, _, w, cx| d.open_browser(w, cx))),
            )
            .into_any_element()
    }

    fn render_browser(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        let square = |id: &'static str, i: Icon, enabled: bool, on: bool| {
            div()
                .id(id)
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(32.))
                .rounded(px(6.))
                .border_1()
                .border_color(t.stroke_strong)
                .when(on, |d| d.bg(t.accent_soft))
                .when(enabled, |d| d.cursor_pointer().hover(|s| s.bg(t.hover)))
                .when(!enabled, |d| d.opacity(0.4))
                .child(icon(i, px(15.), t.text))
        };
        let up = up_of(&self.browse_uri);
        let at_drives = self.browse_uri == DRIVES;
        let bar = div()
            .flex()
            .gap(px(6.))
            .child(square("up", Icon::Up, up.is_some(), false).tooltip(crate::ui::tooltip("Up")).on_click(cx.listener(move |d, _, _, cx| {
                if let Some(u) = up.clone() {
                    d.browse_to(u, cx);
                }
            })))
            .child(square("drives", Icon::Drive, true, at_drives).tooltip(crate::ui::tooltip("Drives")).on_click(cx.listener(|d, _, _, cx| d.browse_to(DRIVES.into(), cx))))
            .child(field(&self.path_input, window, cx).flex_1());

        let muted = |text: String| div().p(px(8.)).text_color(t.text3).child(text);
        let dir_row = |id: SharedString, lead: AnyElement, label: String, detail: Option<String>, enabled: bool| {
            div()
                .id(id)
                .flex()
                .flex_none()
                .items_center()
                .gap(px(8.))
                .w_full()
                .h(px(30.))
                .px(px(8.))
                .rounded(px(4.))
                .when(enabled, |d| d.cursor_pointer().hover(|s| s.bg(t.hover)))
                .when(!enabled, |d| d.opacity(0.45))
                .child(lead)
                .child(div().flex_1().min_w_0().truncate().child(label))
                .when_some(detail, |d, det| d.child(div().flex_none().max_w(px(220.)).truncate().text_size(px(12.)).text_color(t.text3).child(det)))
                .child(icon(Icon::ChevronRight, px(11.), t.text3))
        };

        let mut list = div().id("browse-list").flex().flex_col().h(px(360.)).overflow_y_scroll().rounded(px(6.)).border_1().border_color(t.stroke).p(px(4.));
        if at_drives {
            for (title, spots) in self.drives(cx) {
                list = list.child(div().pt(px(8.)).pb(px(2.)).px(px(8.)).text_size(px(11.)).font_weight(FontWeight::SEMIBOLD).text_color(t.text2).opacity(0.7).child(title));
                let empty_net = title == "Network" && spots.is_empty();
                for (i, s) in spots.into_iter().enumerate() {
                    let enabled = s.uri.is_some() && !s.offline;
                    let uri = s.uri.clone();
                    let mut row = dir_row(
                        SharedString::from(format!("spot-{title}-{i}")),
                        icon(s.icon, px(16.), t.text2).into_any_element(),
                        s.label,
                        Some(s.detail),
                        enabled,
                    )
                    .tooltip(crate::ui::tooltip(s.uri.clone().unwrap_or_default()));
                    if enabled {
                        row = row.on_click(cx.listener(move |d, _, _, cx| {
                            if let Some(u) = uri.clone() {
                                d.browse_to(u, cx);
                            }
                        }));
                    }
                    list = list.child(row);
                }
                if empty_net {
                    list = list.child(muted("No servers or devices yet — type a server URL above, or connect with ⌘K.".into()));
                }
            }
        } else if let Some(CxError::AuthRequired { .. }) = &self.browse_problem {
            list = list.child(
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(px(8.))
                    .p(px(12.))
                    .child(self.browse_error.clone().unwrap_or_default())
                    .child(
                        div()
                            .flex()
                            .gap(px(8.))
                            .w_full()
                            .child(div().flex_1().child(labeled("User", field(&self.sign_user, window, cx), cx)))
                            .child(div().flex_1().child(labeled("Password", field(&self.sign_pass, window, cx), cx))),
                    )
                    .child(
                        button("sign-in", if self.signing { "Signing in…" } else { "Sign in" }, ButtonKind::Primary, cx)
                            .when(self.signing, |b| b.opacity(0.5))
                            .on_click(cx.listener(|d, _, _, cx| d.fix_access(cx))),
                    ),
            );
        } else if let Some(CxError::HostKeyUnknown { key_type, fingerprint, changed, .. }) = &self.browse_problem {
            let first = if *changed { "⚠️ This server's key has CHANGED since you last connected." } else { "First connection to this server." };
            list = list.child(
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(px(8.))
                    .p(px(12.))
                    .child(format!("{first} Key {key_type}:"))
                    .child(div().text_size(px(12.)).font_family(crate::theme::mono_font()).child(fingerprint.clone()))
                    .child(
                        button("trust", "Trust and connect", ButtonKind::Primary, cx)
                            .when(self.signing, |b| b.opacity(0.5))
                            .on_click(cx.listener(|d, _, _, cx| d.fix_access(cx))),
                    ),
            );
        } else if let Some(err) = &self.browse_error {
            list = list.child(div().p(px(8.)).text_color(t.danger).child(err.clone()));
        } else {
            match &self.browse_dirs {
                None => list = list.child(div().flex().items_center().gap(px(8.)).p(px(8.)).text_color(t.text3).child(spinner(14., cx)).child("Loading…")),
                Some(dirs) if dirs.is_empty() => list = list.child(muted("No subfolders".into())),
                Some(dirs) => {
                    let base = norm(&self.browse_uri).to_string();
                    for e in dirs.clone() {
                        let to = child_uri(&base, &e.name);
                        let row = dir_row(
                            SharedString::from(format!("dir-{}", e.name)),
                            file_icon(&e.name, true, false, 16., cx),
                            e.name.clone(),
                            None,
                            true,
                        )
                        .on_click(cx.listener(move |d, _, _, cx| d.browse_to(to.clone(), cx)));
                        list = list.child(row);
                    }
                }
            }
        }

        let can_choose = self.browse_error.is_none() && !at_drives;
        let foot = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(div().flex_1().min_w_0().truncate().text_color(t.text3).child(if at_drives { "Drives".to_string() } else { pretty(&self.browse_uri, cx) }))
            .child(button("back", "Back", ButtonKind::Secondary, cx).on_click(cx.listener(|d, _, _, cx| {
                d.browsing = false;
                cx.notify();
            })))
            .child(
                button("choose", "Choose this folder", ButtonKind::Primary, cx)
                    .when(!can_choose, |b| b.opacity(0.5))
                    .when(can_choose, |b| b.on_click(cx.listener(|d, _, _, cx| d.add_custom(cx)))),
            );
        div().flex().flex_col().gap(px(8.)).child(bar).child(list).child(foot).into_any_element()
    }
}

impl Render for DestinationDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.focused {
            self.focused = true;
            window.focus(&self.focus, cx);
        }
        let t = *Theme::get(cx);
        let body = if self.browsing { self.render_browser(window, cx) } else { self.render_places(cx) };
        let policy = select(
            "conflict",
            vec![
                (ConflictPolicy::Ask, "Ask me".into()),
                (ConflictPolicy::KeepBoth, "Keep both".into()),
                (ConflictPolicy::Replace, "Replace".into()),
                (ConflictPolicy::ReplaceIfNewer, "Replace if newer".into()),
                (ConflictPolicy::Skip, "Skip".into()),
            ],
            self.conflict,
            cx,
            {
                let me = cx.entity().downgrade();
                move |v, _, cx| {
                    let _ = me.update(cx, |d, cx| {
                        d.conflict = v;
                        cx.notify();
                    });
                }
            },
        );
        let n = self.chosen.len();
        let ok_label = if self.mv {
            "Move".to_string()
        } else if n > 1 {
            format!("Copy to {n} places")
        } else {
            "Copy".to_string()
        };
        let disabled = n == 0 || self.busy || self.browsing;
        let footer = div()
            .flex()
            .flex_1()
            .items_center()
            .gap(px(8.))
            .child(div().flex().flex_1().items_center().gap(px(8.)).text_size(px(12.)).text_color(t.text2).child("If a name exists").child(policy))
            .child(button("cancel", "Cancel", ButtonKind::Secondary, cx).on_click(|_, _, cx| close_dialog(cx)))
            .child(button("ok", ok_label, ButtonKind::Primary, cx).when(disabled, |b| b.opacity(0.5)).on_click(cx.listener(|d, _, _, cx| d.submit(cx))))
            .into_any_element();
        let title = format!("{} {} to…", if self.mv { "Move" } else { "Copy" }, self.what());
        modal_frame(title, 620., &self.focus, body, Some(footer), cx).on_action(cx.listener(|d, _: &ModalConfirm, _, cx| d.submit(cx)))
    }
}
