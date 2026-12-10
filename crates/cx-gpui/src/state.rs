//! App-wide state outside the workspace: toasts, the transfer jobs and undo
//! stack, the file clipboard, nearby devices, and which overlays are open
//! (menus, dialogs, Quick Look, the palette, the transfer flyout).

use crate::backend::{self, error_text};
use crate::format::uri_name;
use cx_engine::{EngineEvent, JobView, PeerStatus, SubmitRequest};
use cx_transfer::{ConflictPolicy, Resolution, UndoOp};
use gpui::{AnyView, App, AppContext, Context, Entity, Global, Pixels, Point, SharedString, Task, Window};
use std::collections::HashSet;
use std::rc::Rc;
use std::time::Duration;

/// Handles to the app's shared entities.
#[derive(Clone)]
pub struct AppState {
    pub workspace: Entity<crate::workspace::Workspace>,
    pub toasts: Entity<Toasts>,
    pub transfers: Entity<Transfers>,
    pub devices: Entity<Devices>,
    pub ui: Entity<UiState>,
}

impl Global for AppState {}

impl AppState {
    pub fn get(cx: &App) -> &AppState {
        cx.global::<AppState>()
    }
}

pub fn toast(cx: &mut App, text: impl Into<SharedString>) {
    let t = AppState::get(cx).toasts.clone();
    t.update(cx, |t, cx| t.show(text.into(), ToastTone::Info, 4000, cx));
}

pub fn toast_error(cx: &mut App, text: impl Into<SharedString>) {
    let t = AppState::get(cx).toasts.clone();
    t.update(cx, |t, cx| t.show(text.into(), ToastTone::Error, 6000, cx));
}

// ---- toasts ----

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ToastTone {
    Info,
    Error,
}

#[derive(Clone)]
pub struct Toast {
    pub id: u64,
    pub text: SharedString,
    pub tone: ToastTone,
}

#[derive(Default)]
pub struct Toasts {
    pub list: Vec<Toast>,
    next: u64,
    tasks: Vec<Task<()>>,
}

impl Toasts {
    pub fn show(&mut self, text: SharedString, tone: ToastTone, ms: u64, cx: &mut Context<Self>) {
        self.next += 1;
        let id = self.next;
        self.list.push(Toast { id, text, tone });
        self.tasks.retain(|t| !t.is_ready());
        self.tasks.push(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(ms)).await;
            let _ = this.update(cx, |t, cx| t.dismiss(id, cx));
        }));
        cx.notify();
    }

    pub fn dismiss(&mut self, id: u64, cx: &mut Context<Self>) {
        self.list.retain(|t| t.id != id);
        cx.notify();
    }
}

// ---- transfers ----

pub struct UndoEntry {
    pub label: String,
    /// Several ops (a multi-rename) undo in reverse order.
    pub ops: Vec<UndoOp>,
}

pub fn job_title(j: &JobView) -> String {
    let (ing, ed) = match j.kind.as_str() {
        "copy" => ("Copying", "Copied"),
        "move" => ("Moving", "Moved"),
        "trash" => ("Moving to Trash", "Moved to Trash"),
        "delete" => ("Deleting", "Deleted"),
        "send" => ("Sending", "Sent"),
        "receive" => ("Receiving", "Received"),
        "extract" => ("Extracting", "Extracted"),
        "compress" => ("Compressing", "Compressed"),
        _ => ("Working", "Done"),
    };
    let what = if j.sources.len() == 1 { format!("“{}”", uri_name(&j.sources[0])) } else { format!("{} items", j.sources.len()) };
    format!("{} {what}", if j.state == "done" { ed } else { ing })
}

#[derive(Default)]
pub struct Transfers {
    /// Newest first.
    pub jobs: Vec<JobView>,
    pub undo_stack: Vec<UndoEntry>,
    pub flyout_open: bool,
    announced: HashSet<u64>,
}

impl Transfers {
    pub fn active(&self) -> impl Iterator<Item = &JobView> {
        self.jobs.iter().filter(|j| !j.is_finished())
    }

    pub fn conflicts(&self) -> impl Iterator<Item = &JobView> {
        self.jobs.iter().filter(|j| j.state == "waitingForConflict" && j.conflict.is_some())
    }

    pub fn total_speed(&self) -> f64 {
        self.active().filter(|j| j.state == "running").map(|j| j.speed).sum()
    }

    pub fn progress(&self) -> f64 {
        let total: u64 = self.active().map(|j| j.bytes_total).sum();
        if total == 0 {
            return 0.;
        }
        self.active().map(|j| j.bytes_done).sum::<u64>() as f64 / total as f64
    }

    pub fn on_job(&mut self, job: JobView, cx: &mut Context<Self>) {
        match self.jobs.iter_mut().find(|j| j.id == job.id) {
            Some(j) => *j = job.clone(),
            None => self.jobs.insert(0, job.clone()),
        }
        if job.is_finished() && self.announced.insert(job.id) {
            // Our own finished jobs refresh the polled folders they touched.
            let ws = AppState::get(cx).workspace.clone();
            let j2 = job.clone();
            ws.update(cx, |ws, cx| ws.job_finished(&j2, cx));
            if job.state == "done" {
                if let Some(op) = job.undo.clone() {
                    self.push_undo(job_title(&job), vec![op]);
                }
            }
            if let Some(first) = job.errors.first() {
                let n = job.errors.len();
                toast_error(cx, format!("{n} {} couldn't be processed: {}", if n == 1 { "item" } else { "items" }, first.message));
            } else if job.state == "failed" {
                toast_error(cx, format!("{} failed", job_title(&job)));
            }
        }
        cx.notify();
    }

    pub fn submit(&mut self, req: SubmitRequest, cx: &mut Context<Self>) -> Option<u64> {
        match backend::engine(cx).submit(req) {
            Ok(id) => Some(id),
            Err(e) => {
                toast_error(cx, error_text(&e));
                None
            }
        }
    }

    pub fn pause(&self, id: u64, cx: &App) {
        backend::engine(cx).pause(id);
    }
    pub fn resume(&self, id: u64, cx: &App) {
        backend::engine(cx).resume(id);
    }
    pub fn cancel(&self, id: u64, cx: &App) {
        backend::engine(cx).cancel(id);
    }
    pub fn resolve(&self, id: u64, conflict: u64, r: Resolution, all: bool, cx: &App) {
        backend::engine(cx).resolve(id, conflict, r, all);
    }

    pub fn clear_finished(&mut self, cx: &mut Context<Self>) {
        backend::engine(cx).clear_finished();
        self.jobs.retain(|j| !j.is_finished());
        cx.notify();
    }

    pub fn push_undo(&mut self, label: String, ops: Vec<UndoOp>) {
        if self.undo_stack.len() >= 50 {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push(UndoEntry { label, ops });
    }

    pub fn undo(&mut self, cx: &mut Context<Self>) {
        let Some(last) = self.undo_stack.pop() else {
            toast(cx, "Nothing to undo");
            return;
        };
        cx.notify();
        let label = last.label.clone();
        let ops = last.ops;
        let fut = backend::run(cx, move |e| async move {
            for op in ops.into_iter().rev() {
                e.undo(op).await?;
            }
            Ok::<_, cx_core::CxError>(())
        });
        cx.spawn(async move |_, cx| {
            let r = fut.await;
            cx.update(|cx| match r {
                Ok(()) => toast(cx, format!("Undid: {label}")),
                Err(e) => toast_error(cx, format!("Couldn't undo: {}", error_text(&e))),
            });
        })
        .detach();
    }
}

/// Submit a job (conflicts asked by default).
pub fn submit(cx: &mut App, kind: &str, sources: Vec<String>, dest: Option<String>, conflict: Option<ConflictPolicy>) -> Option<u64> {
    let mut req = SubmitRequest::new(kind, sources, dest);
    if let Some(c) = conflict {
        req = req.with_conflict(c);
    }
    let t = AppState::get(cx).transfers.clone();
    t.update(cx, |t, cx| t.submit(req, cx))
}

// ---- devices ----

#[derive(Default)]
pub struct Devices {
    pub list: Vec<cx_discovery::Device>,
    pub peer: Option<PeerStatus>,
    pub offers: Vec<cx_engine::events::IncomingOffer>,
    pub scanning: bool,
}

impl Devices {
    pub fn init(&mut self, cx: &mut Context<Self>) {
        let engine = backend::engine(cx);
        self.list = engine.devices();
        let status = backend::run(cx, |e| async move { e.peer_status().await.ok() });
        cx.spawn(async move |this, cx| {
            let s = status.await;
            let _ = this.update(cx, |d, cx| {
                d.peer = s;
                cx.notify();
            });
        })
        .detach();
    }

    pub fn scan(&mut self, cx: &mut Context<Self>) {
        backend::engine(cx).refresh_discovery();
        self.scanning = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(4)).await;
            let _ = this.update(cx, |d, cx| {
                d.scanning = false;
                cx.notify();
            });
        })
        .detach();
    }
}

/// Route one engine event to the entity that owns it.
pub fn on_engine_event(e: EngineEvent, cx: &mut App) {
    let st = AppState::get(cx).clone();
    match e {
        EngineEvent::Job { job } => st.transfers.update(cx, |t, cx| t.on_job(job, cx)),
        EngineEvent::Devices { devices } => st.devices.update(cx, |d, cx| {
            d.list = devices;
            cx.notify();
        }),
        EngineEvent::Peer { status } => st.devices.update(cx, |d, cx| {
            d.peer = Some(status);
            cx.notify();
        }),
        EngineEvent::Offer { offer } => {
            st.devices.update(cx, |d, cx| {
                d.offers.push(offer.clone());
                cx.notify();
            });
            crate::dialogs::offer::show(offer, cx);
        }
    }
}

// ---- overlays ----

pub type MenuAction = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(Clone)]
pub enum MenuItem {
    Action {
        label: SharedString,
        icon: Option<crate::icons::Icon>,
        shortcut: Option<SharedString>,
        enabled: bool,
        checked: Option<bool>,
        danger: bool,
        action: MenuAction,
    },
    Submenu {
        label: SharedString,
        icon: Option<crate::icons::Icon>,
        items: Rc<Vec<MenuItem>>,
    },
    Separator,
}

impl MenuItem {
    pub fn new(label: impl Into<SharedString>, action: impl Fn(&mut Window, &mut App) + 'static) -> MenuItem {
        MenuItem::Action { label: label.into(), icon: None, shortcut: None, enabled: true, checked: None, danger: false, action: Rc::new(action) }
    }
    pub fn icon(mut self, i: crate::icons::Icon) -> Self {
        match &mut self {
            MenuItem::Action { icon, .. } | MenuItem::Submenu { icon, .. } => *icon = Some(i),
            _ => {}
        }
        self
    }
    pub fn shortcut(mut self, s: Option<impl Into<SharedString>>) -> Self {
        if let MenuItem::Action { shortcut, .. } = &mut self {
            *shortcut = s.map(Into::into);
        }
        self
    }
    pub fn enabled(mut self, e: bool) -> Self {
        if let MenuItem::Action { enabled, .. } = &mut self {
            *enabled = e;
        }
        self
    }
    pub fn checked(mut self, c: bool) -> Self {
        if let MenuItem::Action { checked, .. } = &mut self {
            *checked = Some(c);
        }
        self
    }
    pub fn danger(mut self) -> Self {
        if let MenuItem::Action { danger, .. } = &mut self {
            *danger = true;
        }
        self
    }
    pub fn submenu(label: impl Into<SharedString>, items: Vec<MenuItem>) -> MenuItem {
        MenuItem::Submenu { label: label.into(), icon: None, items: Rc::new(items) }
    }
}

pub struct MenuState {
    pub view: Entity<crate::ui::menu::MenuView>,
    pub position: Point<Pixels>,
    /// Focus the menu on the next frame (for keyboard navigation).
    pub focus_pending: bool,
}

#[derive(Default)]
pub struct UiState {
    pub menu: Option<MenuState>,
    /// The open modal dialog, if any (one at a time, like the web UI).
    pub dialog: Option<AnyView>,
    /// Dialogs waiting behind the current one.
    pub dialog_queue: Vec<AnyView>,
    pub quicklook: bool,
    pub palette: Option<AnyView>,
    pub terminal_open: bool,
    /// Set while Settings records a shortcut (keys don't run commands).
    pub recording_keys: bool,
    /// The address bar of this pane should switch to edit mode.
    pub edit_path_request: Option<usize>,
    /// The filter box of this pane should take focus.
    pub focus_filter_request: Option<usize>,
    /// Focus the active file list on the next frame.
    pub focus_list_request: bool,
}

impl UiState {
    pub fn open_menu(&mut self, items: Vec<MenuItem>, position: Point<Pixels>, cx: &mut Context<Self>) {
        let items = Rc::new(items);
        let view = cx.new(|cx| crate::ui::menu::MenuView::new(items, false, cx));
        self.menu = Some(MenuState { view, position, focus_pending: true });
        cx.notify();
    }

    pub fn close_menu(&mut self, cx: &mut Context<Self>) {
        if self.menu.take().is_some() {
            cx.notify();
        }
    }

    pub fn open_dialog(&mut self, view: AnyView, cx: &mut Context<Self>) {
        if self.dialog.is_some() {
            self.dialog_queue.push(view);
        } else {
            self.dialog = Some(view);
        }
        self.menu = None;
        cx.notify();
    }

    pub fn close_dialog(&mut self, cx: &mut Context<Self>) {
        self.dialog = if self.dialog_queue.is_empty() { None } else { Some(self.dialog_queue.remove(0)) };
        self.focus_list_request = self.dialog.is_none();
        cx.notify();
    }
}

pub fn open_menu(cx: &mut App, items: Vec<MenuItem>, position: Point<Pixels>) {
    let ui = AppState::get(cx).ui.clone();
    ui.update(cx, |u, cx| u.open_menu(items, position, cx));
}

pub fn open_dialog(cx: &mut App, view: AnyView) {
    let ui = AppState::get(cx).ui.clone();
    ui.update(cx, |u, cx| u.open_dialog(view, cx));
}

pub fn close_dialog(cx: &mut App) {
    let ui = AppState::get(cx).ui.clone();
    ui.update(cx, |u, cx| u.close_dialog(cx));
}

pub fn ui(cx: &App) -> &UiState {
    AppState::get(cx).ui.read(cx)
}

pub fn update_ui(cx: &mut App, f: impl FnOnce(&mut UiState)) {
    let ui = AppState::get(cx).ui.clone();
    ui.update(cx, |u, cx| {
        f(u);
        cx.notify();
    });
}

pub fn platform() -> &'static str {
    if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(windows) {
        "windows"
    } else {
        "linux"
    }
}

pub fn is_mac() -> bool {
    cfg!(target_os = "macos")
}

pub fn trash_name() -> &'static str {
    if cfg!(windows) {
        "Recycle Bin"
    } else {
        "Trash"
    }
}
