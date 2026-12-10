//! The Sharing page (`cx:sharing`): what this device shares (and with whom),
//! what my other devices share with me, the devices themselves, and what they
//! did here. Also the peer-mode helpers the share, pair, send-to and offer
//! dialogs use. A port of SharingView.svelte, sharing.svelte.ts and
//! stores/devices.svelte.ts.

use super::file_list::{DraggedFiles, FileList};
use crate::backend::{self, error_text};
use crate::file_icon::file_icon;
use crate::format::{child_uri, now_ms};
use crate::icons::{icon, Icon};
use crate::state::{toast, toast_error, AppState};
use crate::theme::{mono_font, with_alpha, Theme};
use crate::ui::modal::confirm;
use crate::ui::{spinner, toggle, tooltip};
use crate::views::sidebar::device_icon;
use crate::workspace::ws;
use cx_core::{Entry, Location, Scheme};
use cx_discovery::{Device, DeviceKind};
use cx_engine::{Engine, ListEvent, PeerStatus};
use cx_peer::{AuditRecord, Share};
use gpui::{
    div, linear_color_stop, linear_gradient, prelude::*, px, AnyElement, App, ClickEvent, ClipboardItem, Context, Div, ElementId, Global, Hsla,
    MouseButton, SharedString, Stateful, Subscription, Task, Window,
};
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

// =====================================================================
// Peer state helpers (sharing.svelte.ts / devices.svelte.ts)
// =====================================================================

/// What the engine's `PeerStatus` leaves out but the page shows: which
/// paired devices are connected right now, their OS, and the audit log.
#[derive(Default, Clone)]
pub struct PeerExtras {
    pub connected: HashSet<String>,
    pub os: HashMap<String, String>,
    pub activity: Vec<AuditRecord>,
}

impl Global for PeerExtras {}

pub fn extras(cx: &App) -> Option<&PeerExtras> {
    cx.try_global::<PeerExtras>()
}

pub fn is_connected(id: &str, cx: &App) -> bool {
    extras(cx).is_some_and(|x| x.connected.contains(id))
}

pub fn trusted_os(id: &str, cx: &App) -> String {
    extras(cx).and_then(|x| x.os.get(id).cloned()).unwrap_or_default()
}

/// Reload connected devices, OS names and recent activity from the peer service.
pub fn refresh_extras(cx: &mut App) {
    let fut = backend::run(cx, |e| async move {
        let svc = e.peer_service().await?;
        let os: HashMap<String, String> = svc.trusted_devices().into_iter().map(|t| (t.device_id, t.os)).collect();
        Some(PeerExtras { connected: svc.connected_devices().into_iter().collect(), os, activity: svc.recent_activity(300) })
    });
    cx.spawn(async move |cx| {
        if let Some(x) = fut.await {
            let _ = cx.update(|cx| cx.set_global(x));
        }
    })
    .detach();
}

/// The current peer status (None until the peer service is up).
pub fn peer(cx: &App) -> Option<PeerStatus> {
    AppState::get(cx).devices.read(cx).peer.clone()
}

pub fn set_peer(cx: &mut App, status: PeerStatus) {
    let d = AppState::get(cx).devices.clone();
    d.update(cx, |d, cx| {
        d.peer = Some(status);
        cx.notify();
    });
}

/// Ask for the peer status; the service starts in the background, so retry
/// while it comes up. `done` gets whether it is available.
pub fn refresh_peer(cx: &mut App, tries: usize, done: impl FnOnce(bool, &mut App) + 'static) {
    cx.spawn(async move |cx| {
        for i in 0..tries {
            let fut = cx.update(|cx| backend::run(cx, |e| async move { e.peer_status().await.ok() }));
            if let Some(s) = fut.await {
                let _ = cx.update(|cx| {
                    set_peer(cx, s);
                    refresh_extras(cx);
                    done(true, cx);
                });
                return;
            }
            if i + 1 < tries {
                cx.background_executor().timer(Duration::from_millis(750)).await;
            }
        }
        let _ = cx.update(|cx| done(false, cx));
    })
    .detach();
}

/// Run an engine call that returns the new peer status; store it, or show
/// the error. `done` gets whether it worked.
pub fn peer_call<F, Fut>(cx: &mut App, f: F, done: impl FnOnce(bool, &mut App) + 'static)
where
    F: FnOnce(Arc<Engine>) -> Fut,
    Fut: Future<Output = cx_core::Result<PeerStatus>> + Send + 'static,
{
    let fut = backend::run(cx, f);
    cx.spawn(async move |cx| {
        let r = fut.await;
        let _ = cx.update(|cx| match r {
            Ok(s) => {
                set_peer(cx, s);
                refresh_extras(cx);
                done(true, cx);
            }
            Err(e) => {
                toast_error(cx, error_text(&e));
                done(false, cx);
            }
        });
    })
    .detach();
}

/// Turn sharing (listening for other devices) on or off.
pub fn set_sharing_on(cx: &mut App, on: bool) {
    peer_call(cx, move |e| async move { e.peer_set_enabled(on).await }, |_, _| {});
}

/// Save the whole share list.
pub fn save_shares(cx: &mut App, shares: Vec<Share>, done: impl FnOnce(bool, &mut App) + 'static) {
    peer_call(cx, move |e| async move { e.peer_set_shares(shares).await }, done);
}

/// Show a dialog above the open one (which comes back when it closes),
/// instead of queueing it behind. `open` opens it with `open_dialog`.
pub fn open_on_top(cx: &mut App, open: impl FnOnce(&mut App)) {
    let before = crate::state::ui(cx).dialog_queue.len();
    open(cx);
    if crate::state::ui(cx).dialog_queue.len() > before {
        crate::state::update_ui(cx, |u| {
            if let Some(v) = u.dialog_queue.pop() {
                if let Some(cur) = u.dialog.take() {
                    u.dialog_queue.insert(0, cur);
                }
                u.dialog = Some(v);
            }
        });
    }
}

/// Close the dialog `id` (after async work it may no longer be on top).
pub fn close_dialog_of(cx: &mut App, id: gpui::EntityId) {
    if crate::state::ui(cx).dialog.as_ref().is_some_and(|v| v.entity_id() == id) {
        crate::state::close_dialog(cx);
    } else {
        crate::state::update_ui(cx, |u| u.dialog_queue.retain(|v| v.entity_id() != id));
    }
}

/// Focus a dialog the first time it renders (on `first`, or its own
/// handle), and again when it comes back from under another dialog.
pub fn dialog_focus(focus: &gpui::FocusHandle, focused: &mut bool, first: Option<&gpui::Entity<crate::ui::text_input::TextInput>>, window: &mut Window, cx: &mut App) {
    if !*focused {
        *focused = true;
        match first {
            Some(input) => {
                let h = gpui::Focusable::focus_handle(input.read(cx), cx);
                window.focus(&h, cx);
            }
            None => window.focus(focus, cx),
        }
    } else if !focus.contains_focused(window, cx) {
        window.focus(focus, cx);
    }
}

/// Stop sharing one folder, confirming first when devices are using it.
/// `done` runs once it stopped.
pub fn stop_sharing(cx: &mut App, share: Share, done: impl Fn(&mut App) + 'static) {
    let Some(status) = peer(cx) else { return };
    let busy: Vec<String> = status
        .trusted
        .iter()
        .filter(|t| is_connected(&t.id, cx) && share.devices.as_ref().is_none_or(|d| d.contains(&t.id)))
        .map(|t| t.name.clone())
        .collect();
    let done = Rc::new(done);
    let name = share.name.clone();
    let go = Rc::new(move |cx: &mut App| {
        let Some(status) = peer(cx) else { return };
        let rest: Vec<Share> = status.shares.into_iter().filter(|s| s.name != name).collect();
        let (name, done) = (name.clone(), done.clone());
        save_shares(cx, rest, move |ok, cx| {
            if ok {
                toast(cx, format!("Stopped sharing “{name}”"));
                done(cx);
            }
        });
    });
    if busy.is_empty() {
        go(cx);
    } else {
        let msg = format!(
            "{} {} connected right now and will lose access to “{}”.",
            busy.join(", "),
            if busy.len() == 1 { "is" } else { "are" },
            share.name
        );
        open_on_top(cx, move |cx| confirm(cx, "Stop sharing?", msg, "Stop sharing", true, move |_, cx| go(cx)));
    }
}

/// Compare OS paths: no trailing separator, `\` as `/`, Windows paths case-insensitive.
pub fn norm_path(p: &str) -> String {
    let s = p.trim_end_matches(['/', '\\']).replace('\\', "/");
    let b = s.as_bytes();
    if (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':') || s.starts_with("//") {
        s.to_lowercase()
    } else {
        s
    }
}

/// OS path of a `file://` URI.
pub fn local_path_of(uri: &str) -> Option<String> {
    let loc = Location::parse(uri).ok()?;
    loc.local_path().map(|p| p.to_string_lossy().into_owned())
}

/// `file://` URI of an OS path.
pub fn path_to_file_uri(p: &std::path::Path) -> String {
    Location::local(p).uri()
}

/// The share for the local folder at `uri`, if it is shared.
pub fn share_of(uri: &str, status: Option<&PeerStatus>) -> Option<Share> {
    let status = status?;
    if !uri.starts_with("file://") {
        return None;
    }
    let p = norm_path(&local_path_of(uri)?);
    status.shares.iter().find(|s| norm_path(&s.path.to_string_lossy()) == p).cloned()
}

/// Whether the local folder at `uri` is shared (for marking rows).
#[allow(dead_code)]
/// Whether this device shares any folder (rows skip `is_shared` otherwise).
pub fn has_shares(cx: &App) -> bool {
    AppState::get(cx).devices.read(cx).peer.as_ref().is_some_and(|p| !p.shares.is_empty())
}

pub fn is_shared(uri: &str, cx: &App) -> bool {
    let d = AppState::get(cx).devices.read(cx);
    d.peer.as_ref().is_some_and(|p| !p.shares.is_empty()) && share_of(uri, d.peer.as_ref()).is_some()
}

fn encode_component(s: &str) -> String {
    percent_encoding::utf8_percent_encode(s, percent_encoding::NON_ALPHANUMERIC).to_string()
}

/// What another device types (or pastes) to open a share of this one.
pub fn share_link(share_name: &str, status: &PeerStatus) -> String {
    format!("peer://{}/{}/", status.device_id, encode_component(share_name))
}

/// A share name not taken yet: "Photos", "Photos 2", …
pub fn unique_name(base: &str, except: Option<&str>, status: Option<&PeerStatus>) -> String {
    let taken: HashSet<String> = status
        .map(|s| s.shares.iter().filter(|s| Some(s.name.as_str()) != except).map(|s| s.name.to_lowercase()).collect())
        .unwrap_or_default();
    let clean: String = base.chars().filter(|c| !r#"\/:*?"<>|"#.contains(*c)).collect();
    let clean = match clean.trim() {
        "" => "Shared".to_string(),
        c => c.to_string(),
    };
    if !taken.contains(&clean.to_lowercase()) {
        return clean;
    }
    (2..).map(|i| format!("{clean} {i}")).find(|n| !taken.contains(&n.to_lowercase())).unwrap()
}

/// "All my devices", "hpc", "hpc and laptop", "hpc and 2 others", "No devices".
pub fn audience_label(share: &Share, status: &PeerStatus) -> String {
    let Some(ids) = &share.devices else { return "All my devices".into() };
    let names: Vec<String> =
        ids.iter().map(|id| status.trusted.iter().find(|t| &t.id == id).map(|t| t.name.clone()).unwrap_or_else(|| "a removed device".into())).collect();
    match names.len() {
        0 => "No devices".into(),
        1 => names[0].clone(),
        2 => format!("{} and {}", names[0], names[1]),
        n => format!("{} and {} others", names[0], n - 1),
    }
}

pub fn copy_text(cx: &mut App, text: &str, what: &str) {
    cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()));
    toast(cx, format!("{what} copied"));
}

/// The peer service of a discovered device, if it runs Cross Explore.
pub fn peer_service(d: &Device) -> Option<&cx_discovery::Service> {
    d.services.iter().find(|s| s.scheme == Scheme::Peer)
}

/// `peer://<id>/` → `<id>`.
pub fn peer_uri_id(uri: &str) -> &str {
    uri.strip_prefix("peer://").unwrap_or(uri).trim_end_matches('/')
}

/// Devices worth showing: everything except this machine, online first.
pub fn nearby(list: &[Device]) -> Vec<Device> {
    let mut v: Vec<Device> = list.iter().filter(|d| !d.tailnet.as_ref().is_some_and(|t| t.is_self)).cloned().collect();
    let online = |d: &Device| d.tailnet.as_ref().is_none_or(|t| t.online);
    v.sort_by(|a, b| online(b).cmp(&online(a)).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    v
}

/// Nearby devices running Cross Explore.
pub fn nearby_peers(cx: &App) -> Vec<Device> {
    nearby(&AppState::get(cx).devices.read(cx).list).into_iter().filter(|d| peer_service(d).is_some()).collect()
}

/// What to type to pair with a discovered device: its name or address.
pub fn pair_address(d: &Device) -> String {
    let host = d.hostname.clone().or_else(|| d.addresses.first().map(|a| a.to_string())).unwrap_or_else(|| d.name.clone());
    match peer_service(d) {
        Some(s) if s.port != 0 && s.port != cx_engine::PEER_PORT && !host.contains(':') => format!("{host}:{}", s.port),
        _ => host,
    }
}

fn seen_peer<'a>(id: &str, list: &'a [Device]) -> Option<&'a Device> {
    list.iter().find(|d| d.services.iter().any(|s| s.scheme == Scheme::Peer && peer_uri_id(&s.uri) == id))
}

/// Icon kind for a paired device: from discovery when it's around, else its OS.
pub fn peer_kind(id: &str, os: &str, list: &[Device]) -> DeviceKind {
    if let Some(d) = seen_peer(id, list) {
        return d.kind;
    }
    let o = os.to_lowercase();
    if o.contains("mac") {
        DeviceKind::Mac
    } else if o.contains("win") {
        DeviceKind::Pc
    } else if o.contains("android") || o.contains("ios") {
        DeviceKind::Phone
    } else if o.contains("linux") {
        DeviceKind::Linux
    } else {
        DeviceKind::Unknown
    }
}

/// Whether a paired device is reachable: connected, or online per discovery.
pub fn peer_online(id: &str, list: &[Device], cx: &App) -> Option<bool> {
    if is_connected(id, cx) {
        return Some(true);
    }
    let d = seen_peer(id, list)?;
    Some(d.tailnet.as_ref().is_none_or(|t| t.online))
}

/// "Windows", "macOS", "Linux"… as people write them.
pub fn os_label(os: &str) -> String {
    let o = os.to_lowercase();
    if o.starts_with("mac") {
        "macOS".into()
    } else if o.starts_with("win") {
        "Windows".into()
    } else if o == "ios" {
        "iOS".into()
    } else {
        let mut c = o.chars();
        c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
    }
}

/// The local folder and item a peer path ("/Share/a/b.txt") points at.
pub fn local_target(path: Option<&str>, status: Option<&PeerStatus>) -> Option<(String, String)> {
    let (path, status) = (path?, status?);
    let segs: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    let share = status.shares.iter().find(|s| Some(&s.name.as_str()) == segs.first())?;
    let base = path_to_file_uri(&share.path);
    let rest = &segs[1..];
    let Some((last, dirs)) = rest.split_last() else { return Some((base, String::new())) };
    let dir = dirs.iter().fold(base, |d, seg| child_uri(&d, seg));
    Some((dir, last.to_string()))
}

/// A local date as people read it.
pub fn local_date(ms: i64) -> String {
    use chrono::TimeZone;
    chrono::Local.timestamp_millis_opt(ms).single().map(|d| d.format("%x").to_string()).unwrap_or_default()
}

/// "just now", "5 min ago", "3 h ago", "Yesterday", or a date.
pub fn ago(ms: i64, now: i64) -> String {
    let s = ((now - ms) as f64 / 1000.).round().max(0.) as i64;
    if s < 45 {
        "just now".into()
    } else if s < 3600 {
        format!("{} min ago", ((s as f64 / 60.).round() as i64).max(1))
    } else if s < 86400 {
        format!("{} h ago", (s as f64 / 3600.).round() as i64)
    } else if s < 2 * 86400 {
        "Yesterday".into()
    } else {
        local_date(ms)
    }
}

/// One readable line of activity.
#[derive(Clone)]
pub struct ActivityItem {
    pub time: i64,
    pub device_id: String,
    pub device: String,
    pub verb: String,
    /// Peer path ("/Share/a/b"), when the action had one.
    pub path: Option<String>,
    pub ok: bool,
    pub error: Option<String>,
    /// How many raw records this line stands for (repeated browsing).
    pub count: usize,
}

const NOISE: &[&str] = &["stat", "watch", "freeSpace", "hash", "listShares"];

/// Past tense for what happened, and the plain verb for "couldn't …".
fn verbs(op: &str) -> Option<(&'static str, &'static str)> {
    Some(match op {
        "list" => ("Browsed", "browse"),
        "read" => ("Opened", "open"),
        "write" => ("Saved", "save"),
        "createDir" => ("Created folder", "create a folder in"),
        "move" => ("Moved", "move"),
        "remove" => ("Deleted", "delete"),
        "trash" => ("Moved to trash", "move to trash"),
        "copy" => ("Copied", "copy"),
        "setModified" => ("Updated", "update"),
        "offer" => ("Sent you files", "send you files"),
        "pair" => ("Paired", "pair"),
        _ => return None,
    })
}

/// Turn raw audit records (newest first) into readable lines: lookups that
/// only feed a listing are dropped, and repeats of the same action on the
/// same path by the same device within a few minutes collapse into one.
pub fn summarize(records: &[AuditRecord], limit: usize) -> Vec<ActivityItem> {
    let mut out: Vec<ActivityItem> = Vec::new();
    for r in records {
        if NOISE.contains(&r.op.as_str()) && r.ok {
            continue;
        }
        let verb = match verbs(&r.op) {
            Some((past, base)) => {
                if r.ok {
                    past.to_string()
                } else {
                    format!("Couldn't {base}")
                }
            }
            None if r.ok => r.op.clone(),
            None => format!("Couldn't {}", r.op),
        };
        if let Some(prev) = out.last_mut() {
            if prev.device_id == r.device_id && prev.verb == verb && prev.path == r.path && prev.ok == r.ok && prev.time - r.time < 5 * 60_000 {
                prev.count += 1;
                continue;
            }
        }
        out.push(ActivityItem {
            time: r.time,
            device_id: r.device_id.clone(),
            device: r.name.clone(),
            verb,
            path: r.path.clone(),
            ok: r.ok,
            error: r.error.clone(),
            count: 1,
        });
        if out.len() >= limit {
            break;
        }
    }
    out
}

// =====================================================================
// Small styled pieces shared with the dialogs
// =====================================================================

/// The rounded accent tile a device icon sits in.
pub fn device_tile(kind: DeviceKind, tile: f32, size: f32, cx: &App) -> Div {
    let t = *Theme::get(cx);
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(tile))
        .rounded(px(if tile >= 36. { 10. } else { 8. }))
        .bg(t.accent_soft)
        .child(icon(device_icon(kind), px(size), t.accent))
}

/// A 28px icon button (`.ibtn`).
pub fn ibtn(id: impl Into<ElementId>, i: Icon, size: f32, danger: bool, cx: &App) -> Stateful<Div> {
    let t = *Theme::get(cx);
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(28.))
        .rounded(px(6.))
        .text_color(t.text2)
        .cursor_pointer()
        .hover(move |s| s.bg(t.pressed).text_color(if danger { t.danger } else { t.text }))
        .child(icon(i, px(size), t.text2))
}

/// A `.btn` with an optional icon.
pub fn icon_text_button(id: impl Into<ElementId>, i: Option<Icon>, label: impl Into<SharedString>, primary: bool, cx: &App) -> Stateful<Div> {
    let t = *Theme::get(cx);
    let fg = if primary { t.accent_text } else { t.text };
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(6.))
        .h(px(32.))
        .px(px(14.))
        .rounded(px(6.))
        .text_size(px(13.))
        .text_color(fg)
        .cursor_pointer()
        .when(primary, |d| d.bg(t.accent).hover(|s| s.opacity(0.92)))
        .when(!primary, |d| d.bg(t.layer2).border_1().border_color(t.stroke_strong).hover(move |s| s.bg(t.hover)))
        .when_some(i, |d, i| d.child(icon(i, px(14.), fg)))
        .child(label.into())
}

/// A rounded chip (`.chip`).
pub fn chip(id: impl Into<ElementId>, cx: &App) -> Stateful<Div> {
    let t = *Theme::get(cx);
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(6.))
        .h(px(28.))
        .pl(px(8.))
        .pr(px(10.))
        .rounded(px(14.))
        .bg(t.hover)
        .text_size(px(12.5))
        .text_color(t.text)
        .cursor_pointer()
        .hover(move |s| s.bg(t.accent_soft).text_color(t.accent))
}

fn live_soft(t: &Theme) -> Hsla {
    with_alpha(t.live, 0.18)
}

// =====================================================================
// The page
// =====================================================================

#[derive(Clone, Copy, PartialEq)]
enum Load {
    Loading,
    Ok,
    Error,
}

struct Inbound {
    state: Load,
    shares: Vec<Entry>,
    error: Option<String>,
}

/// Element-local state of the Sharing page.
pub struct SharingPage {
    /// Each paired device's share list ("Shared with you").
    inbound: HashMap<String, Inbound>,
    /// This device's pairing code, shown for 2 minutes.
    code: Option<String>,
    code_seq: u64,
    /// Still asking the peer service whether it is up.
    checking: bool,
    /// A clock for "5 min ago".
    now: i64,
    last_peer: Option<PeerStatus>,
    /// When the extras were last asked for. Connections changing re-emit
    /// an identical status, so device updates refresh them, throttled.
    extras_at: i64,
    _subs: Vec<Subscription>,
    _clock: Task<()>,
}

impl SharingPage {
    fn new(cx: &mut Context<Self>) -> SharingPage {
        let devices = AppState::get(cx).devices.clone();
        if cx.try_global::<PeerExtras>().is_none() {
            cx.set_global(PeerExtras::default());
        }
        let subs = vec![
            cx.observe(&devices, |this, _, cx| {
                this.sync(cx);
                cx.notify();
            }),
            cx.observe_global::<PeerExtras>(|_, cx| cx.notify()),
        ];
        let clock = cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(30)).await;
            if this
                .update(cx, |p, cx| {
                    p.now = now_ms();
                    p.extras_at = p.now;
                    refresh_extras(cx);
                    cx.notify();
                })
                .is_err()
            {
                break;
            }
        });
        let has_peer = devices.read(cx).peer.is_some();
        let mut page = SharingPage {
            inbound: HashMap::new(),
            code: None,
            code_seq: 0,
            checking: !has_peer,
            now: now_ms(),
            last_peer: None,
            extras_at: now_ms(),
            _subs: subs,
            _clock: clock,
        };
        if !has_peer {
            let this = cx.weak_entity();
            refresh_peer(cx, 8, move |_, cx| {
                let _ = this.update(cx, |p, cx| {
                    p.checking = false;
                    cx.notify();
                });
            });
        }
        page.sync(cx);
        page
    }

    /// React to a new peer status: list newly paired devices once, and
    /// refresh the extras (connections, activity).
    fn sync(&mut self, cx: &mut Context<Self>) {
        let status = peer(cx);
        let now = now_ms();
        if status.is_some() && (status != self.last_peer || now - self.extras_at > 3000) {
            self.extras_at = now;
            refresh_extras(cx);
        }
        if status != self.last_peer {
            self.last_peer = status.clone();
            if status.is_some() {
                self.checking = false;
            }
        }
        if let Some(s) = status {
            for t in &s.trusted {
                if !self.inbound.contains_key(&t.id) {
                    self.load_inbound(t.id.clone(), cx);
                }
            }
        }
    }

    fn load_inbound(&mut self, id: String, cx: &mut Context<Self>) {
        let prev = self.inbound.remove(&id).map(|i| i.shares).unwrap_or_default();
        self.inbound.insert(id.clone(), Inbound { state: Load::Loading, shares: prev, error: None });
        cx.notify();
        let uri = format!("peer://{id}/");
        let fut = backend::run(cx, move |e| async move {
            let mut got: Vec<Entry> = Vec::new();
            let r = tokio::time::timeout(
                Duration::from_secs(12),
                e.list_dir(&uri, |ev| {
                    if let ListEvent::Batch { entries } = ev {
                        got.extend(entries);
                    }
                    true
                }),
            )
            .await;
            match r {
                Ok(Ok(_)) => {
                    got.sort_by_key(|e| e.name.to_lowercase());
                    Ok(got)
                }
                Ok(Err(e)) => Err(error_text(&e)),
                Err(_) => Err("Not reachable right now".to_string()),
            }
        });
        cx.spawn(async move |this, cx| {
            let r = fut.await;
            let _ = this.update(cx, |p, cx| {
                let entry = match r {
                    Ok(shares) => Inbound { state: Load::Ok, shares, error: None },
                    Err(e) => Inbound { state: Load::Error, shares: vec![], error: Some(e) },
                };
                // Forgotten meanwhile: don't bring it back.
                if p.inbound.contains_key(&id) {
                    p.inbound.insert(id, entry);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn refresh_all(&mut self, cx: &mut Context<Self>) {
        if let Some(s) = peer(cx) {
            for t in &s.trusted {
                self.load_inbound(t.id.clone(), cx);
            }
        }
        refresh_extras(cx);
        let d = AppState::get(cx).devices.clone();
        d.update(cx, |d, cx| d.scan(cx));
    }

    fn show_code(&mut self, cx: &mut Context<Self>) {
        let fut = backend::run(cx, |e| async move { e.peer_pair_code().await });
        cx.spawn(async move |this, cx| {
            let r = fut.await;
            let _ = this.update(cx, |p, cx| match r {
                Ok(code) => {
                    p.code = Some(code);
                    p.code_seq += 1;
                    let seq = p.code_seq;
                    cx.notify();
                    cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(Duration::from_secs(120)).await;
                        let _ = this.update(cx, |p, cx| {
                            if p.code_seq == seq {
                                p.code = None;
                                cx.notify();
                            }
                        });
                    })
                    .detach();
                }
                Err(e) => toast_error(cx, error_text(&e)),
            });
        })
        .detach();
    }
}

/// Open a folder in this tab, or a new one with Cmd/Ctrl.
fn open_uri(tab_id: u64, uri: String, new_tab: bool, cx: &mut App) {
    ws(cx).update(cx, |w, cx| {
        if new_tab {
            w.new_tab(Some(uri), false, cx);
        } else {
            w.navigate(tab_id, &uri, None, cx);
        }
    });
}

fn wants_new_tab(e: &ClickEvent, cx: &App) -> bool {
    e.modifiers().secondary(cx)
}

/// Ask before forgetting a paired device.
fn forget(page: gpui::WeakEntity<SharingPage>, id: String, name: String, cx: &mut App) {
    let msg = format!("{name} won't be able to open your shared folders until you pair again, and you won't see its folders here.");
    confirm(cx, format!("Forget {name}?"), msg, "Forget", true, move |_, cx| {
        let (id, name, page) = (id.clone(), name.clone(), page.clone());
        let id2 = id.clone();
        peer_call(cx, move |e| async move { e.peer_forget(&id2).await }, move |ok, cx| {
            if ok {
                let _ = page.update(cx, |p, cx| {
                    p.inbound.remove(&id);
                    cx.notify();
                });
                toast(cx, format!("Forgot {name}"));
            }
        });
    });
}

/// What a paired device may open here.
fn access_of(id: &str, shares: &[Share]) -> String {
    let n = shares.iter().filter(|s| s.devices.as_ref().is_none_or(|d| d.iter().any(|x| x == id))).count();
    if shares.is_empty() {
        "Nothing shared yet".into()
    } else if n == shares.len() {
        if n == 1 {
            "Can open your shared folder".into()
        } else {
            format!("Can open all {n} shared folders")
        }
    } else if n > 0 {
        format!("Can open {n} of {} shared folders", shares.len())
    } else {
        "Can't open any shared folder".into()
    }
}

fn section(title: impl IntoElement, cx: &App) -> Div {
    let t = *Theme::get(cx);
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .mb(px(10.))
        .text_size(px(13.))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(t.text)
        .child(title)
}

fn hint(text: impl Into<SharedString>, cx: &App) -> Div {
    let t = *Theme::get(cx);
    div().mt(px(8.)).mx(px(2.)).text_size(px(12.)).text_color(t.text3).child(text.into())
}

fn table(cx: &App) -> Div {
    let t = *Theme::get(cx);
    div().flex().flex_col().rounded(px(8.)).bg(t.layer2).border_1().border_color(t.stroke).overflow_hidden()
}

fn two_lines(title: impl Into<SharedString>, sub: impl Into<SharedString>, cx: &App) -> Div {
    let t = *Theme::get(cx);
    div()
        .flex()
        .flex_col()
        .min_w_0()
        .child(div().font_weight(gpui::FontWeight::MEDIUM).truncate().child(title.into()))
        .child(div().text_size(px(11.5)).text_color(t.text3).truncate().child(sub.into()))
}

pub fn render(list: &mut FileList, window: &mut Window, cx: &mut Context<FileList>) -> AnyElement {
    let page = window.use_keyed_state(("sharing-page", list.pane), cx, |_, cx| SharingPage::new(cx));
    let tab_id = list.tab_id(cx);
    let t = *Theme::get(cx);
    let status = peer(cx);
    let devices_list = AppState::get(cx).devices.read(cx).list.clone();

    let root = div()
        .id(("sharing", list.pane))
        .flex_1()
        .min_h_0()
        .size_full()
        .overflow_y_scroll()
        .px(px(24.))
        .pt(px(16.))
        .pb(px(40.))
        .text_size(px(13.))
        .text_color(t.text)
        // The file list's background menu has nothing to do here.
        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation());

    let Some(peer) = status else {
        let checking = page.read(cx).checking;
        return root
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(8.))
                    .mt(px(80.))
                    .text_color(t.text3)
                    .when(checking, |d| d.child(spinner(24., cx)))
                    .when(!checking, |d| d.child(icon(Icon::Share, px(40.), t.text3)).child("Sharing with your devices isn't available in this build.")),
            )
            .into_any_element();
    };

    let p = page.read(cx);
    let shares = peer.shares.clone();
    let trusted = peer.trusted.clone();
    let connected: Vec<_> = trusted.iter().filter(|x| is_connected(&x.id, cx)).cloned().collect();
    let this_kind = match crate::state::platform() {
        "macos" => DeviceKind::Mac,
        "windows" => DeviceKind::Pc,
        _ => DeviceKind::Linux,
    };
    let unpaired: Vec<Device> = nearby(&devices_list)
        .into_iter()
        .filter(|d| d.services.iter().any(|s| s.scheme == Scheme::Peer && !trusted.iter().any(|x| peer_uri_id(&s.uri) == x.id)))
        .collect();
    let lines = summarize(extras(cx).map(|x| x.activity.as_slice()).unwrap_or(&[]), 40);

    let status_line = if !peer.enabled {
        "Sharing is off — your other devices can't open this device's folders.".to_string()
    } else {
        let mut parts =
            vec![if shares.is_empty() { "No folders shared yet".to_string() } else { format!("{} shared {}", shares.len(), if shares.len() == 1 { "folder" } else { "folders" }) }];
        if !connected.is_empty() {
            parts.push(format!("{} connected now", connected.iter().map(|x| x.name.as_str()).collect::<Vec<_>>().join(", ")));
        } else {
            parts.push(format!("{} paired {}", trusted.len(), if trusted.len() == 1 { "device" } else { "devices" }));
        }
        parts.join(" · ")
    };

    // ---- hero ----
    let enabled = peer.enabled;
    let hero = div()
        .flex()
        .items_center()
        .gap(px(14.))
        .px(px(18.))
        .py(px(16.))
        .rounded(px(14.))
        .border_1()
        .border_color(t.stroke)
        .map(|d| if enabled { d.bg(linear_gradient(120., linear_color_stop(t.accent_soft, 0.), linear_color_stop(t.layer2, 0.7))) } else { d.bg(t.layer2) })
        .child(
            div()
                .relative()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(52.))
                .rounded(px(14.))
                .bg(t.accent_soft)
                .child(icon(device_icon(this_kind), px(26.), t.accent))
                .child(
                    div()
                        .absolute()
                        .right(px(-2.))
                        .bottom(px(-2.))
                        .size(px(14.))
                        .rounded_full()
                        .border_2()
                        .border_color(t.layer2)
                        .bg(if enabled { t.live } else { t.text3 }),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(div().text_size(px(18.)).font_weight(gpui::FontWeight::SEMIBOLD).truncate().child(peer.name.clone()))
                .child(div().mt(px(3.)).text_size(px(12.5)).text_color(t.text2).child(status_line)),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .justify_end()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .mr(px(6.))
                        .text_size(px(12.5))
                        .text_color(t.text2)
                        .child(toggle("sharing-on", enabled, cx, move |_, _, cx| set_sharing_on(cx, !enabled)))
                        .child(if enabled { "Sharing on" } else { "Sharing off" }),
                )
                .child(
                    icon_text_button("share-folder", Some(Icon::Plus), "Share a folder…", true, cx)
                        .on_click(|_, w, cx| crate::dialogs::share::show(String::new(), w, cx)),
                )
                .child({
                    let page = page.clone();
                    div()
                        .id("sharing-refresh")
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .size(px(32.))
                        .rounded(px(6.))
                        .bg(t.layer2)
                        .border_1()
                        .border_color(t.stroke_strong)
                        .cursor_pointer()
                        .hover(move |s| s.bg(t.hover))
                        .tooltip(tooltip("Refresh"))
                        .child(icon(Icon::Reload, px(15.), t.text))
                        .on_click(move |_, _, cx| page.update(cx, |p, cx| p.refresh_all(cx)))
                }),
        );

    // ---- shared from this device ----
    let mut shared_rows = table(cx);
    for (i, sh) in shares.iter().enumerate() {
        let users: Vec<String> =
            connected.iter().filter(|x| sh.devices.as_ref().is_none_or(|d| d.contains(&x.id))).map(|x| x.name.clone()).collect();
        let group: SharedString = format!("srow-{i}").into();
        let target = local_target(Some(&format!("/{}", sh.name)), Some(&peer));
        let open_target = target.clone();
        let link = share_link(&sh.name, &peer);
        let path_text = sh.path.to_string_lossy().into_owned();
        let audience = audience_label(sh, &peer);
        let stop_share = sh.clone();
        let opts_uri = target.map(|(d, _)| d);
        shared_rows = shared_rows.child(
            div()
                .id(("srow", i))
                .group(group.clone())
                .flex()
                .items_center()
                .gap(px(12.))
                .min_h(px(52.))
                .px(px(10.))
                .py(px(6.))
                .when(i > 0, |d| d.border_t_1().border_color(t.stroke))
                .hover(move |s| s.bg(t.hover))
                .child(
                    div()
                        .id(("sname", i))
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .flex_basis(px(180.))
                        .flex_grow(1.6)
                        .min_w(px(180.))
                        .cursor_pointer()
                        .tooltip(tooltip(format!("Open {path_text}")))
                        .on_click(move |e, _, cx| {
                            if let Some((dir, _)) = open_target.clone() {
                                let nt = wants_new_tab(e, cx);
                                open_uri(tab_id, dir, nt, cx);
                            }
                        })
                        .child(
                            div().relative().flex_none().child(file_icon("", true, false, 28., cx)).child(
                                div()
                                    .absolute()
                                    .right(px(-3.))
                                    .bottom(px(-2.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .size(px(14.))
                                    .rounded_full()
                                    .bg(t.accent)
                                    .border_2()
                                    .border_color(t.layer2)
                                    .child(icon(Icon::Share, px(9.), t.accent_text)),
                            ),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .min_w_0()
                                .child(
                                    div()
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .truncate()
                                        .group_hover(group.clone(), move |s| s.text_color(t.accent).underline())
                                        .child(sh.name.clone()),
                                )
                                .child(div().text_size(px(11.5)).text_color(t.text3).truncate().child(path_text.clone())),
                        ),
                )
                .child({
                    let (fg, bg) = if sh.read_only { (t.text2, t.hover) } else { (t.accent, t.accent_soft) };
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(5.))
                        .h(px(22.))
                        .px(px(9.))
                        .rounded(px(11.))
                        .text_size(px(11.5))
                        .bg(bg)
                        .text_color(fg)
                        .child(icon(if sh.read_only { Icon::Eye } else { Icon::Rename }, px(12.), fg))
                        .child(if sh.read_only { "View only" } else { "Can edit" })
                })
                .child(
                    div()
                        .id(("aud", i))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .flex_1()
                        .min_w(px(110.))
                        .overflow_hidden()
                        .text_size(px(12.5))
                        .text_color(t.text2)
                        .tooltip(tooltip(audience.clone()))
                        .child(icon(if sh.devices.is_some() { Icon::User } else { Icon::Laptop }, px(13.), t.text2))
                        .child(div().truncate().child(audience)),
                )
                .child(div().flex_1().min_w_0().overflow_hidden().when(!users.is_empty(), |d| {
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .text_size(px(11.5))
                            .text_color(t.live)
                            .child(div().flex_none().size(px(7.)).rounded_full().bg(t.live))
                            .child(div().truncate().child(users.join(", "))),
                    )
                }))
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .gap(px(2.))
                        .opacity(0.55)
                        .group_hover(group.clone(), |s| s.opacity(1.))
                        .child(
                            ibtn(("copy-link", i), Icon::Link, 15., false, cx)
                                .tooltip(tooltip("Copy link"))
                                .on_click(move |_, _, cx| copy_text(cx, &link, "Link")),
                        )
                        .child(ibtn(("share-opts", i), Icon::Settings, 15., false, cx).tooltip(tooltip("Sharing options")).on_click(move |_, w, cx| {
                            if let Some(u) = opts_uri.clone() {
                                crate::dialogs::share::show(u, w, cx);
                            }
                        }))
                        .child(
                            ibtn(("stop-share", i), Icon::Close, 14., true, cx)
                                .tooltip(tooltip("Stop sharing"))
                                .on_click(move |_, _, cx| stop_sharing(cx, stop_share.clone(), |_| {})),
                        ),
                ),
        );
    }

    let shared_section = div()
        .id("shared-from")
        .relative()
        .mt(px(26.))
        .child(section(
            div().flex().items_center().gap(px(8.)).child("Shared from this device").child(
                div().text_color(t.text3).font_weight(gpui::FontWeight::MEDIUM).child(if shares.is_empty() { String::new() } else { shares.len().to_string() }),
            ),
            cx,
        ))
        .map(|d| {
            if shares.is_empty() {
                d.child(
                    div()
                        .id("empty-drop")
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(6.))
                        .w_full()
                        .px(px(24.))
                        .py(px(28.))
                        .rounded(px(14.))
                        .border_2()
                        .border_dashed()
                        .border_color(t.stroke_strong)
                        .text_color(t.accent)
                        .cursor_pointer()
                        .hover(move |s| s.bg(t.accent_soft).border_color(t.accent))
                        .on_click(|_, w, cx| crate::dialogs::share::show(String::new(), w, cx))
                        .child(icon(Icon::Share, px(28.), t.accent))
                        .child(div().text_color(t.text).font_weight(gpui::FontWeight::SEMIBOLD).child("Share a folder with your devices"))
                        .child(div().max_w(px(460.)).text_size(px(12.)).text_color(t.text3).text_center().child(
                            "Drop a folder here, or right-click any folder and choose Share…. Your paired devices can then browse it live, open files and save changes if you allow it.",
                        )),
                )
            } else {
                d.child(shared_rows).child(
                    div()
                        .mt(px(8.))
                        .mx(px(2.))
                        .flex()
                        .gap(px(4.))
                        .text_size(px(12.))
                        .text_color(t.text3)
                        .child("Drop folders here to share them, or right-click a folder and choose")
                        .child(div().font_weight(gpui::FontWeight::BOLD).child("Share…")),
                )
            }
        })
        .drag_over::<DraggedFiles>(move |s, _, _, _| s.bg(with_alpha(t.accent_soft, 0.85)).rounded(px(8.)))
        .on_drop(|files: &DraggedFiles, w, cx| {
            let uris: Vec<String> = files.files(cx).uris.iter().filter(|u| u.starts_with("file://")).cloned().collect();
            for u in uris {
                crate::dialogs::share::show(u, w, cx);
            }
        });

    // ---- shared with you ----
    let mut with_you = div().mt(px(26.)).child(section("Shared with you", cx));
    if trusted.is_empty() {
        with_you = with_you.child(
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .px(px(16.))
                .py(px(14.))
                .rounded(px(8.))
                .bg(t.layer2)
                .border_1()
                .border_color(t.stroke)
                .text_color(t.text2)
                .child(icon(Icon::Laptop, px(22.), t.text2))
                .child(div().flex_1().child("Pair your other devices to see the folders they share with you."))
                .child(icon_text_button("pair-empty", None, "Pair a device…", false, cx).on_click(|_, w, cx| crate::dialogs::pair::show(None, w, cx))),
        );
    } else {
        let mut cards = div().flex().flex_wrap().gap(px(10.));
        for (i, x) in trusted.iter().enumerate() {
            let st = p.inbound.get(&x.id);
            let online = peer_online(&x.id, &devices_list, cx);
            let n = st.map(|s| s.shares.len()).unwrap_or(0);
            let sub = match st.map(|s| s.state) {
                Some(Load::Loading) => "Connecting…".to_string(),
                Some(Load::Error) => "Not reachable".to_string(),
                _ if online == Some(false) => "Offline".to_string(),
                _ => format!("{n} shared {}", if n == 1 { "folder" } else { "folders" }),
            };
            let (open_id, refresh_id, pg) = (x.id.clone(), x.id.clone(), page.clone());
            let mut card = div()
                .flex()
                .flex_col()
                .gap(px(10.))
                .flex_grow(1.)
                .flex_basis(px(260.))
                .min_w(px(260.))
                .p(px(12.))
                .rounded(px(8.))
                .bg(t.layer2)
                .border_1()
                .border_color(t.stroke)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(device_tile(peer_kind(&x.id, &trusted_os(&x.id, cx), &devices_list), 36., 20., cx))
                        .child(two_lines(x.name.clone(), sub, cx).flex_1())
                        .child(ibtn(("in-open", i), Icon::Open, 14., false, cx).tooltip(tooltip(format!("Open {}", x.name))).on_click(move |e, _, cx| {
                            let nt = wants_new_tab(e, cx);
                            open_uri(tab_id, format!("peer://{open_id}/"), nt, cx)
                        }))
                        .child(
                            ibtn(("in-refresh", i), Icon::Reload, 14., false, cx)
                                .tooltip(tooltip("Refresh"))
                                .on_click(move |_, _, cx| pg.update(cx, |p, cx| p.load_inbound(refresh_id.clone(), cx))),
                        ),
                );
            match st {
                Some(s) if s.state == Load::Loading && s.shares.is_empty() => {
                    card = card.child(
                        div()
                            .flex()
                            .gap(px(6.))
                            .child(div().w(px(92.)).h(px(28.)).rounded(px(14.)).bg(t.hover))
                            .child(div().w(px(64.)).h(px(28.)).rounded(px(14.)).bg(t.hover)),
                    );
                }
                Some(s) if s.state == Load::Error => {
                    card = card.child(
                        div()
                            .id(("in-err", i))
                            .text_size(px(12.))
                            .text_color(t.text3)
                            .when_some(s.error.clone(), |d, e| d.tooltip(tooltip(e)))
                            .child("Couldn't reach it. Is it on, with Cross Explore running and sharing turned on?"),
                    );
                }
                Some(s) if !s.shares.is_empty() => {
                    let mut chips = div().flex().flex_wrap().gap(px(6.));
                    for (j, e) in s.shares.iter().enumerate() {
                        let uri = format!("peer://{}/{}/", x.id, encode_component(&e.name));
                        let tip = if e.readonly { format!("{} — view only", e.name) } else { e.name.clone() };
                        chips = chips.child(
                            chip(ElementId::NamedInteger(format!("in-chip-{i}").into(), j as u64), cx)
                                .tooltip(tooltip(tip))
                                .on_click(move |ev, _, cx| {
                                    let nt = wants_new_tab(ev, cx);
                                    open_uri(tab_id, uri.clone(), nt, cx)
                                })
                                .child(file_icon("", true, false, 16., cx))
                                .child(e.name.clone())
                                .when(e.readonly, |d| d.child(icon(Icon::Lock, px(11.), t.text2))),
                        );
                    }
                    card = card.child(chips);
                }
                Some(s) if s.state == Load::Ok => {
                    card = card.child(div().text_size(px(12.)).text_color(t.text3).child("Nothing shared with you yet."));
                }
                _ => {}
            }
            cards = cards.child(card);
        }
        with_you = with_you.child(cards);
    }
    if !unpaired.is_empty() {
        let mut row =
            div().flex().flex_wrap().items_center().gap(px(6.)).mt(px(10.)).child(div().text_size(px(12.)).text_color(t.text3).child("Nearby, not paired:"));
        for (i, d) in unpaired.iter().enumerate() {
            let addr = pair_address(d);
            row = row.child(
                chip(("nearby", i), cx)
                    .tooltip(tooltip(format!("Pair with {}", d.name)))
                    .on_click(move |_, w, cx| crate::dialogs::pair::show(Some(addr.clone()), w, cx))
                    .child(icon(device_icon(d.kind), px(14.), t.accent))
                    .child(d.name.clone()),
            );
        }
        with_you = with_you.child(row);
    }

    // ---- devices ----
    let header_btn = |id: &'static str, i: Icon, label: &'static str| {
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
            .cursor_pointer()
            .hover(move |s| s.bg(t.hover).text_color(t.text))
            .child(icon(i, px(14.), t.text2))
            .child(label)
    };
    let code_page = page.clone();
    let mut devices_section = div().mt(px(26.)).child(section(
        div().flex().flex_1().items_center().child("Devices").child(
            div()
                .flex()
                .gap(px(4.))
                .ml_auto()
                .child(header_btn("show-code", Icon::Command, "Show pairing code").on_click(move |_, _, cx| code_page.update(cx, |p, cx| p.show_code(cx))))
                .child(header_btn("pair-device", Icon::Plus, "Pair a device…").on_click(|_, w, cx| crate::dialogs::pair::show(None, w, cx))),
        ),
        cx,
    ));
    if let Some(code) = p.code.clone() {
        let pg = page.clone();
        devices_section = devices_section.child(
            div()
                .flex()
                .items_center()
                .gap(px(16.))
                .px(px(16.))
                .py(px(12.))
                .mb(px(10.))
                .rounded(px(8.))
                .bg(t.accent_soft)
                .child(div().text_size(px(26.)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(t.accent).child(code))
                .child(
                    div()
                        .flex_1()
                        .text_size(px(12.))
                        .text_color(t.text3)
                        .child("Enter this code on your other device (Pair a device… → Enter a code). It works for 2 minutes."),
                )
                .child(ibtn("hide-code", Icon::Close, 13., false, cx).on_click(move |_, _, cx| {
                    pg.update(cx, |p, cx| {
                        p.code = None;
                        cx.notify();
                    })
                })),
        );
    }
    if trusted.is_empty() {
        devices_section = devices_section.child(hint("No paired devices yet. Pair one with a 6-digit code — the devices then trust each other by key.", cx));
    } else {
        let mut rows = table(cx);
        for (i, x) in trusted.iter().enumerate() {
            let online = peer_online(&x.id, &devices_list, cx);
            let conn = is_connected(&x.id, cx);
            let os = trusted_os(&x.id, cx);
            let sub = format!("{}paired {}", if os.is_empty() { String::new() } else { format!("{} · ", os_label(&os)) }, local_date(x.added_at));
            let (state_text, fg, bg) = if conn {
                ("Connected now", t.live, live_soft(&t))
            } else if online == Some(true) {
                ("Online", t.text2, t.hover)
            } else if online == Some(false) {
                ("Offline", t.text3, t.hover)
            } else {
                ("Not seen nearby", t.text2, t.hover)
            };
            let (pg, id, name) = (page.downgrade(), x.id.clone(), x.name.clone());
            rows = rows.child(
                div()
                    .id(("drow", i))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .min_h(px(52.))
                    .px(px(10.))
                    .py(px(6.))
                    .when(i > 0, |d| d.border_t_1().border_color(t.stroke))
                    .hover(move |s| s.bg(t.hover))
                    .child(device_tile(peer_kind(&x.id, &os, &devices_list), 28., 16., cx))
                    .child(two_lines(x.name.clone(), sub, cx).flex_basis(px(140.)).flex_grow(1.4).min_w(px(140.)))
                    .child(div().flex_none().text_size(px(11.5)).px(px(9.)).py(px(2.)).rounded(px(10.)).bg(bg).text_color(fg).child(state_text))
                    .child(div().flex_1().min_w(px(120.)).text_size(px(12.)).text_color(t.text3).truncate().child(access_of(&x.id, &shares)))
                    .child(
                        ibtn(("forget", i), Icon::Trash, 14., true, cx)
                            .tooltip(tooltip(format!("Forget {}", x.name)))
                            .on_click(move |_, _, cx| forget(pg.clone(), id.clone(), name.clone(), cx)),
                    ),
            );
        }
        devices_section = devices_section.child(rows);
    }
    let auto = peer.tailnet_auto_trust;
    devices_section = devices_section.child(
        div()
            .flex()
            .items_start()
            .gap(px(12.))
            .mt(px(12.))
            .child(toggle("auto-trust", auto, cx, move |_, _, cx| {
                peer_call(cx, move |e| async move { e.peer_set_auto_trust(!auto).await }, |_, _| {});
            }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child("Trust my own devices on Tailscale automatically")
                    .child(div().text_size(px(12.)).text_color(t.text3).child("They can open folders shared with all your devices without pairing.")),
            ),
    );

    // ---- recent activity ----
    let mut activity = div().mt(px(26.)).child(section("Recent activity", cx));
    if lines.is_empty() {
        activity = activity.child(hint("Nothing yet. When your devices open or change files in your shared folders, it shows up here.", cx));
    } else {
        let mut col = div().flex().flex_col();
        for (i, a) in lines.iter().enumerate() {
            let target = local_target(a.path.as_deref(), Some(&peer));
            let os = trusted_os(&a.device_id, cx);
            let mut verb = a.verb.clone();
            if let Some(f) = verb.get(..1) {
                verb = f.to_lowercase() + &verb[1..];
            }
            let color = if a.ok { t.text2 } else { t.danger };
            let text = div()
                .id(("atext", i))
                .flex()
                .flex_1()
                .min_w_0()
                .items_baseline()
                .gap(px(4.))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_color(color)
                .when_some(a.error.clone(), |d, e| d.tooltip(tooltip(e)))
                .child(div().flex_none().font_weight(gpui::FontWeight::SEMIBOLD).text_color(if a.ok { t.text } else { t.danger }).child(a.device.clone()))
                .child(div().flex_none().child(verb))
                .when_some(a.path.clone(), |d, path| {
                    d.child(div().min_w_0().truncate().font_family(mono_font()).text_size(px(12.)).text_color(if a.ok { t.text } else { t.danger }).child(path))
                })
                .when(a.count > 1, |d| d.child(div().flex_none().text_size(px(11.)).text_color(t.text3).child(format!("×{}", a.count))))
                .when(!a.ok && a.error.is_some(), |d| d.child(div().min_w_0().truncate().text_size(px(12.)).child(format!("— {}", a.error.clone().unwrap_or_default()))));
            let full_time = chrono::DateTime::from_timestamp_millis(a.time)
                .map(|d| d.with_timezone(&chrono::Local).format("%x %X").to_string())
                .unwrap_or_default();
            col = col.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .min_h(px(36.))
                    .px(px(6.))
                    .py(px(2.))
                    .rounded(px(6.))
                    .hover(move |s| s.bg(t.hover))
                    .child(device_tile(peer_kind(&a.device_id, &os, &devices_list), 28., 14., cx))
                    .child(text)
                    .child(div().id(("when", i)).flex_none().text_size(px(11.5)).text_color(t.text3).tooltip(tooltip(full_time)).child(ago(a.time, p.now)))
                    .map(|d| match target {
                        Some((dir, name)) => d.child(ibtn(("reveal", i), Icon::Folder, 14., false, cx).tooltip(tooltip("Show in folder")).on_click(move |_, _, cx| {
                            let (dir, name) = (dir.clone(), name.clone());
                            ws(cx).update(cx, |w, cx| w.navigate(tab_id, &dir, (!name.is_empty()).then_some(name), cx));
                        })),
                        None => d.child(div().flex_none().w(px(28.))),
                    }),
            );
        }
        activity = activity.child(col);
    }

    root.child(hero).child(shared_section).child(with_you).child(devices_section).child(activity).into_any_element()
}
