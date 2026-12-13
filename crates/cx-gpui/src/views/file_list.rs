//! A pane's file list: keyboard navigation, selection, type-to-select,
//! inline rename, drag and drop, context menus, and the Details view.
//! The other views (icons, columns, gallery) render through `FileList` too,
//! so they share all the behavior here.

use crate::commands::{self, item};
use crate::file_icon::file_icon;
use crate::folder::{ItemRef, SourceKind, Status};
use crate::format::{format_date, format_size, now_ms, type_label};
use crate::icons::{icon, Icon};
use crate::settings::{Keymap, Settings, ViewMode};
use crate::sizes::Sizes;
use crate::sort::SortKey;
use crate::state::{self, MenuItem};
use crate::theme::{with_alpha, Theme};
use crate::ui::text_input::{TextInput, TextInputEvent};
use crate::workspace::{is_archive, ws, Workspace};
use gpui::{
    actions, div, prelude::*, px, uniform_list, AnyElement, App, ClickEvent, Context, Entity, FocusHandle, Focusable, KeyBinding, KeyDownEvent,
    MouseButton, MouseDownEvent, Pixels, ScrollStrategy, SharedString, Subscription, Window,
};
use std::time::{Duration, Instant};

actions!(
    file_list,
    [
        CursorUp,
        CursorDown,
        ExtendUp,
        ExtendDown,
        CursorHome,
        CursorEnd,
        ExtendHome,
        ExtendEnd,
        PageUp,
        PageDown,
        CollapseOrParent,
        ExpandOrChild,
        ClearSelection,
        ToggleCursor,
        ContextMenuKey,
    ]
);

pub fn bind_keys(cx: &mut App) {
    let ctx = Some("FileList && !TextInput");
    cx.bind_keys([
        KeyBinding::new("up", CursorUp, ctx),
        KeyBinding::new("down", CursorDown, ctx),
        KeyBinding::new("shift-up", ExtendUp, ctx),
        KeyBinding::new("shift-down", ExtendDown, ctx),
        KeyBinding::new("home", CursorHome, ctx),
        KeyBinding::new("end", CursorEnd, ctx),
        KeyBinding::new("shift-home", ExtendHome, ctx),
        KeyBinding::new("shift-end", ExtendEnd, ctx),
        KeyBinding::new("alt-up", CursorHome, ctx),
        KeyBinding::new("alt-down", CursorEnd, ctx),
        KeyBinding::new("pageup", PageUp, ctx),
        KeyBinding::new("pagedown", PageDown, ctx),
        KeyBinding::new("left", CollapseOrParent, ctx),
        KeyBinding::new("right", ExpandOrChild, ctx),
        KeyBinding::new("escape", ClearSelection, ctx),
        KeyBinding::new("insert", ToggleCursor, ctx),
        KeyBinding::new("shift-f10", ContextMenuKey, ctx),
    ]);
}

/// Files being dragged (from a list, to a folder row, a pane, the sidebar or a tab).
///
/// Every row carries one of these, so it is cheap to make: which files it
/// stands for (the row alone, or the whole selection when the row is part of
/// it) is worked out once, when a drag actually starts.
#[derive(Clone)]
pub struct DraggedFiles {
    pane: usize,
    row: ItemRef,
    files: std::rc::Rc<std::cell::OnceCell<DragFiles>>,
}

pub struct DragFiles {
    pub uris: Vec<String>,
    /// Which of `uris` are folders (for dragging out to other apps).
    pub dirs: Vec<bool>,
    pub label: SharedString,
    pub first: (String, bool, bool),
}

impl DraggedFiles {
    pub fn new(pane: usize, row: ItemRef) -> DraggedFiles {
        DraggedFiles { pane, row, files: Default::default() }
    }

    /// What is being dragged: the selection when the row is in it, else the row.
    pub fn files(&self, cx: &App) -> &DragFiles {
        self.files.get_or_init(|| {
            let w = ws(cx).read(cx);
            let t = w.panes[self.pane].active_tab();
            let row = &self.row;
            let mut items = if t.selection.contains(row.key()) { t.selected_entries(cx) } else { vec![] };
            if !items.iter().any(|e| e.key() == row.key()) {
                items = vec![row.clone()];
            }
            let uris: Vec<String> = items.iter().map(|e| t.uri_of(e, cx)).collect();
            let dirs: Vec<bool> = items.iter().map(|e| e.entry.is_dir).collect();
            let label: SharedString = if items.len() == 1 { row.entry.name.clone().into() } else { format!("{} items", items.len()).into() };
            DragFiles { uris, dirs, label, first: (row.entry.name.clone(), row.entry.is_dir, row.entry.executable) }
        })
    }
}

pub struct DragPreview(pub DraggedFiles);

impl Render for DragPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *Theme::get(cx);
        let files = self.0.files(cx);
        let (name, dir, exe) = &files.first;
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(8.))
            .py(px(4.))
            .rounded(px(6.))
            .bg(t.flyout)
            .border_1()
            .border_color(t.stroke_strong)
            .shadow_md()
            .text_size(px(12.))
            .text_color(t.text)
            .child(file_icon(name, *dir, *exe, 16., cx))
            .child(files.label.clone())
    }
}

/// Drop files on a folder: move within the same device, copy across (⌥ copies).
pub fn drop_files(d: &DraggedFiles, dest: String, window: &Window, cx: &mut App) {
    let d = d.files(cx);
    if d.uris.iter().any(|u| *u == dest || dest.starts_with(&format!("{}/", u.trim_end_matches('/')))) {
        return;
    }
    let same = |a: &str, b: &str| {
        let root = |u: &str| u.split('/').take(3).collect::<Vec<_>>().join("/");
        root(a) == root(b)
    };
    let copy = window.modifiers().alt || !d.uris.iter().all(|u| same(u, &dest));
    if d.uris.iter().all(|u| crate::format::uri_parent(u).trim_end_matches('/') == dest.trim_end_matches('/')) {
        return;
    }
    let uris = d.uris.clone();
    ws(cx).update(cx, |w, cx| w.transfer(uris, dest, !copy, cx));
}

/// Local files dragged out of the window become a native file drag (to Finder, mail…).
pub fn external_payload(d: &DraggedFiles, cx: &App) -> Option<gpui::ExternalDragPayload> {
    let d = d.files(cx);
    let paths: Vec<(std::path::PathBuf, bool)> = d
        .uris
        .iter()
        .zip(&d.dirs)
        .filter_map(|(u, dir)| url::Url::parse(u).ok().filter(|u| u.scheme() == "file").and_then(|u| u.to_file_path().ok()).map(|p| (p, *dir)))
        .collect();
    (paths.len() == d.uris.len() && !paths.is_empty()).then(|| gpui::ExternalDragPayload::Files(gpui::FileDragPaths::new(paths)))
}

/// Files dropped from another app: copy them into `dest`.
pub fn drop_external(paths: &gpui::ExternalPaths, dest: String, cx: &mut App) {
    let uris: Vec<String> = paths.paths().iter().filter_map(|p| url::Url::from_file_path(p).ok()).map(|u| u.to_string()).collect();
    if uris.is_empty() {
        return;
    }
    if uris.iter().all(|u| crate::format::uri_parent(u).trim_end_matches('/') == dest.trim_end_matches('/')) {
        return;
    }
    ws(cx).update(cx, |w, cx| w.transfer(uris, dest, false, cx));
}

/// Per-pass row context (see `FileList::row_ctx`).
pub struct RowCtx {
    pub focused: bool,
    stripes: bool,
    /// Something is cut to the clipboard (rows then check whether they are).
    cut: bool,
    pub tab: u64,
}

/// Column being resized in the Details header.
#[derive(Clone, Copy)]
pub struct ColumnResize(pub SortKey);

struct EmptyView;
impl Render for EmptyView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

pub struct FileList {
    pub pane: usize,
    pub focus: FocusHandle,
    rename: Option<(String, Entity<TextInput>, Subscription)>,
    rename_focused: bool,
    last_click: Option<(String, Instant)>,
    /// Tiles per row in the Icons view (up/down move by a whole row) and
    /// tiles per page (0: use the list's rows); set by the view when it draws.
    pub grid_cols: usize,
    pub grid_page: usize,
    _subs: Vec<Subscription>,
}

impl Focusable for FileList {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl FileList {
    pub fn new(pane: usize, cx: &mut Context<Self>) -> FileList {
        let w = ws(cx);
        let subs = vec![cx.observe(&w, |_, _, cx| cx.notify()), cx.observe(&Sizes::entity(cx), |_, _, cx| cx.notify())];
        FileList { pane, focus: cx.focus_handle(), rename: None, rename_focused: false, last_click: None, grid_cols: 1, grid_page: 0, _subs: subs }
    }

    /// The tab this list shows (the pane's active tab).
    pub fn tab_id(&self, cx: &App) -> u64 {
        ws(cx).read(cx).panes[self.pane].active
    }

    pub fn with_tab<R>(&self, cx: &App, f: impl FnOnce(&crate::workspace::Tab, &Workspace) -> R) -> R {
        let w = ws(cx).read(cx);
        f(w.panes[self.pane].active_tab(), w)
    }

    pub fn update_tab(&self, cx: &mut App, f: impl FnOnce(&mut crate::workspace::Tab, &App)) {
        let id = self.tab_id(cx);
        let pane = self.pane;
        ws(cx).update(cx, |w, cx| {
            if w.active_pane != pane && w.dual(cx) {
                w.active_pane = pane;
            }
            if let Some(t) = w.tab_mut(id) {
                f(t, cx);
            }
            cx.notify();
        });
    }

    fn activate_pane(&self, cx: &mut App) {
        let pane = self.pane;
        ws(cx).update(cx, |w, cx| {
            if w.dual(cx) && w.active_pane != pane {
                w.focus_pane(pane, cx);
            }
        });
    }

    // ---- keyboard ----

    fn step(&mut self, delta: isize, extend: bool, cx: &mut Context<Self>) {
        self.update_tab(cx, |t, cx| t.move_cursor(delta, extend, cx));
    }

    /// How far up/down moves: a whole row of tiles in the Icons view.
    fn row_step(&self, cx: &App) -> isize {
        if self.with_tab(cx, |t, _| t.view) == ViewMode::Icons {
            self.grid_cols.max(1) as isize
        } else {
            1
        }
    }

    fn page_rows(&self, cx: &App) -> isize {
        if self.grid_page > 0 && self.with_tab(cx, |t, _| t.view) == ViewMode::Icons {
            return self.grid_page as isize;
        }
        let h = self.with_tab(cx, |t, _| t.list_scroll.0.borrow().base_handle.bounds().size.height);
        ((h / Theme::get(cx).row_h) as isize - 1).max(1)
    }

    fn cursor_up(&mut self, _: &CursorUp, _: &mut Window, cx: &mut Context<Self>) {
        let n = self.row_step(cx);
        self.step(-n, false, cx)
    }
    fn cursor_down(&mut self, _: &CursorDown, _: &mut Window, cx: &mut Context<Self>) {
        let n = self.row_step(cx);
        self.step(n, false, cx)
    }
    fn extend_up(&mut self, _: &ExtendUp, _: &mut Window, cx: &mut Context<Self>) {
        let n = self.row_step(cx);
        self.step(-n, true, cx)
    }
    fn extend_down(&mut self, _: &ExtendDown, _: &mut Window, cx: &mut Context<Self>) {
        let n = self.row_step(cx);
        self.step(n, true, cx)
    }
    fn cursor_home(&mut self, _: &CursorHome, _: &mut Window, cx: &mut Context<Self>) {
        self.step(-1_000_000_000, false, cx)
    }
    fn cursor_end(&mut self, _: &CursorEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.step(1_000_000_000, false, cx)
    }
    fn extend_home(&mut self, _: &ExtendHome, _: &mut Window, cx: &mut Context<Self>) {
        self.step(-1_000_000_000, true, cx)
    }
    fn extend_end(&mut self, _: &ExtendEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.step(1_000_000_000, true, cx)
    }
    fn page_up(&mut self, _: &PageUp, _: &mut Window, cx: &mut Context<Self>) {
        let n = self.page_rows(cx);
        self.step(-n, false, cx)
    }
    fn page_down(&mut self, _: &PageDown, _: &mut Window, cx: &mut Context<Self>) {
        let n = self.page_rows(cx);
        self.step(n, false, cx)
    }

    fn collapse_or_parent(&mut self, _: &CollapseOrParent, window: &mut Window, cx: &mut Context<Self>) {
        let view = self.with_tab(cx, |t, _| t.view);
        if matches!(view, ViewMode::Icons | ViewMode::Gallery) {
            self.step(-1, false, cx);
            return;
        }
        let id = self.tab_id(cx);
        let cur = self.with_tab(cx, |t, _| t.cursor_entry(cx));
        let Some(cur) = cur else { return };
        let expanded = self.with_tab(cx, |t, _| cur.entry.is_dir && t.is_expanded(&cur, cx));
        if expanded {
            ws(cx).update(cx, |w, cx| w.toggle_expand(id, &cur, false, cx));
        } else if cur.depth > 0 {
            // Jump to the enclosing folder row.
            let parent = cur.parent.clone();
            self.update_tab(cx, |t, cx| {
                if let Some(p) = parent {
                    let key = t.visible(cx).iter().find(|e| t.uri_of(e, cx) == p).map(|e| e.key().to_string());
                    if key.is_some() {
                        t.select_only(key);
                    }
                }
            });
        } else if view == ViewMode::Columns {
            commands::run("nav.up", window, cx);
        }
    }

    fn expand_or_child(&mut self, _: &ExpandOrChild, window: &mut Window, cx: &mut Context<Self>) {
        let view = self.with_tab(cx, |t, _| t.view);
        if matches!(view, ViewMode::Icons | ViewMode::Gallery) {
            self.step(1, false, cx);
            return;
        }
        let id = self.tab_id(cx);
        let cur = self.with_tab(cx, |t, _| t.cursor_entry(cx));
        let Some(cur) = cur else { return };
        if !cur.entry.is_dir {
            return;
        }
        if view == ViewMode::Columns {
            ws(cx).update(cx, |w, cx| w.open_item(id, &cur, false, cx));
            return;
        }
        let expanded = self.with_tab(cx, |t, _| t.is_expanded(&cur, cx));
        if !expanded {
            ws(cx).update(cx, |w, cx| w.toggle_expand(id, &cur, window.modifiers().alt, cx));
        } else {
            self.step(1, false, cx);
        }
    }

    fn clear_selection(&mut self, _: &ClearSelection, _: &mut Window, cx: &mut Context<Self>) {
        let has_filter = self.with_tab(cx, |t, _| !t.filter.is_empty());
        self.update_tab(cx, |t, _| {
            if has_filter && t.selection.is_empty() {
                t.filter.clear();
            } else {
                t.selection.clear();
            }
        });
    }

    fn toggle_cursor(&mut self, _: &ToggleCursor, _: &mut Window, cx: &mut Context<Self>) {
        self.update_tab(cx, |t, cx| {
            if let Some(k) = t.cursor.clone() {
                t.toggle(&k);
                t.move_cursor(1, false, cx);
                t.selection.insert(k);
            }
        });
    }

    fn context_menu_key(&mut self, _: &ContextMenuKey, window: &mut Window, cx: &mut Context<Self>) {
        let pos = window.mouse_position();
        let has = self.with_tab(cx, |t, _| t.cursor_entry(cx).is_some());
        let items = if has { item_menu(cx) } else { background_menu(cx) };
        state::open_menu(cx, items, pos);
    }

    /// Type-to-select: letters jump to the first name starting with what was typed.
    fn on_key_down(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let m = &e.keystroke.modifiers;
        if m.control || m.platform || m.alt || m.function {
            return;
        }
        let Some(ch) = e.keystroke.key_char.clone() else { return };
        if ch.chars().count() != 1 || ch.chars().any(|c| c.is_control()) {
            return;
        }
        if Settings::get(cx).keymap == Keymap::Commander && Settings::get(cx).type_action() == "filter" {
            let p = self.pane;
            let ch2 = ch.clone();
            self.update_tab(cx, |t, _| t.filter.push_str(&ch2));
            state::update_ui(cx, |u| u.focus_filter_request = Some(p));
            return;
        }
        let now = Instant::now();
        let buf = self.with_tab(cx, |t, _| {
            let mut b = t.type_buffer.borrow_mut();
            if now.duration_since(b.1) > Duration::from_millis(900) {
                b.0.clear();
            }
            if b.0.is_empty() && ch == " " {
                return None;
            }
            b.0.push_str(&ch);
            b.1 = now;
            Some(b.0.to_lowercase())
        });
        let Some(buf) = buf else { return };
        cx.stop_propagation();
        let _ = window;
        self.update_tab(cx, |t, cx| {
            let rows = t.visible(cx);
            let hit = rows.iter().find(|e| e.entry.name.to_lowercase().starts_with(&buf)).or_else(|| {
                // Same letter again cycles through the names starting with it.
                let c = buf.chars().next()?;
                if buf.chars().all(|x| x == c) {
                    let start = t.cursor.as_ref().and_then(|k| t.index_of(k, cx)).map(|i| i + 1).unwrap_or(0);
                    rows.iter().skip(start).chain(rows.iter()).find(|e| e.entry.name.to_lowercase().starts_with(c))
                } else {
                    None
                }
            });
            if let Some(h) = hit {
                t.select_only(Some(h.key().to_string()));
            }
        });
    }

    // ---- mouse ----

    pub fn click_row(&mut self, row: &ItemRef, e: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.activate_pane(cx);
        window.focus(&self.focus, cx);
        let key = row.key().to_string();
        let m = e.modifiers();
        if e.click_count() >= 2 && !m.platform && !m.shift {
            let id = self.tab_id(cx);
            let r = row.clone();
            ws(cx).update(cx, |w, cx| w.open_item(id, &r, m.alt && (r.entry.is_dir || is_archive(&r.entry.name)), cx));
            return;
        }
        let toggle = if cfg!(target_os = "macos") { m.platform } else { m.control };
        // Clicking the name of the one selected row again starts a rename (Finder-like).
        let slow_second = self.last_click.as_ref().is_some_and(|(k, at)| *k == key && at.elapsed() > Duration::from_millis(600) && at.elapsed() < Duration::from_millis(1800));
        self.last_click = Some((key.clone(), Instant::now()));
        let only_this = self.with_tab(cx, |t, _| t.selection.len() == 1 && t.selection.contains(&key));
        self.update_tab(cx, |t, cx| {
            if m.shift {
                t.select_range(&key, toggle, cx);
            } else if toggle {
                t.toggle(&key);
            } else {
                t.select_only(Some(key.clone()));
                t.reveal_cursor.set(false);
            }
        });
        if slow_second && only_this && !m.shift && !toggle && e.click_count() == 1 {
            commands::run("file.rename", window, cx);
        }
    }

    pub fn row_mouse_down(&mut self, row: &ItemRef, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // Right click selects the row (unless it's already in the selection) and opens its menu.
        if e.button != MouseButton::Right {
            return;
        }
        cx.stop_propagation();
        self.activate_pane(cx);
        window.focus(&self.focus, cx);
        let key = row.key().to_string();
        self.update_tab(cx, |t, _| {
            if !t.selection.contains(&key) {
                t.select_only(Some(key.clone()));
                t.reveal_cursor.set(false);
            }
        });
        let items = item_menu(cx);
        state::open_menu(cx, items, e.position);
    }

    pub fn background_mouse_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.activate_pane(cx);
        window.focus(&self.focus, cx);
        if e.button == MouseButton::Right {
            self.update_tab(cx, |t, _| t.selection.clear());
            let items = background_menu(cx);
            state::open_menu(cx, items, e.position);
        } else if e.button == MouseButton::Left && !e.modifiers.shift && !e.modifiers.platform {
            self.update_tab(cx, |t, _| t.selection.clear());
        } else if e.button == MouseButton::Navigate(gpui::NavigationDirection::Back) {
            commands::run("nav.back", window, cx);
        } else if e.button == MouseButton::Navigate(gpui::NavigationDirection::Forward) {
            commands::run("nav.forward", window, cx);
        }
    }

    pub fn drag_payload(&self, row: &ItemRef) -> DraggedFiles {
        DraggedFiles::new(self.pane, row.clone())
    }

    // ---- rename ----

    fn sync_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let want = self.with_tab(cx, |t, _| t.renaming.clone());
        match (&want, &self.rename) {
            (Some(k), Some((cur, _, _))) if k == cur => {}
            (Some(k), _) => {
                let Some(row) = self.with_tab(cx, |t, _| t.source(cx).get(k).or_else(|| t.visible(cx).iter().find(|e| e.key() == k).cloned())) else {
                    self.update_tab(cx, |t, _| t.renaming = None);
                    return;
                };
                let name = row.entry.name.clone();
                let stem = crate::format::stem_range(&name, row.entry.is_dir);
                let input = cx.new(|cx| TextInput::new(cx).with_text(name));
                input.update(cx, |i, cx| i.select_range(stem, cx));
                let key = k.clone();
                let sub = cx.subscribe_in(&input, window, move |this: &mut FileList, input, e: &TextInputEvent, window, cx| match e {
                    TextInputEvent::Submit => {
                        let to = input.read(cx).text();
                        this.finish_rename(Some((key.clone(), to)), window, cx);
                    }
                    TextInputEvent::Cancel => this.finish_rename(None, window, cx),
                    TextInputEvent::Blur if this.rename_focused => {
                        let to = input.read(cx).text();
                        this.finish_rename(Some((key.clone(), to)), window, cx);
                    }
                    TextInputEvent::Focus => this.rename_focused = true,
                    _ => {}
                });
                self.rename_focused = false;
                input.update(cx, |i, cx| i.focus(window, cx));
                self.rename = Some((k.clone(), input, sub));
            }
            (None, Some(_)) => {
                self.rename = None;
            }
            (None, None) => {}
        }
    }

    fn finish_rename(&mut self, commit: Option<(String, String)>, window: &mut Window, cx: &mut Context<Self>) {
        if self.rename.is_none() {
            return;
        }
        self.rename = None;
        let id = self.tab_id(cx);
        self.update_tab(cx, |t, _| t.renaming = None);
        if let Some((key, to)) = commit {
            let to = to.trim().to_string();
            let from = self.with_tab(cx, |t, _| t.source(cx).get(&key).map(|e| e.entry.name.clone()));
            if !to.is_empty() && from.as_deref() != Some(to.as_str()) {
                ws(cx).update(cx, |w, cx| w.rename(id, &key, &to, cx));
            }
        }
        window.focus(&self.focus, cx);
    }

    pub fn rename_input(&self, key: &str) -> Option<Entity<TextInput>> {
        self.rename.as_ref().filter(|(k, _, _)| k == key).map(|(_, i, _)| i.clone())
    }

    // ---- rendering helpers shared by the views ----

    /// Background, selection and focus styling of a row or tile.
    /// What all the rows drawn in one pass share, looked up once.
    pub fn row_ctx(&self, window: &Window, cx: &App) -> RowCtx {
        let (tab, cut) = self.with_tab(cx, |tab, w| (tab.id, w.clipboard_cut && !w.clipboard.is_empty()));
        RowCtx { focused: self.focus.contains_focused(window, cx), stripes: Settings::get(cx).stripes, cut, tab }
    }

    pub fn row_colors(&self, row: &ItemRef, index: usize, window: &Window, cx: &App) -> (gpui::Hsla, Option<gpui::Hsla>, f32) {
        let ctx = self.row_ctx(window, cx);
        self.row_colors_in(&ctx, row, index, cx)
    }

    /// Background, border and opacity of a row, given the pass's `RowCtx`.
    pub fn row_colors_in(&self, ctx: &RowCtx, row: &ItemRef, index: usize, cx: &App) -> (gpui::Hsla, Option<gpui::Hsla>, f32) {
        let t = Theme::get(cx);
        self.with_tab(cx, |tab, w| {
            let key = row.key();
            let selected = tab.selection.contains(key);
            let focused = ctx.focused;
            let cursor = focused && tab.cursor.as_deref() == Some(key);
            let fresh = tab.source(cx).fresh.contains(key);
            let bg = if selected {
                if focused {
                    t.sel
                } else {
                    with_alpha(t.text, 0.08)
                }
            } else if fresh {
                t.fresh
            } else if ctx.stripes && index % 2 == 1 {
                t.zebra
            } else {
                gpui::transparent_black()
            };
            let border = cursor.then_some(if selected { t.sel_stroke } else { with_alpha(t.accent, 0.6) });
            let cut = ctx.cut && w.is_cut(&tab.uri_of(row, cx));
            (bg, border, if cut { 0.5 } else { 1. })
        })
    }

    pub fn render_details(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        let (rows, sort, scroll, outline) = self.with_tab(cx, |tab, _| {
            (tab.visible(cx), tab.source(cx).sort(), tab.list_scroll.clone(), tab.source(cx).kind != SourceKind::Home)
        });
        let cols = Settings::get(cx).details_cols;
        let n = rows.len();
        let row_h = t.row_h;
        let header = {
            // Every column has its width; Name gives way when the pane is narrow.
            // Columns are packed from the left (as in Finder and Explorer), so a
            // wide window leaves room at the end instead of stretching Name.
            let col = |key: SortKey, label: &'static str, width: f32, right: bool, cx: &mut Context<Self>| {
                let name = key == SortKey::Name;
                let active = sort.key == key;
                div()
                    .id(SharedString::from(format!("col-{label}")))
                    .relative()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .h_full()
                    .px(px(8.))
                    .w(px(width))
                    .map(|d| if name { d.flex_shrink_1().min_w(px(120.)) } else { d.flex_none() })
                    .when(right, |d| d.justify_end())
                    .text_color(if active { t.text2 } else { t.text3 })
                    .when(active, |d| d.font_weight(gpui::FontWeight::MEDIUM))
                    .hover(|s| s.text_color(t.text))
                    .cursor_pointer()
                    // A hairline after each column, like Finder's list header.
                    .child(div().absolute().right_0().top(px(6.)).bottom(px(6.)).w(px(1.)).bg(t.stroke))
                    .child(label)
                    .when(active, |d| d.child(icon(if sort.desc { Icon::ChevronDown } else { Icon::ChevronUp }, px(10.), t.text2)))
                    .on_click(cx.listener(move |_, _, _, cx| ws(cx).update(cx, |w, cx| w.sort_by(key, cx))))
                    // Drag a column's right edge to size it.
                    .child(
                        div()
                            .id(SharedString::from(format!("resize-{label}")))
                            .absolute()
                            .right(px(-3.))
                            .top_0()
                            .bottom_0()
                            .w(px(6.))
                            .cursor_col_resize()
                            .on_click(|_, _, cx| cx.stop_propagation())
                            .on_drag(ColumnResize(key), |_, _, _, cx| cx.new(|_| EmptyView)),
                    )
            };
            div()
                .flex()
                .flex_none()
                .h(px(28.))
                .mx(px(8.))
                .border_b_1()
                .border_color(t.stroke)
                .text_size(px(11.5))
                .on_drag_move(cx.listener(move |_, e: &gpui::DragMoveEvent<ColumnResize>, _, cx| {
                    let ColumnResize(key) = *e.drag(cx);
                    let left = f32::from(e.bounds.left());
                    let avail = f32::from(e.bounds.size.width);
                    let x = f32::from(e.event.position.x);
                    Settings::update(cx, |d| {
                        let c = &mut d.details_cols;
                        let fixed = c.modified + c.kind + c.size;
                        // Name as drawn: it shrinks when the pane can't fit every column.
                        let name = c.name.min(avail - fixed).max(120.);
                        let start = left
                            + match key {
                                SortKey::Name => 0.,
                                SortKey::Modified => name,
                                SortKey::Type => name + c.modified,
                                SortKey::Size => name + c.modified + c.kind,
                            };
                        let w = x - start;
                        match key {
                            SortKey::Name => c.name = w.clamp(120., (avail - fixed).max(120.)),
                            SortKey::Modified => c.modified = w.clamp(60., 400.),
                            SortKey::Type => c.kind = w.clamp(60., 400.),
                            SortKey::Size => c.size = w.clamp(60., 400.),
                        }
                    });
                }))
                .child(col(SortKey::Name, "Name", cols.name, false, cx))
                .child(col(SortKey::Modified, "Date modified", cols.modified, false, cx))
                .child(col(SortKey::Type, "Type", cols.kind, false, cx))
                .child(col(SortKey::Size, "Size", cols.size, true, cx))
        };
        let now = now_ms();
        let list = uniform_list(
            "details",
            n,
            cx.processor(move |this: &mut FileList, range: std::ops::Range<usize>, window, cx| {
                let t = *Theme::get(cx);
                let (rows, dir) = this.with_tab(cx, |tab, _| (tab.visible(cx), tab.dir_uri(cx)));
                if crate::perf::enabled() && !range.is_empty() {
                    let uri = this.with_tab(cx, |tab, _| tab.source(cx).uri.clone());
                    crate::perf::rows_shown(&uri, rows.len());
                }
                let ctx = this.row_ctx(window, cx);
                let shared = crate::views::sharing::has_shares(cx);
                range
                    .filter_map(|i| rows.get(i).cloned().map(|r| (i, r)))
                    .map(|(i, row)| this.details_row(i, row, &ctx, &dir, shared, cols, outline, now, row_h, &t, cx))
                    .collect()
            }),
        )
        .track_scroll(&scroll)
        .flex_1()
        .px(px(8.));
        // Keep the cursor row in view after keyboard moves.
        let reveal = self.with_tab(cx, |tab, _| tab.reveal_cursor.replace(false).then(|| tab.cursor.as_ref().and_then(|k| tab.index_of(k, cx))).flatten());
        if let Some(i) = reveal {
            scroll.scroll_to_item(i, ScrollStrategy::Nearest);
        }
        let handle = scroll.0.borrow().base_handle.clone();
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(header)
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .child(list)
                    .child(crate::ui::scrollbar::vertical(("details-sb", self.pane), &handle, px(0.), window, cx)),
            )
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn details_row(
        &mut self,
        i: usize,
        row: ItemRef,
        ctx: &RowCtx,
        dir: &str,
        shared: bool,
        cols: crate::settings::DetailsCols,
        outline: bool,
        now: i64,
        row_h: Pixels,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (bg, border, opacity) = self.row_colors_in(ctx, &row, i, cx);
        let e = &row.entry;
        let hidden = e.hidden;
        let is_dir = e.is_dir;
        // Only folders need their URI while drawing (sizes, outline, shares, drops).
        let uri = is_dir.then(|| row.uri.clone().unwrap_or_else(|| crate::format::child_uri(dir, &e.name)));
        let (expanded, size_text) = match &uri {
            Some(uri) => (
                self.with_tab(cx, |tab, _| tab.expanded.contains_key(uri)),
                Sizes::get(uri, cx).map(|p| if p.done { format_size(p.bytes) } else { format!("{}…", format_size(p.bytes)) }).unwrap_or_default(),
            ),
            None => (false, format_size(e.size)),
        };
        let rename = self.rename_input(row.key());
        let indent = row.depth as f32 * 16.;
        let id = ctx.tab;
        let r1 = row.clone();
        let r2 = row.clone();
        let r3 = row.clone();
        let payload = self.drag_payload(&row);
        let drop_uri = uri.clone().unwrap_or_default();
        let snippet = match (&row.snippet, row.line) {
            (Some(s), Some(l)) => Some(format!("{l}: {s}")),
            (Some(s), None) => Some(s.clone()),
            (None, _) => row.rel_path.clone(),
        };
        div()
            .id(("row", i))
            .flex()
            .items_center()
            .w_full()
            .h(row_h)
            .rounded(px(4.))
            .bg(bg)
            .border_1()
            .border_color(border.unwrap_or(gpui::transparent_black()))
            .opacity(if hidden { opacity * 0.6 } else { opacity })
            .text_size(px(13.))
            .text_color(t.text)
            .when(bg == gpui::transparent_black(), |d| d.hover(|s| s.bg(t.hover)))
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, ev, w, cx| this.row_mouse_down(&r1, ev, w, cx)))
            .on_click(cx.listener(move |this, ev, w, cx| this.click_row(&r2, ev, w, cx)))
            .on_drag(payload, move |d, _, _, cx| cx.new(|_| DragPreview(d.clone())))
            .external_drag_payload(|d: &DraggedFiles, _, cx| external_payload(d, cx))
            .when(is_dir, |d| {
                d.drag_over::<DraggedFiles>(move |s, _, _, _| s.bg(with_alpha(gpui::hsla(0.58, 0.9, 0.5, 1.), 0.25)))
                    .on_drop({
                        let u = drop_uri.clone();
                        move |files: &DraggedFiles, w, cx| drop_files(files, u.clone(), w, cx)
                    })
                    .drag_over::<gpui::ExternalPaths>(move |s, _, _, _| s.bg(with_alpha(gpui::hsla(0.58, 0.9, 0.5, 1.), 0.25)))
                    .on_drop(move |p: &gpui::ExternalPaths, _, cx| drop_external(p, drop_uri.clone(), cx))
            })
            // Name
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .w(px(cols.name))
                    .flex_shrink_1()
                    .min_w(px(120.))
                    .px(px(8.))
                    .pl(px(4. + indent))
                    .overflow_hidden()
                    .child(
                        div()
                            .id(("disc", i))
                            .flex_none()
                            .size(px(16.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(outline && is_dir, |d| {
                                d.cursor_pointer()
                                    .child(icon(if expanded { Icon::ChevronDown } else { Icon::ChevronRight }, px(12.), t.text3))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                    .on_click(cx.listener(move |_, ev: &ClickEvent, _, cx| {
                                        cx.stop_propagation();
                                        let rec = ev.modifiers().alt;
                                        let r = r3.clone();
                                        ws(cx).update(cx, |w, cx| w.toggle_expand(id, &r, rec, cx));
                                    }))
                            }),
                    )
                    .child(if shared && uri.as_deref().is_some_and(|u| crate::views::sharing::is_shared(u, cx)) {
                        crate::file_icon::shared_folder_icon(16., cx)
                    } else {
                        file_icon(&e.name, e.is_dir, e.executable, 16., cx)
                    })
                    .map(|d| match rename {
                        Some(input) => d.child(
                            div()
                                .flex()
                                .flex_1()
                                .h(row_h - px(6.))
                                .px(px(4.))
                                .items_center()
                                .rounded(px(4.))
                                .bg(t.layer2)
                                .border_1()
                                .border_color(t.accent)
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .child(input),
                        ),
                        None => d.child(div().flex_1().truncate().child(e.name.clone())).when_some(snippet, |d, s| {
                            d.child(div().flex_shrink_1().max_w(px(320.)).truncate().text_size(px(12.)).text_color(t.text3).child(s))
                        }),
                    }),
            )
            .child(div().w(px(cols.modified)).flex_none().px(px(8.)).truncate().text_color(t.text2).child(format_date(e.modified, now, false)))
            .child(div().w(px(cols.kind)).flex_none().px(px(8.)).truncate().text_color(t.text2).child(type_label(e)))
            .child(div().w(px(cols.size)).flex_none().px(px(8.)).flex().justify_end().text_color(t.text2).child(size_text))
            .into_any_element()
    }

    pub fn render_state(&self, cx: &App) -> Option<AnyElement> {
        let t = *Theme::get(cx);
        self.with_tab(cx, |tab, _| {
            let src = tab.source(cx);
            let msg: Option<(Icon, String, Option<String>)> = match src.status {
                Status::Error => Some((Icon::Warning, src.error.clone().unwrap_or_else(|| "This location couldn't be opened".into()), None)),
                Status::Loading if src.items.is_empty() => return Some(div().flex().size_full().items_center().justify_center().child(crate::ui::spinner(20., cx)).into_any_element()),
                Status::Ready if tab.visible(cx).is_empty() => Some(if !tab.filter.is_empty() {
                    (Icon::Filter, format!("Nothing matches “{}”", tab.filter), Some("Press Esc to clear the filter".into()))
                } else if src.kind == SourceKind::Search {
                    (Icon::Search, "No results".into(), None)
                } else {
                    (Icon::Folder, "This folder is empty".into(), None)
                }),
                _ => None,
            };
            let is_error = src.status == Status::Error;
            let detail = src.error_detail.clone();
            let folder_uri = src.uri.clone();
            let tab_id = tab.id;
            let action = match &detail {
                Some(cx_core::CxError::AuthRequired { .. }) => Some("Sign in…"),
                Some(cx_core::CxError::HostKeyUnknown { .. }) => Some("Review…"),
                _ => None,
            };
            msg.map(|(i, title, sub)| {
                div()
                    .flex()
                    .flex_col()
                    .size_full()
                    .items_center()
                    .justify_center()
                    .gap(px(8.))
                    .text_color(t.text2)
                    .child(icon(i, px(32.), t.text3))
                    .child(div().text_size(px(14.)).child(title))
                    .when_some(sub, |d, s| d.child(div().text_size(px(12.)).text_color(t.text3).child(s)))
                    .when(is_error, |d| {
                        d.child(
                            div()
                                .flex()
                                .gap(px(8.))
                                .mt(px(6.))
                                .when_some(action.zip(detail), |d, (label, err)| {
                                    let u = folder_uri.clone();
                                    d.child(crate::ui::button("err-action", label, crate::ui::ButtonKind::Primary, cx).on_click(move |_, _, cx| {
                                        crate::dialogs::connect::resolve_location_error(u.clone(), err.clone(), cx)
                                    }))
                                })
                                .child(
                                    crate::ui::button("err-retry", "Try again", crate::ui::ButtonKind::Secondary, cx)
                                        .on_click(move |_, _, cx| ws(cx).update(cx, |w, cx| w.reload(tab_id, cx))),
                                ),
                        )
                    })
                    .into_any_element()
            })
        })
    }
}

impl Render for FileList {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_rename(window, cx);
        let t = *Theme::get(cx);
        let view = self.with_tab(cx, |tab, _| tab.view);
        let kind = self.with_tab(cx, |tab, _| tab.source(cx).kind);
        let dir = self.with_tab(cx, |tab, _| tab.dir_uri(cx));
        let body = match kind {
            SourceKind::Home => crate::views::home::render(self, window, cx),
            SourceKind::Sharing => crate::views::sharing::render(self, window, cx),
            SourceKind::Compare => crate::views::compare::render(self, window, cx),
            // Columns keep their ancestor columns up and show the state inside the focused one.
            _ if view == ViewMode::Columns => crate::views::columns::render(self, window, cx),
            _ => match self.render_state(cx) {
                Some(s) => s,
                None => match view {
                    ViewMode::Details => self.render_details(window, cx),
                    ViewMode::Icons => crate::views::icons::render(self, window, cx),
                    ViewMode::Columns => crate::views::columns::render(self, window, cx),
                    ViewMode::Gallery => crate::views::gallery::render(self, window, cx),
                },
            },
        };
        let writable = self.with_tab(cx, |tab, _| tab.writable(cx));
        div()
            .id(("file-list", self.pane))
            .key_context("FileList")
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::cursor_up))
            .on_action(cx.listener(Self::cursor_down))
            .on_action(cx.listener(Self::extend_up))
            .on_action(cx.listener(Self::extend_down))
            .on_action(cx.listener(Self::cursor_home))
            .on_action(cx.listener(Self::cursor_end))
            .on_action(cx.listener(Self::extend_home))
            .on_action(cx.listener(Self::extend_end))
            .on_action(cx.listener(Self::page_up))
            .on_action(cx.listener(Self::page_down))
            .on_action(cx.listener(Self::collapse_or_parent))
            .on_action(cx.listener(Self::expand_or_child))
            .on_action(cx.listener(Self::clear_selection))
            .on_action(cx.listener(Self::toggle_cursor))
            .on_action(cx.listener(Self::context_menu_key))
            .on_key_down(cx.listener(Self::on_key_down))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, e, w, cx| this.background_mouse_down(e, w, cx)))
            .on_mouse_down(MouseButton::Right, cx.listener(|this, e, w, cx| this.background_mouse_down(e, w, cx)))
            .on_mouse_down(MouseButton::Navigate(gpui::NavigationDirection::Back), cx.listener(|this, e, w, cx| this.background_mouse_down(e, w, cx)))
            .on_mouse_down(MouseButton::Navigate(gpui::NavigationDirection::Forward), cx.listener(|this, e, w, cx| this.background_mouse_down(e, w, cx)))
            .when(writable, |d| {
                d.drag_over::<DraggedFiles>(move |s, _, _, _| s.bg(with_alpha(t.accent, 0.06)))
                    .on_drop({
                        let d = dir.clone();
                        move |files: &DraggedFiles, w, cx| drop_files(files, d.clone(), w, cx)
                    })
                    .drag_over::<gpui::ExternalPaths>(move |s, _, _, _| s.bg(with_alpha(t.accent, 0.06)))
                    .on_drop(move |p: &gpui::ExternalPaths, _, cx| drop_external(p, dir.clone(), cx))
            })
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .bg(t.layer)
            .child(body)
    }
}

// ---- menus ----

/// "Open With": the apps that say they handle the one selected file's type.
fn open_with_menu(cx: &App) -> Option<MenuItem> {
    if cfg!(windows) {
        return None;
    }
    let w = ws(cx);
    let w = w.read(cx);
    let tab = w.active_tab(cx);
    let targets = tab.targets(cx);
    let [one] = targets.as_slice() else { return None };
    if one.entry.is_dir {
        return None;
    }
    let uri = tab.uri_of(one, cx);
    let ext = one.entry.name.rsplit_once('.').map(|(_, e)| e.to_string()).unwrap_or_default();
    let apps = crate::apps::find_apps(ext);
    let items = if apps.is_empty() {
        vec![MenuItem::new("No apps found", |_, _| {}).enabled(false)]
    } else {
        apps.into_iter()
            .map(|a| {
                let u = uri.clone();
                MenuItem::new(a.name, move |_, cx| crate::opening::open_with(u.clone(), a.id.clone(), cx))
            })
            .collect()
    };
    Some(MenuItem::submenu("Open With", items).icon(Icon::External))
}

/// The context menu for the selected items.
pub fn item_menu(cx: &App) -> Vec<MenuItem> {
    let mut v = vec![item("file.open", cx), item("file.openTab", cx), item("file.quicklook", cx)];
    let apps: Vec<MenuItem> = crate::devapps::KNOWN.iter().filter(|a| (a.when)(cx)).map(|a| item(a.command_id, cx)).collect();
    if !apps.is_empty() {
        v.push(MenuItem::submenu("Open in", apps).icon(Icon::External));
    }
    v.extend(open_with_menu(cx));
    v.push(MenuItem::Separator);
    v.extend([item("edit.cut", cx), item("edit.copy", cx), item("edit.paste", cx), item("edit.duplicate", cx), item("file.rename", cx)]);
    v.push(MenuItem::Separator);
    v.extend([item("file.copyTo", cx), item("file.moveTo", cx)]);
    if Settings::get(cx).dual {
        v.extend([item("file.copyOther", cx), item("file.moveOther", cx)]);
    }
    v.push(MenuItem::Separator);
    v.extend([item("file.compress", cx), item("file.extract", cx), item("file.calcSize", cx), item("file.diff", cx), item("file.tags", cx)]);
    if commands::enabled("file.share", cx) {
        v.push(item("file.share", cx));
    }
    v.push(item("file.sendTo", cx));
    v.push(MenuItem::Separator);
    v.extend([item("file.copyPath", cx), item("file.reveal", cx), item("file.info", cx)]);
    v.push(MenuItem::Separator);
    if !commands::hidden("file.trash", cx) {
        v.push(item("file.trash", cx).danger());
    }
    v.push(item("file.delete", cx).danger());
    v.retain(|m| !matches!(m, MenuItem::Action { enabled: false, .. }));
    dedupe_separators(v)
}

/// The context menu for empty space in the list.
pub fn background_menu(cx: &App) -> Vec<MenuItem> {
    let mut v = vec![item("file.newFolder", cx), new_file_menu(cx), item("edit.paste", cx), MenuItem::Separator, view_menu(cx), sort_menu(cx), MenuItem::Separator];
    v.extend([item("view.hidden", cx), item("bookmark.toggle", cx), item("file.terminal", cx), item("file.copyPath", cx), item("file.reveal", cx), item("nav.reload", cx)]);
    v.retain(|m| !matches!(m, MenuItem::Action { enabled: false, .. }));
    dedupe_separators(v)
}

pub fn new_file_menu(cx: &App) -> MenuItem {
    let mk = |label: &'static str, stem: &'static str, ext: &'static str| MenuItem::new(label, move |_, cx| ws(cx).update(cx, |w, cx| w.new_file(stem, ext, cx)));
    let writable = ws(cx).read(cx).active_tab(cx).writable(cx);
    if !writable {
        return MenuItem::Separator;
    }
    MenuItem::submenu(
        "New file",
        vec![mk("Text file", "Untitled", "txt"), mk("Markdown", "Untitled", "md"), mk("HTML", "index", "html"), mk("JSON", "data", "json"), mk("Python", "script", "py"), mk("Shell script", "script", "sh")],
    )
    .icon(Icon::Plus)
}

pub fn view_menu(cx: &App) -> MenuItem {
    let cur = ws(cx).read(cx).active_tab(cx).view;
    let v = |id: &'static str, m: ViewMode| item(id, cx).checked(cur == m);
    MenuItem::submenu(
        "View",
        vec![
            v("view.icons", ViewMode::Icons),
            v("view.details", ViewMode::Details),
            v("view.columns", ViewMode::Columns),
            v("view.gallery", ViewMode::Gallery),
            MenuItem::Separator,
            item("view.preview", cx).checked(Settings::get(cx).preview_pane),
            item("view.hidden", cx).checked(Settings::get(cx).show_hidden),
            item("view.compact", cx).checked(Settings::get(cx).compact),
            item("view.stripes", cx).checked(Settings::get(cx).stripes),
        ],
    )
    .icon(Icon::View)
}

pub fn sort_menu(cx: &App) -> MenuItem {
    let sort = ws(cx).read(cx).active_tab(cx).source(cx).sort();
    let k = |label: &'static str, key: SortKey| MenuItem::new(label, move |_, cx| ws(cx).update(cx, |w, cx| w.set_sort(crate::sort::SortSpec { key, desc: false }, cx))).checked(sort.key == key);
    let d = |label: &'static str, desc: bool| MenuItem::new(label, move |_, cx| ws(cx).update(cx, |w, cx| { let mut s = w.active_tab(cx).source(cx).sort(); s.desc = desc; w.set_sort(s, cx) })).checked(sort.desc == desc);
    MenuItem::submenu(
        "Sort by",
        vec![k("Name", SortKey::Name), k("Date modified", SortKey::Modified), k("Type", SortKey::Type), k("Size", SortKey::Size), MenuItem::Separator, d("Ascending", false), d("Descending", true)],
    )
    .icon(Icon::Sort)
}

fn dedupe_separators(v: Vec<MenuItem>) -> Vec<MenuItem> {
    let mut out: Vec<MenuItem> = vec![];
    for m in v {
        let sep = matches!(m, MenuItem::Separator);
        if sep && (out.is_empty() || matches!(out.last(), Some(MenuItem::Separator))) {
            continue;
        }
        out.push(m);
    }
    while matches!(out.last(), Some(MenuItem::Separator)) {
        out.pop();
    }
    out
}
