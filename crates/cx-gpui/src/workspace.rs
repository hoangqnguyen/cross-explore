//! Panes, tabs, navigation history, selection and the file actions on
//! them. A port of workspace.svelte.ts.

use crate::backend::{self, error_text};
use crate::folder::{Item, ItemRef, Source, SourceKind, Status, HOME_URI};
use crate::format::{child_uri, uri_name, uri_to_path};
use crate::settings::{SavedPane, SavedTab, SavedWorkspace, Settings, ViewMode};
use crate::sort::{SortKey, SortSpec};
use crate::state::{self, toast, toast_error, AppState};
use cx_engine::JobView;
use cx_transfer::{ConflictPolicy, UndoOp};
use gpui::{App, Context, Entity, ScrollHandle, Subscription, Task, UniformListScrollHandle};
use std::cell::{Cell, Ref, RefCell};
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

pub fn is_archive(name: &str) -> bool {
    let l = name.to_lowercase();
    [".zip", ".jar", ".tar", ".tgz", ".tbz", ".tbz2", ".txz", ".tzst", ".7z", ".tar.gz", ".tar.bz2", ".tar.xz", ".tar.zst"]
        .iter()
        .any(|e| l.ends_with(e))
}

/// Where a tab was in a folder, restored when coming back to it.
#[derive(Clone, Default)]
struct Memory {
    cursor: Option<String>,
    scroll_top: f32,
}

pub struct Outline {
    pub source: Entity<Source>,
    _sub: Subscription,
}

pub struct Tab {
    pub id: u64,
    pub folder: Entity<Source>,
    _folder_sub: Subscription,
    pub history: Vec<String>,
    pub index: usize,
    pub selection: HashSet<String>,
    /// Keyboard focus row (a row key).
    pub cursor: Option<String>,
    /// Anchor for shift-click / shift-arrow range selection.
    pub anchor: Option<String>,
    pub filter: String,
    pub renaming: Option<String>,
    pub view: ViewMode,
    /// Folders expanded in place (Finder's list-view outline), by URI.
    pub expanded: HashMap<String, Outline>,
    memory: HashMap<String, Memory>,
    /// Scroll state of the list views.
    pub list_scroll: UniformListScrollHandle,
    pub grid_scroll: ScrollHandle,
    /// Scroll to the cursor on the next frame.
    pub reveal_cursor: Cell<bool>,
    /// Scroll offset to restore after navigation.
    pub restore_scroll: Cell<Option<f32>>,
    visible_cache: RefCell<Option<(VisibleKey, Arc<Vec<ItemRef>>)>>,
    /// Built on demand from the visible rows (selection and cursor lookups).
    row_index: RefCell<Option<RowIndex>>,
    index_hint: Cell<usize>,
    /// Type-to-select buffer and when it was last typed into.
    pub type_buffer: RefCell<(String, std::time::Instant)>,
}

/// A visible row in the key → position index: hashes and compares as its
/// key, so the index is looked up by `&str` without copying any key.
#[derive(Clone)]
struct RowKey(ItemRef);

impl PartialEq for RowKey {
    fn eq(&self, other: &Self) -> bool {
        self.0.key() == other.0.key()
    }
}
impl Eq for RowKey {}
impl Hash for RowKey {
    fn hash<H: Hasher>(&self, h: &mut H) {
        self.0.key().hash(h)
    }
}
impl std::borrow::Borrow<str> for RowKey {
    fn borrow(&self) -> &str {
        self.0.key()
    }
}

/// Positions of the visible rows by key, for the rows it was built from.
struct RowIndex {
    rows: Arc<Vec<ItemRef>>,
    pos: HashMap<RowKey, usize>,
}

#[derive(Clone, PartialEq)]
struct VisibleKey {
    rev: u64,
    folder: gpui::EntityId,
    filter: String,
    hidden: bool,
    outline: Vec<(String, u64)>,
}

impl Tab {
    pub fn source<'a>(&self, cx: &'a App) -> &'a Source {
        self.folder.read(cx)
    }

    pub fn title(&self, cx: &App) -> String {
        self.source(cx).name()
    }

    pub fn dir_uri(&self, cx: &App) -> String {
        self.source(cx).dir_uri()
    }

    pub fn can_back(&self) -> bool {
        self.index > 0
    }

    pub fn can_forward(&self) -> bool {
        self.index + 1 < self.history.len()
    }

    pub fn writable(&self, cx: &App) -> bool {
        let s = self.source(cx);
        s.kind == SourceKind::Folder && s.status == Status::Ready && s.caps.map(|c| c.writable).unwrap_or(true)
    }

    /// Whether deleting here can go to a Trash (remote locations delete permanently).
    pub fn can_trash(&self, cx: &App) -> bool {
        self.source(cx).caps.map(|c| c.trash).unwrap_or(true)
    }

    pub fn uri_of(&self, item: &Item, cx: &App) -> String {
        item.uri.clone().unwrap_or_else(|| child_uri(&self.dir_uri(cx), &item.entry.name))
    }

    /// Rows on screen: hidden files and the quick filter applied, with the
    /// contents of expanded folders spliced in under them (with a depth).
    pub fn visible(&self, cx: &App) -> Arc<Vec<ItemRef>> {
        let show_hidden = Settings::get(cx).show_hidden;
        let src = self.source(cx);
        let mut outline: Vec<(String, u64)> = self.expanded.iter().map(|(k, o)| (k.clone(), o.source.read(cx).revision)).collect();
        outline.sort();
        let key = VisibleKey { rev: src.revision, folder: self.folder.entity_id(), filter: self.filter.clone(), hidden: show_hidden, outline };
        if let Some((k, v)) = &*self.visible_cache.borrow() {
            if *k == key {
                return v.clone();
            }
        }
        let q = self.filter.trim().to_lowercase();
        let keep = |e: &Item| (show_hidden || !e.entry.hidden) && (q.is_empty() || contains_folded(&e.entry.name, &q));
        let rows: Arc<Vec<ItemRef>> = if self.expanded.is_empty() {
            if show_hidden && q.is_empty() {
                src.items.clone()
            } else {
                Arc::new(src.items.iter().filter(|e| keep(e)).cloned().collect())
            }
        } else {
            let mut out = Vec::new();
            let dir = src.dir_uri();
            self.walk_outline(&src.items, &dir, 0, &keep, &mut out, cx);
            Arc::new(out)
        };
        *self.visible_cache.borrow_mut() = Some((key, rows.clone()));
        rows
    }

    fn walk_outline(&self, list: &[ItemRef], dir: &str, depth: u16, keep: &dyn Fn(&Item) -> bool, out: &mut Vec<ItemRef>, cx: &App) {
        for e in list {
            let uri = e.uri.clone().unwrap_or_else(|| child_uri(dir, &e.entry.name));
            let sub = if e.entry.is_dir { self.expanded.get(&uri) } else { None };
            if !keep(e) && sub.is_none() {
                continue;
            }
            out.push(e.clone());
            if let Some(sub) = sub {
                let s = sub.source.read(cx);
                let rows: Vec<ItemRef> = s
                    .items
                    .iter()
                    .map(|c| {
                        Arc::new(Item {
                            entry: c.entry.clone(),
                            uri: Some(child_uri(&uri, &c.entry.name)),
                            parent: Some(uri.clone()),
                            depth: depth + 1,
                            rel_path: None,
                            snippet: None,
                            line: None,
                        })
                    })
                    .collect();
                self.walk_outline(&rows, &uri, depth + 1, keep, out, cx);
            }
        }
    }

    pub fn is_expanded(&self, item: &Item, cx: &App) -> bool {
        self.expanded.contains_key(&self.uri_of(item, cx))
    }

    /// The key → position index of `rows` (the current visible rows), built
    /// once per change of the rows.
    fn row_index(&self, rows: &Arc<Vec<ItemRef>>) -> Ref<'_, HashMap<RowKey, usize>> {
        let fresh = self.row_index.borrow().as_ref().is_some_and(|i| Arc::ptr_eq(&i.rows, rows));
        if !fresh {
            let mut pos = HashMap::with_capacity(rows.len());
            for (i, r) in rows.iter().enumerate() {
                pos.entry(RowKey(r.clone())).or_insert(i);
            }
            *self.row_index.borrow_mut() = Some(RowIndex { rows: rows.clone(), pos });
        }
        Ref::map(self.row_index.borrow(), |i| &i.as_ref().unwrap().pos)
    }

    /// Position of the row with `key` in `visible`, looking near the last hit first.
    pub fn index_of(&self, key: &str, cx: &App) -> Option<usize> {
        let rows = self.visible(cx);
        let h = self.index_hint.get();
        for d in 0..=8usize {
            if h + d < rows.len() && rows[h + d].key() == key {
                self.index_hint.set(h + d);
                return Some(h + d);
            }
            if d > 0 && h >= d && h - d < rows.len() && rows[h - d].key() == key {
                self.index_hint.set(h - d);
                return Some(h - d);
            }
        }
        let i = self.row_index(&rows).get(key).copied();
        if let Some(i) = i {
            self.index_hint.set(i);
        }
        i
    }

    /// The selected rows that are visible, in visible order.
    pub fn selected_entries(&self, cx: &App) -> Vec<ItemRef> {
        if self.selection.is_empty() {
            return vec![];
        }
        let rows = self.visible(cx);
        if self.selection.len() * 4 >= rows.len() {
            return rows.iter().filter(|e| self.selection.contains(e.key())).cloned().collect();
        }
        let mut at: Vec<usize> = {
            let index = self.row_index(&rows);
            self.selection.iter().filter_map(|k| index.get(k.as_str()).copied()).collect()
        };
        at.sort_unstable();
        at.into_iter().map(|i| rows[i].clone()).collect()
    }

    /// How many rows the file actions would apply to (`targets().len()`),
    /// counting no further than `cap`.
    pub fn target_count(&self, cap: usize, cx: &App) -> usize {
        if self.selection.is_empty() {
            return usize::from(self.cursor.as_ref().is_some_and(|k| self.index_of(k, cx).is_some())).min(cap);
        }
        let rows = self.visible(cx);
        let n = {
            let index = self.row_index(&rows);
            self.selection.iter().filter(|k| index.contains_key(k.as_str())).take(cap).count()
        };
        if n > 0 {
            n
        } else {
            usize::from(self.cursor.as_ref().is_some_and(|k| self.index_of(k, cx).is_some())).min(cap)
        }
    }

    pub fn cursor_entry(&self, cx: &App) -> Option<ItemRef> {
        let key = self.cursor.as_ref()?;
        let i = self.index_of(key, cx)?;
        self.visible(cx).get(i).cloned()
    }

    /// Selected entries, or the cursor row when nothing is selected.
    pub fn targets(&self, cx: &App) -> Vec<ItemRef> {
        let sel = self.selected_entries(cx);
        if !sel.is_empty() {
            return sel;
        }
        self.cursor_entry(cx).into_iter().collect()
    }

    pub fn target_uris(&self, cx: &App) -> Vec<String> {
        self.targets(cx).iter().map(|e| self.uri_of(e, cx)).collect()
    }

    // ---- selection ----

    pub fn select_only(&mut self, key: Option<String>) {
        self.selection = key.iter().cloned().collect();
        self.cursor = key.clone();
        self.anchor = key;
        self.reveal_cursor.set(true);
    }

    pub fn toggle(&mut self, key: &str) {
        if !self.selection.remove(key) {
            self.selection.insert(key.to_string());
        }
        self.cursor = Some(key.to_string());
        self.anchor = Some(key.to_string());
    }

    pub fn select_range(&mut self, to: &str, additive: bool, cx: &App) {
        let rows = self.visible(cx);
        let Some(b) = self.index_of(to, cx) else { return };
        let a = self.anchor.clone().and_then(|k| self.index_of(&k, cx));
        let (lo, hi) = match a {
            Some(a) => (a.min(b), a.max(b)),
            None => (b, b),
        };
        if !additive {
            self.selection.clear();
        }
        for r in &rows[lo..=hi] {
            self.selection.insert(r.key().to_string());
        }
        self.cursor = Some(to.to_string());
        self.reveal_cursor.set(true);
    }

    pub fn select_all(&mut self, cx: &App) {
        self.selection = self.visible(cx).iter().map(|e| e.key().to_string()).collect();
    }

    pub fn invert_selection(&mut self, cx: &App) {
        self.selection = self.visible(cx).iter().map(|e| e.key().to_string()).filter(|k| !self.selection.contains(k)).collect();
    }

    /// Total Commander's + and -: select or deselect by wildcard.
    pub fn select_pattern(&mut self, pattern: &str, select: bool, cx: &App) {
        let pats: Vec<&str> = pattern.split([';', ',']).map(str::trim).filter(|p| !p.is_empty()).collect();
        for e in self.visible(cx).iter() {
            if pats.iter().any(|p| glob_match(p, &e.entry.name)) {
                if select {
                    self.selection.insert(e.key().to_string());
                } else {
                    self.selection.remove(e.key());
                }
            }
        }
    }

    /// Move the cursor by `delta` rows (or to an end), extending the selection with shift.
    pub fn move_cursor(&mut self, delta: isize, extend: bool, cx: &App) {
        let rows = self.visible(cx);
        if rows.is_empty() {
            return;
        }
        let cur = self.cursor.clone().and_then(|k| self.index_of(&k, cx));
        let next = match cur {
            None => {
                if delta < 0 {
                    rows.len() - 1
                } else {
                    0
                }
            }
            Some(i) => (i as isize + delta).clamp(0, rows.len() as isize - 1) as usize,
        };
        let key = rows[next].key().to_string();
        if extend {
            if self.anchor.is_none() {
                self.anchor = self.cursor.clone().or(Some(key.clone()));
            }
            self.select_range(&key, false, cx);
        } else {
            self.select_only(Some(key));
        }
    }
}

/// Whether `name` contains `q` (already lowercase), ignoring case; without
/// allocating when the name is ASCII (the filter runs over every row per key).
pub fn contains_folded(name: &str, q: &str) -> bool {
    if !name.is_ascii() || !q.is_ascii() {
        return name.to_lowercase().contains(q);
    }
    let (n, q) = (name.as_bytes(), q.as_bytes());
    q.is_empty() || n.windows(q.len()).any(|w| w.iter().zip(q).all(|(a, b)| a.to_ascii_lowercase() == *b))
}

/// Case-insensitive glob: `*` and `?`.
pub fn glob_match(pattern: &str, name: &str) -> bool {
    fn rec(p: &[char], n: &[char]) -> bool {
        match (p.first(), n.first()) {
            (None, None) => true,
            (Some('*'), _) => rec(&p[1..], n) || (!n.is_empty() && rec(p, &n[1..])),
            (Some('?'), Some(_)) => rec(&p[1..], &n[1..]),
            (Some(a), Some(b)) => a == b && rec(&p[1..], &n[1..]),
            _ => false,
        }
    }
    let p: Vec<char> = pattern.to_lowercase().chars().collect();
    let n: Vec<char> = name.to_lowercase().chars().collect();
    rec(&p, &n)
}

pub struct Pane {
    pub tabs: Vec<Tab>,
    pub active: u64,
    pub closed: Vec<(String, ViewMode)>,
}

impl Pane {
    fn new() -> Pane {
        Pane { tabs: vec![], active: 0, closed: vec![] }
    }
    pub fn active_tab(&self) -> &Tab {
        self.tabs.iter().find(|t| t.id == self.active).unwrap_or(&self.tabs[0])
    }
    pub fn active_index(&self) -> usize {
        self.tabs.iter().position(|t| t.id == self.active).unwrap_or(0)
    }
}

pub struct Workspace {
    pub panes: [Pane; 2],
    pub active_pane: usize,
    pub places: Option<cx_engine::places::Places>,
    pub ready: bool,
    pub clipboard: Vec<String>,
    pub clipboard_cut: bool,
    next_tab: u64,
    _settings_sub: Option<Subscription>,
    _tasks: Vec<Task<()>>,
}

impl Workspace {
    pub fn new(cx: &mut Context<Self>) -> Workspace {
        let settings = Settings::entity(cx);
        let sub = cx.observe(&settings, |ws, _, cx| {
            ws.save_session(cx);
            cx.notify();
        });
        Workspace {
            panes: [Pane::new(), Pane::new()],
            active_pane: 0,
            places: None,
            ready: false,
            clipboard: vec![],
            clipboard_cut: false,
            next_tab: 1,
            _settings_sub: Some(sub),
            _tasks: vec![],
        }
    }

    /// Load places, then restore the last session (or open home).
    pub fn init(&mut self, start: Option<String>, cx: &mut Context<Self>) {
        // Tabs exist from the first frame (views and commands rely on one);
        // places (sidebar) arrive a moment later.
        let session = Settings::get(cx).session.clone();
        if let Some(start) = start {
            // A local folder or file (a file shows selected in its folder),
            // else a URI as given.
            if local_path_of(&start).and_then(|p| self.open_local_path(&p, cx)).is_none() {
                self.add_tab(0, &start, true, None, None, cx);
            }
        } else if let Some(s) = session.filter(|s| s.panes.iter().any(|p| !p.tabs.is_empty())) {
            self.restore(&s, cx);
        }
        if self.panes[0].tabs.is_empty() {
            self.add_tab(0, &user_home_uri(), true, None, None, cx);
        }
        if self.panes[1].tabs.is_empty() {
            let uri = self.panes[0].active_tab().folder.read(cx).uri.clone();
            self.add_tab(1, &uri, true, None, None, cx);
        }
        self.ready = true;
        let places = backend::blocking(cx, |e| e.places());
        self._tasks.push(cx.spawn(async move |this, cx| {
            let places = places.await;
            let _ = this.update(cx, |ws, cx| {
                ws.places = Some(places);
                cx.notify();
            });
        }));
    }

    pub fn dual(&self, cx: &App) -> bool {
        Settings::get(cx).dual
    }

    pub fn pane_index(&self, cx: &App) -> usize {
        if self.dual(cx) {
            self.active_pane
        } else {
            0
        }
    }

    pub fn pane(&self, cx: &App) -> &Pane {
        &self.panes[self.pane_index(cx)]
    }

    pub fn active_tab(&self, cx: &App) -> &Tab {
        self.pane(cx).active_tab()
    }

    pub fn active_tab_mut(&mut self, cx: &App) -> &mut Tab {
        let p = self.pane_index(cx);
        let id = self.panes[p].active;
        let i = self.panes[p].tabs.iter().position(|t| t.id == id).unwrap_or(0);
        &mut self.panes[p].tabs[i]
    }

    pub fn other_tab(&self, cx: &App) -> Option<&Tab> {
        if self.dual(cx) {
            Some(self.panes[1 - self.active_pane].active_tab())
        } else {
            None
        }
    }

    pub fn tab(&self, id: u64) -> Option<&Tab> {
        self.panes.iter().flat_map(|p| p.tabs.iter()).find(|t| t.id == id)
    }

    pub fn tab_mut(&mut self, id: u64) -> Option<&mut Tab> {
        self.panes.iter_mut().flat_map(|p| p.tabs.iter_mut()).find(|t| t.id == id)
    }

    pub fn pane_of(&self, id: u64) -> usize {
        if self.panes[1].tabs.iter().any(|t| t.id == id) {
            1
        } else {
            0
        }
    }

    pub fn all_tabs(&self) -> impl Iterator<Item = &Tab> {
        self.panes.iter().flat_map(|p| p.tabs.iter())
    }

    pub fn active_id(&self, cx: &App) -> u64 {
        self.active_tab(cx).id
    }

    fn is_tab_active(&self, id: u64, cx: &App) -> bool {
        let p = self.pane_of(id);
        self.panes[p].active == id && (p == 0 || self.dual(cx))
    }

    fn make_source(&mut self, uri: &str, cx: &mut Context<Self>) -> (Entity<Source>, Subscription) {
        let sort = Settings::get(cx).sort;
        let src = Source::new(uri, sort, cx);
        let sub = cx.observe(&src, |_, _, cx| cx.notify());
        (src, sub)
    }

    // ---- tabs ----

    pub fn add_tab(&mut self, pane: usize, uri: &str, activate: bool, view: Option<ViewMode>, at: Option<usize>, cx: &mut Context<Self>) -> u64 {
        let id = self.next_tab;
        self.next_tab += 1;
        let (src, sub) = self.make_source(uri, cx);
        let tab = Tab {
            id,
            folder: src,
            _folder_sub: sub,
            history: vec![uri.to_string()],
            index: 0,
            selection: HashSet::new(),
            cursor: None,
            anchor: None,
            filter: String::new(),
            renaming: None,
            view: view.unwrap_or(Settings::get(cx).default_view),
            expanded: HashMap::new(),
            memory: HashMap::new(),
            list_scroll: UniformListScrollHandle::new(),
            grid_scroll: ScrollHandle::new(),
            reveal_cursor: Cell::new(false),
            restore_scroll: Cell::new(None),
            visible_cache: RefCell::new(None),
            row_index: RefCell::new(None),
            index_hint: Cell::new(0),
            type_buffer: RefCell::new((String::new(), std::time::Instant::now())),
        };
        let p = &mut self.panes[pane];
        let at = at.unwrap_or(p.tabs.len()).min(p.tabs.len());
        p.tabs.insert(at, tab);
        let first = self.panes[pane].tabs.len() == 1;
        self.start_loading(id, false, cx);
        if activate || first {
            self.activate_tab(pane, id, cx);
        }
        self.save_session(cx);
        cx.notify();
        id
    }

    fn start_loading(&mut self, id: u64, watch_now: bool, cx: &mut Context<Self>) {
        let Some(tab) = self.tab(id) else { return };
        let src = tab.folder.clone();
        src.update(cx, |s, cx| {
            s.load(false, cx);
            if watch_now {
                s.watch(cx);
            }
        });
        // Remember folders that listed, for Home's Recent.
        let weak = src.downgrade();
        self._tasks.retain(|t| !t.is_ready());
        self._tasks.push(cx.spawn(async move |_, cx| {
            for _ in 0..200 {
                cx.background_executor().timer(std::time::Duration::from_millis(50)).await;
                let Some(s) = weak.upgrade() else { return };
                let done = cx.update(|cx| {
                    let s = s.read(cx);
                    if s.status == Status::Ready && !s.refreshing && s.kind == SourceKind::Folder {
                        let uri = s.dir_uri();
                        Settings::add_recent(cx, &uri);
                        true
                    } else {
                        s.status == Status::Error
                    }
                });
                if done {
                    return;
                }
            }
        }));
    }

    pub fn activate_tab(&mut self, pane: usize, id: u64, cx: &mut Context<Self>) {
        let prev = self.panes[pane].active;
        self.panes[pane].active = id;
        if prev != id {
            if let Some(t) = self.tab(prev) {
                // Pushed changes are cheap to keep applying; polling a hidden tab is not.
                let f = t.folder.clone();
                f.update(cx, |s, _| {
                    if s.live != Some(cx_engine::WatchMode::Live) {
                        s.unwatch();
                    }
                });
            }
        }
        if let Some(t) = self.tab(id) {
            let f = t.folder.clone();
            f.update(cx, |s, cx| {
                if s.live == Some(cx_engine::WatchMode::Live) {
                    return;
                }
                if s.status != Status::Loading && s.kind == SourceKind::Folder && prev != id {
                    s.load(true, cx);
                }
                s.watch(cx);
            });
        }
        self.update_title(cx);
        self.save_session(cx);
        cx.notify();
    }

    pub fn new_tab(&mut self, uri: Option<String>, activate: bool, cx: &mut Context<Self>) -> u64 {
        let uri = uri.unwrap_or_else(|| self.active_tab(cx).folder.read(cx).uri.clone());
        let p = self.pane_index(cx);
        let at = self.panes[p].active_index() + 1;
        self.add_tab(p, &uri, activate, None, Some(at), cx)
    }

    pub fn close_tab(&mut self, id: Option<u64>, cx: &mut Context<Self>) {
        let id = id.unwrap_or_else(|| self.active_id(cx));
        let p = self.pane_of(id);
        let Some(i) = self.panes[p].tabs.iter().position(|t| t.id == id) else { return };
        let (uri, view) = {
            let t = &self.panes[p].tabs[i];
            (t.folder.read(cx).uri.clone(), t.view)
        };
        self.panes[p].closed.push((uri, view));
        if self.panes[p].tabs.len() == 1 {
            // Closing the last tab goes home instead of leaving an empty pane.
            self.navigate(id, HOME_URI, None, cx);
            return;
        }
        let tab = self.panes[p].tabs.remove(i);
        tab.folder.update(cx, |s, _| s.dispose());
        for o in tab.expanded.values() {
            o.source.update(cx, |s, _| s.dispose());
        }
        if id == self.panes[p].active {
            let next = self.panes[p].tabs[i.min(self.panes[p].tabs.len() - 1)].id;
            self.activate_tab(p, next, cx);
        }
        self.save_session(cx);
        cx.notify();
    }

    pub fn close_others(&mut self, id: u64, only_after: bool, cx: &mut Context<Self>) {
        let p = self.pane_of(id);
        let Some(i) = self.panes[p].tabs.iter().position(|t| t.id == id) else { return };
        let ids: Vec<u64> =
            self.panes[p].tabs.iter().enumerate().filter(|(j, _)| if only_after { *j > i } else { *j != i }).map(|(_, t)| t.id).collect();
        for t in ids {
            self.close_tab(Some(t), cx);
        }
        self.activate_tab(p, id, cx);
    }

    pub fn reopen_closed(&mut self, cx: &mut Context<Self>) {
        let p = self.pane_index(cx);
        if let Some((uri, view)) = self.panes[p].closed.pop() {
            self.add_tab(p, &uri, true, Some(view), None, cx);
        }
    }

    pub fn move_tab(&mut self, id: u64, to: usize, cx: &mut Context<Self>) {
        let p = self.pane_of(id);
        let tabs = &mut self.panes[p].tabs;
        let Some(from) = tabs.iter().position(|t| t.id == id) else { return };
        let t = tabs.remove(from);
        let to = if to > from { to - 1 } else { to };
        tabs.insert(to.min(tabs.len()), t);
        self.save_session(cx);
        cx.notify();
    }

    pub fn cycle_tab(&mut self, step: isize, cx: &mut Context<Self>) {
        let p = self.pane_index(cx);
        let n = self.panes[p].tabs.len() as isize;
        let i = self.panes[p].active_index() as isize;
        let next = self.panes[p].tabs[((i + step + n) % n) as usize].id;
        self.activate_tab(p, next, cx);
    }

    // ---- navigation ----

    fn remember(&mut self, id: u64, cx: &App) {
        let Some(t) = self.tab(id) else { return };
        let uri = t.folder.read(cx).uri.clone();
        let scroll = -f32::from(t.list_scroll.0.borrow().base_handle.offset().y);
        let mem = Memory { cursor: t.cursor.clone(), scroll_top: scroll };
        if let Some(t) = self.tab_mut(id) {
            t.memory.insert(uri, mem);
        }
    }

    fn open_in_tab(&mut self, id: u64, uri: &str, select: Option<String>, cx: &mut Context<Self>) {
        crate::perf::nav_begin(uri);
        let (src, sub) = self.make_source(uri, cx);
        let Some(t) = self.tab_mut(id) else { return };
        let mem = t.memory.get(uri).cloned();
        let old = std::mem::replace(&mut t.folder, src);
        t._folder_sub = sub;
        let outlines: Vec<Entity<Source>> = t.expanded.drain().map(|(_, o)| o.source).collect();
        t.filter.clear();
        t.renaming = None;
        t.cursor = select.clone().or_else(|| mem.as_ref().and_then(|m| m.cursor.clone()));
        t.anchor = t.cursor.clone();
        t.selection = select.iter().cloned().collect();
        t.reveal_cursor.set(select.is_some());
        t.restore_scroll.set(if select.is_some() { None } else { Some(mem.map(|m| m.scroll_top).unwrap_or(0.)) });
        t.index_hint.set(0);
        old.update(cx, |s, _| s.dispose());
        for o in outlines {
            o.update(cx, |s, _| s.dispose());
        }
        let active = self.is_tab_active(id, cx);
        self.start_loading(id, false, cx);
        if active {
            if let Some(t) = self.tab(id) {
                let f = t.folder.clone();
                let local = uri.starts_with("file:") || uri.starts_with('~') || uri.starts_with('/');
                if local {
                    f.update(cx, |s, cx| s.watch(cx));
                } else {
                    // Remote folders are polled against the listing, so watch after it.
                    let weak = f.downgrade();
                    self._tasks.push(cx.spawn(async move |_, cx| {
                        for _ in 0..600 {
                            cx.background_executor().timer(std::time::Duration::from_millis(100)).await;
                            let Some(f) = weak.upgrade() else { return };
                            let st = cx.update(|cx| f.read(cx).status);
                            match st {
                                Status::Ready => {
                                    cx.update(|cx| f.update(cx, |s, cx| s.watch(cx)));
                                    return;
                                }
                                Status::Error => return,
                                Status::Loading => {}
                            }
                        }
                    }));
                }
            }
        }
        self.update_title(cx);
        cx.notify();
    }

    pub fn navigate(&mut self, id: u64, uri: &str, select: Option<String>, cx: &mut Context<Self>) {
        let Some(t) = self.tab(id) else { return };
        let s = t.folder.read(cx);
        if uri == s.uri || s.info.as_ref().is_some_and(|i| i.uri == uri) {
            if let Some(sel) = select {
                if let Some(t) = self.tab_mut(id) {
                    t.select_only(Some(sel));
                }
                cx.notify();
            }
            return;
        }
        self.remember(id, cx);
        self.open_in_tab(id, uri, select, cx);
        if let Some(t) = self.tab_mut(id) {
            t.history.truncate(t.index + 1);
            t.history.push(uri.to_string());
            t.index = t.history.len() - 1;
        }
        self.save_session(cx);
    }

    pub fn navigate_active(&mut self, uri: &str, cx: &mut Context<Self>) {
        let id = self.active_id(cx);
        self.navigate(id, uri, None, cx);
    }

    /// Show a local path handed over by the system (Launch Services, the
    /// command line): a folder in a tab of its own, a file in its folder,
    /// selected. A tab already showing that folder is reused.
    pub fn open_local_path(&mut self, path: &std::path::Path, cx: &mut Context<Self>) -> Option<u64> {
        let (uri, select) = local_target(path)?;
        let p = self.pane_index(cx);
        let existing = self.panes[p].tabs.iter().find(|t| t.folder.read(cx).uri == uri).map(|t| t.id);
        let id = match existing {
            Some(id) => {
                self.activate_tab(p, id, cx);
                id
            }
            None => self.add_tab(p, &uri, true, None, None, cx),
        };
        if let Some(name) = select {
            if let Some(t) = self.tab_mut(id) {
                t.select_only(Some(name));
            }
            // The list may still be loading: scroll to the file once it's there.
            let Some(src) = self.tab(id).map(|t| t.folder.downgrade()) else { return Some(id) };
            self._tasks.push(cx.spawn(async move |this, cx| {
                for _ in 0..100 {
                    cx.background_executor().timer(std::time::Duration::from_millis(50)).await;
                    let Some(s) = src.upgrade() else { return };
                    if cx.update(|cx| s.read(cx).status) != Status::Loading {
                        let _ = this.update(cx, |w, cx| {
                            if let Some(t) = w.tab(id) {
                                t.reveal_cursor.set(true);
                            }
                            cx.notify();
                        });
                        return;
                    }
                }
            }));
        }
        cx.notify();
        Some(id)
    }

    pub fn back(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(t) = self.tab(id) else { return };
        if !t.can_back() {
            return;
        }
        self.remember(id, cx);
        let uri = {
            let t = self.tab_mut(id).unwrap();
            t.index -= 1;
            t.history[t.index].clone()
        };
        self.open_in_tab(id, &uri, None, cx);
        self.save_session(cx);
    }

    pub fn forward(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(t) = self.tab(id) else { return };
        if !t.can_forward() {
            return;
        }
        self.remember(id, cx);
        let uri = {
            let t = self.tab_mut(id).unwrap();
            t.index += 1;
            t.history[t.index].clone()
        };
        self.open_in_tab(id, &uri, None, cx);
        self.save_session(cx);
    }

    pub fn up(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(t) = self.tab(id) else { return };
        let s = t.folder.read(cx);
        let Some(info) = s.info.clone() else { return };
        let Some(parent) = info.parent.clone() else { return };
        let select = if s.kind == SourceKind::Folder { info.crumbs.last().map(|c| c.label.clone()) } else { None };
        self.navigate(id, &parent, select, cx);
    }

    pub fn reload(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(t) = self.tab(id) else { return };
        let f = t.folder.clone();
        let active = self.is_tab_active(id, cx);
        f.update(cx, |s, cx| {
            s.load(false, cx);
            if active {
                s.watch(cx);
            }
        });
    }

    /// Open a row: folders and archives navigate, files open in their app.
    pub fn open_item(&mut self, id: u64, item: &Item, in_new_tab: bool, cx: &mut Context<Self>) {
        let Some(t) = self.tab(id) else { return };
        let uri = t.uri_of(item, cx);
        let target = if item.entry.is_dir && !item.entry.name.ends_with(".app") {
            Some(uri.clone())
        } else if is_archive(&item.entry.name) {
            Some(format!("archive://{uri}!/"))
        } else {
            None
        };
        match target {
            Some(target) if in_new_tab => {
                let p = self.pane_of(id);
                let at = self.panes[p].active_index() + 1;
                self.add_tab(p, &target, false, None, Some(at), cx);
            }
            Some(target) => self.navigate(id, &target, None, cx),
            None => crate::opening::open_uri(uri, cx),
        }
    }

    // ---- outline ----

    /// Expand or collapse a folder in place; `recursive` expands everything below too.
    pub fn toggle_expand(&mut self, id: u64, item: &Item, recursive: bool, cx: &mut Context<Self>) {
        let Some(t) = self.tab(id) else { return };
        let uri = t.uri_of(item, cx);
        if t.expanded.contains_key(&uri) {
            let prefix = format!("{}/", uri.trim_end_matches('/'));
            let t = self.tab_mut(id).unwrap();
            let gone: Vec<String> = t.expanded.keys().filter(|k| **k == uri || k.starts_with(&prefix)).cloned().collect();
            let mut srcs = vec![];
            for k in gone {
                if let Some(o) = t.expanded.remove(&k) {
                    srcs.push(o.source);
                }
            }
            if t.cursor.as_deref().is_some_and(|c| c.starts_with(&prefix)) {
                t.select_only(Some(item.key().to_string()));
            }
            for s in srcs {
                s.update(cx, |s, _| s.dispose());
            }
        } else {
            if t.expanded.len() >= 200 {
                return;
            }
            let (src, sub) = self.make_source(&uri, cx);
            let t = self.tab_mut(id).unwrap();
            t.expanded.insert(uri.clone(), Outline { source: src.clone(), _sub: sub });
            src.update(cx, |s, cx| s.load(false, cx));
            let weak_ws = cx.entity().downgrade();
            let weak_src = src.downgrade();
            self._tasks.push(cx.spawn(async move |_, cx| {
                for _ in 0..600 {
                    cx.background_executor().timer(std::time::Duration::from_millis(50)).await;
                    let Some(s) = weak_src.upgrade() else { return };
                    let st = cx.update(|cx| s.read(cx).status);
                    if st == Status::Loading {
                        continue;
                    }
                    if st == Status::Ready {
                        cx.update(|cx| {
                            s.update(cx, |s, cx| s.watch(cx));
                            if recursive {
                                let children: Vec<ItemRef> = s.read(cx).items.iter().filter(|c| c.entry.is_dir && !c.entry.hidden).cloned().collect();
                                if let Some(ws) = weak_ws.upgrade() {
                                    ws.update(cx, |ws, cx| {
                                        for c in children {
                                            let mut it = (*c).clone();
                                            it.uri = Some(child_uri(&uri, &c.entry.name));
                                            ws.toggle_expand(id, &it, true, cx);
                                        }
                                    });
                                }
                            }
                        });
                    }
                    return;
                }
            }));
        }
        cx.notify();
    }

    pub fn collapse_all(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(t) = self.tab_mut(id) else { return };
        let srcs: Vec<Entity<Source>> = t.expanded.drain().map(|(_, o)| o.source).collect();
        for s in srcs {
            s.update(cx, |s, _| s.dispose());
        }
        cx.notify();
    }

    // ---- views, sort, panes ----

    pub fn set_view(&mut self, v: ViewMode, cx: &mut Context<Self>) {
        let id = self.active_id(cx);
        if v != ViewMode::Details {
            self.collapse_all(id, cx);
        }
        self.active_tab_mut(cx).view = v;
        Settings::update(cx, |d| d.default_view = v);
        self.save_session(cx);
        cx.notify();
    }

    pub fn set_sort(&mut self, sort: SortSpec, cx: &mut Context<Self>) {
        Settings::update(cx, |d| d.sort = sort);
        let mut srcs = vec![];
        for t in self.all_tabs() {
            srcs.push(t.folder.clone());
            srcs.extend(t.expanded.values().map(|o| o.source.clone()));
        }
        for s in srcs {
            s.update(cx, |s, cx| s.set_sort(sort, cx));
        }
        cx.notify();
    }

    pub fn sort_by(&mut self, key: SortKey, cx: &mut Context<Self>) {
        let cur = Settings::get(cx).sort;
        // Dates and sizes read best newest/largest first on the first click.
        let desc = if cur.key == key { !cur.desc } else { matches!(key, SortKey::Modified | SortKey::Size) };
        self.set_sort(SortSpec { key, desc }, cx);
    }

    pub fn focus_pane(&mut self, i: usize, cx: &mut Context<Self>) {
        if !self.dual(cx) || i == self.active_pane {
            return;
        }
        self.active_pane = i;
        self.update_title(cx);
        cx.notify();
    }

    pub fn toggle_dual(&mut self, cx: &mut Context<Self>) {
        let dual = !self.dual(cx);
        Settings::update(cx, |d| d.dual = dual);
        if dual {
            let id = self.panes[1].active;
            self.activate_tab(1, id, cx);
        } else {
            self.active_pane = 0;
            if let Some(t) = self.panes[1].tabs.iter().find(|t| t.id == self.panes[1].active) {
                let f = t.folder.clone();
                f.update(cx, |s, _| {
                    if s.live != Some(cx_engine::WatchMode::Live) {
                        s.unwatch()
                    }
                });
            }
        }
        cx.notify();
    }

    pub fn swap_panes(&mut self, cx: &mut Context<Self>) {
        if !self.dual(cx) {
            return;
        }
        self.panes.swap(0, 1);
        self.active_pane = 1 - self.active_pane;
        self.save_session(cx);
        cx.notify();
    }

    /// Show the active folder in the other pane too.
    pub fn mirror(&mut self, cx: &mut Context<Self>) {
        let Some(other) = self.other_tab(cx).map(|t| t.id) else { return };
        let dir = self.active_tab(cx).dir_uri(cx);
        self.navigate(other, &dir, None, cx);
    }

    // ---- session ----

    pub fn snapshot(&self, name: &str, cx: &App) -> SavedWorkspace {
        SavedWorkspace {
            name: name.into(),
            dual: self.dual(cx),
            panes: self
                .panes
                .iter()
                .map(|p| SavedPane {
                    tabs: p
                        .tabs
                        .iter()
                        .filter(|t| !t.folder.read(cx).uri.starts_with("cx:search"))
                        .map(|t| SavedTab { uri: t.folder.read(cx).uri.clone(), view: t.view })
                        .collect(),
                    active: p.active_index(),
                })
                .collect(),
        }
    }

    pub fn save_session(&mut self, cx: &mut Context<Self>) {
        if !self.ready {
            return;
        }
        let snap = self.snapshot("session", cx);
        if Settings::get(cx).session.as_ref() != Some(&snap) {
            // Deferred: we may be inside a settings observer.
            cx.defer(move |cx| Settings::update(cx, |d| d.session = Some(snap)));
        }
    }

    pub fn restore(&mut self, w: &SavedWorkspace, cx: &mut Context<Self>) {
        for p in self.panes.iter_mut() {
            for t in p.tabs.drain(..) {
                t.folder.update(cx, |s, _| s.dispose());
            }
            p.closed.clear();
        }
        let home = self.places.as_ref().map(|p| p.home.uri.clone()).unwrap_or_else(user_home_uri);
        for (i, pw) in w.panes.iter().enumerate().take(2) {
            for (j, t) in pw.tabs.iter().enumerate() {
                self.add_tab(i, &t.uri, j == pw.active, Some(t.view), None, cx);
            }
        }
        if self.panes[0].tabs.is_empty() {
            self.add_tab(0, &home, true, None, None, cx);
        }
        if self.panes[1].tabs.is_empty() {
            let uri = self.panes[0].active_tab().folder.read(cx).uri.clone();
            self.add_tab(1, &uri, true, None, None, cx);
        }
        let dual = w.dual;
        Settings::update(cx, |d| d.dual = dual);
        self.active_pane = 0;
        // A restored folder may be gone (unplugged drive): fall back to home quietly.
        let ids: Vec<(u64, Entity<Source>)> = self.all_tabs().map(|t| (t.id, t.folder.clone())).collect();
        let weak = cx.entity().downgrade();
        self._tasks.push(cx.spawn(async move |_, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(1500)).await;
            let _ = cx.update(|cx| {
                let Some(ws) = weak.upgrade() else { return };
                for (id, f) in ids {
                    let s = f.read(cx);
                    let gone = s.status == Status::Error
                        && s.uri.starts_with("file:")
                        && matches!(s.error_detail, Some(cx_core::CxError::NotFound(_)) | Some(cx_core::CxError::PermissionDenied(_)));
                    if gone {
                        let home = home.clone();
                        ws.update(cx, |ws, cx| ws.navigate(id, &home, None, cx));
                    }
                }
            });
        }));
        cx.notify();
    }

    pub fn update_title(&self, cx: &mut Context<Self>) {
        // The root view reads the title each frame and sets the window title.
        cx.notify();
    }

    // ---- file actions ----

    pub fn new_folder(&mut self, cx: &mut Context<Self>) {
        let t = self.active_tab(cx);
        if !t.writable(cx) {
            return;
        }
        let id = t.id;
        let dir = t.dir_uri(cx);
        let fut = backend::run(cx, {
            let dir = dir.clone();
            move |e| async move { e.create_folder(&dir, None).await }
        });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let r = fut.await;
            let _ = this.update(cx, |ws, cx| match r {
                Ok(entry) => {
                    let name = entry.name.clone();
                    if let Some(t) = ws.tab_mut(id) {
                        t.filter.clear();
                        let f = t.folder.clone();
                        t.select_only(Some(name.clone()));
                        t.renaming = Some(name.clone());
                        f.update(cx, |s, cx| s.upsert_local(entry, cx));
                    }
                    let uri = child_uri(&dir, &name);
                    let tr = AppState::get(cx).transfers.clone();
                    tr.update(cx, |t, _| t.push_undo(format!("New folder “{name}”"), vec![UndoOp::NewFolder { uri }]));
                    cx.notify();
                }
                Err(e) => toast_error(cx, error_text(&e)),
            });
        }));
    }

    /// A new empty file `stem.ext`, picking a free name like `new_folder` does.
    pub fn new_file(&mut self, stem: &str, ext: &str, cx: &mut Context<Self>) {
        let t = self.active_tab(cx);
        if !t.writable(cx) {
            return;
        }
        let id = t.id;
        let dir = t.dir_uri(cx);
        let taken: HashSet<String> = t.source(cx).items.iter().map(|i| i.entry.name.to_lowercase()).collect();
        let mut name = format!("{stem}.{ext}");
        let mut n = 2;
        while taken.contains(&name.to_lowercase()) {
            name = format!("{stem} ({n}).{ext}");
            n += 1;
        }
        let uri = child_uri(&dir, &name);
        let fut = backend::run(cx, move |e| async move {
            let loc = cx_core::Location::parse(&uri)?;
            let p = e.vfs.provider(&loc).await?;
            let mut w = p.open_write(&loc, cx_core::WriteMode::CreateNew).await?;
            use tokio::io::AsyncWriteExt;
            w.shutdown().await.map_err(|e| cx_core::CxError::Io(e.to_string()))?;
            drop(w);
            p.stat(&loc).await
        });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let r = fut.await;
            let _ = this.update(cx, |ws, cx| match r {
                Ok(entry) => {
                    let name = entry.name.clone();
                    if let Some(t) = ws.tab_mut(id) {
                        t.filter.clear();
                        let f = t.folder.clone();
                        t.select_only(Some(name.clone()));
                        t.renaming = Some(name);
                        f.update(cx, |s, cx| s.upsert_local(entry, cx));
                    }
                    cx.notify();
                }
                Err(e) => toast_error(cx, error_text(&e)),
            });
        }));
    }

    pub fn rename(&mut self, id: u64, key: &str, to: &str, cx: &mut Context<Self>) {
        let Some(t) = self.tab_mut(id) else { return };
        t.renaming = None;
        let to = to.trim().to_string();
        let src = t.folder.clone();
        let prev = src.read(cx).get(key).or_else(|| t.visible(cx).iter().find(|e| e.key() == key).cloned());
        let Some(prev) = prev else { return };
        if to.is_empty() || to == prev.entry.name {
            cx.notify();
            return;
        }
        let dir = prev.parent.clone().unwrap_or_else(|| t.dir_uri(cx));
        let from = prev.entry.name.clone();
        let top_level = src.read(cx).kind == SourceKind::Folder && prev.parent.is_none();
        if top_level {
            let mut e = prev.entry.clone();
            e.name = to.clone();
            src.update(cx, |s, cx| {
                s.remove_local(std::slice::from_ref(&from), cx);
                s.upsert_local(e, cx);
            });
            t.select_only(Some(to.clone()));
        }
        cx.notify();
        let fut = backend::run(cx, {
            let (dir, from, to) = (dir.clone(), from.clone(), to.clone());
            move |e| async move { e.rename(&dir, &from, &to).await }
        });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let r = fut.await;
            let _ = this.update(cx, |ws, cx| match r {
                Ok(entry) => {
                    if top_level {
                        src.update(cx, |s, cx| s.upsert_local(entry, cx));
                    } else if let Some(o) = ws.tab(id).and_then(|t| t.expanded.get(&dir)).map(|o| o.source.clone()) {
                        o.update(cx, |s, cx| s.load(true, cx));
                        if let Some(t) = ws.tab_mut(id) {
                            t.select_only(Some(child_uri(&dir, &to)));
                        }
                    } else {
                        ws.reload(id, cx);
                    }
                    let tr = AppState::get(cx).transfers.clone();
                    tr.update(cx, |t, _| t.push_undo(format!("Rename “{from}”"), vec![UndoOp::Rename { dir, from, to }]));
                }
                Err(e) => {
                    if top_level {
                        src.update(cx, |s, cx| {
                            s.remove_local(std::slice::from_ref(&to), cx);
                            s.upsert_local(prev.entry.clone(), cx);
                        });
                        if let Some(t) = ws.tab_mut(id) {
                            t.select_only(Some(from));
                        }
                    }
                    toast_error(cx, error_text(&e));
                }
            });
        }));
    }

    pub fn trash_selection(&mut self, cx: &mut Context<Self>) {
        let t = self.active_tab(cx);
        let targets = t.targets(cx);
        if targets.is_empty() {
            return;
        }
        if !t.can_trash(cx) {
            self.delete_permanently(true, cx);
            return;
        }
        let trash = state::trash_name();
        if Settings::get(cx).confirm_trash {
            let ws = cx.entity();
            crate::dialogs::confirm(
                cx,
                format!("Move to {trash}?"),
                describe(&targets),
                format!("Move to {trash}"),
                false,
                move |_, cx| ws.update(cx, |ws, cx| ws.do_trash(cx)),
            );
            return;
        }
        self.do_trash(cx);
    }

    fn do_trash(&mut self, cx: &mut Context<Self>) {
        let t = self.active_tab(cx);
        let id = t.id;
        let targets = t.targets(cx);
        if targets.is_empty() {
            return;
        }
        let dir_uri = t.dir_uri(cx);
        let keys: Vec<String> = targets.iter().map(|e| e.key().to_string()).collect();
        // Move the cursor to the row after the deleted block, like Explorer.
        let vis = t.visible(cx);
        let gone: HashSet<&str> = keys.iter().map(|s| s.as_str()).collect();
        let last = vis.iter().rposition(|e| gone.contains(e.key()));
        let next = last.and_then(|l| {
            vis[l + 1..].iter().find(|e| !gone.contains(e.key())).or_else(|| vis[..l].iter().rev().find(|e| !gone.contains(e.key())))
        });
        let next = next.map(|e| e.key().to_string());
        let src = t.folder.clone();
        src.update(cx, |s, cx| s.remove_local(&keys, cx));
        if let Some(t) = self.tab_mut(id) {
            t.select_only(next);
        }
        // Group by folder (search results can span many).
        let mut by_dir: Vec<(String, Vec<String>)> = vec![];
        for e in &targets {
            let dir = e.parent.clone().unwrap_or_else(|| dir_uri.clone());
            match by_dir.iter_mut().find(|(d, _)| *d == dir) {
                Some((_, v)) => v.push(e.entry.name.clone()),
                None => by_dir.push((dir, vec![e.entry.name.clone()])),
            }
        }
        let label = if targets.len() == 1 { format!("“{}”", targets[0].entry.name) } else { format!("{} items", targets.len()) };
        let fut = backend::run(cx, move |e| async move {
            let mut all = vec![];
            for (dir, names) in by_dir {
                all.extend(e.trash(&dir, &names).await?);
            }
            Ok::<_, cx_core::CxError>(all)
        });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let r = fut.await;
            let _ = this.update(cx, |ws, cx| match r {
                Ok(items) => {
                    let trash = state::trash_name();
                    let tr = AppState::get(cx).transfers.clone();
                    tr.update(cx, |t, _| t.push_undo(format!("Move {label} to {trash}"), vec![UndoOp::Trash { items }]));
                    toast(cx, format!("Moved {label} to {trash}"));
                }
                Err(e) => {
                    ws.reload(id, cx);
                    toast_error(cx, error_text(&e));
                }
            });
        }));
        cx.notify();
    }

    pub fn delete_permanently(&mut self, no_trash: bool, cx: &mut Context<Self>) {
        let t = self.active_tab(cx);
        let targets = t.targets(cx);
        if targets.is_empty() {
            return;
        }
        let uris: Vec<String> = targets.iter().map(|e| t.uri_of(e, cx)).collect();
        let title = if no_trash { "This location has no trash. Delete permanently?" } else { "Delete permanently?" };
        if Settings::get(cx).confirm_permanent_delete || no_trash {
            crate::dialogs::confirm(
                cx,
                title.to_string(),
                format!("{} will be deleted immediately. You can't undo this.", describe(&targets)),
                "Delete".to_string(),
                true,
                move |_, cx| {
                    state::submit(cx, "delete", uris.clone(), None, None);
                },
            );
            return;
        }
        state::submit(cx, "delete", uris, None, None);
    }

    pub fn copy_path(&mut self, cx: &mut Context<Self>) {
        let t = self.active_tab(cx);
        let sel = t.targets(cx);
        let text = if sel.is_empty() {
            uri_to_path(&t.dir_uri(cx))
        } else {
            sel.iter().map(|e| uri_to_path(&t.uri_of(e, cx))).collect::<Vec<_>>().join("\n")
        };
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
        toast(cx, if sel.len() > 1 { format!("Copied {} paths", sel.len()) } else { "Copied path".into() });
    }

    // ---- clipboard & transfers ----

    pub fn copy(&mut self, cut: bool, cx: &mut Context<Self>) {
        let uris = self.active_tab(cx).target_uris(cx);
        if uris.is_empty() {
            return;
        }
        self.clipboard = uris.clone();
        self.clipboard_cut = cut;
        // Local files also go on the system clipboard for Finder / Explorer.
        let u2 = uris.clone();
        backend::spawn(cx, move |_| async move {
            let _ = cx_engine::system::os_clipboard_set(&u2);
        });
        toast(
            cx,
            format!("{} {}", if cut { "Cut" } else { "Copied" }, if uris.len() == 1 { format!("“{}”", uri_name(&uris[0])) } else { format!("{} items", uris.len()) }),
        );
        cx.notify();
    }

    pub fn is_cut(&self, uri: &str) -> bool {
        self.clipboard_cut && self.clipboard.iter().any(|u| u == uri)
    }

    pub fn paste(&mut self, dest: Option<String>, cx: &mut Context<Self>) {
        let dest = dest.unwrap_or_else(|| self.active_tab(cx).dir_uri(cx));
        let ours: Vec<String> = self.clipboard.iter().filter(|u| u.starts_with("file:")).cloned().collect();
        let os = backend::blocking(cx, |_| cx_engine::system::os_clipboard_get());
        self._tasks.push(cx.spawn(async move |this, cx| {
            let os = os.await;
            let _ = this.update(cx, |ws, cx| {
                // Files copied in another app (Finder, Explorer) win when they
                // differ from what we copied ourselves.
                if !os.is_empty() && (os.len() != ours.len() || os.iter().any(|u| !ours.contains(u))) {
                    state::submit(cx, "copy", os, Some(dest), None);
                    return;
                }
                if ws.clipboard.is_empty() {
                    return;
                }
                let mv = ws.clipboard_cut;
                state::submit(cx, if mv { "move" } else { "copy" }, ws.clipboard.clone(), Some(dest), None);
                if mv {
                    ws.clipboard.clear();
                }
                cx.notify();
            });
        }));
    }

    pub fn transfer(&mut self, uris: Vec<String>, dest: String, mv: bool, cx: &mut Context<Self>) {
        if uris.is_empty() {
            return;
        }
        state::submit(cx, if mv { "move" } else { "copy" }, uris, Some(dest), None);
    }

    /// F5 / F6: copy or move the selection to the other pane.
    pub fn to_other_pane(&mut self, mv: bool, cx: &mut Context<Self>) {
        let Some(dst) = self.other_tab(cx) else {
            toast(cx, "Turn on dual pane to copy between panes");
            return;
        };
        let dest = dst.dir_uri(cx);
        let dest_label = dst.source(cx).info.as_ref().map(|i| i.display.clone()).unwrap_or_else(|| dest.clone());
        let uris = self.active_tab(cx).target_uris(cx);
        if uris.is_empty() {
            return;
        }
        let what = if uris.len() == 1 { format!("“{}”", uri_name(&uris[0])) } else { format!("{} items", uris.len()) };
        crate::dialogs::confirm(
            cx,
            format!("{} {what}?", if mv { "Move" } else { "Copy" }),
            format!("To {dest_label}"),
            (if mv { "Move" } else { "Copy" }).to_string(),
            false,
            move |_, cx| {
                state::submit(cx, if mv { "move" } else { "copy" }, uris.clone(), Some(dest.clone()), None);
            },
        );
    }

    pub fn duplicate(&mut self, cx: &mut Context<Self>) {
        let t = self.active_tab(cx);
        let uris = t.target_uris(cx);
        let dir = t.dir_uri(cx);
        if !uris.is_empty() {
            state::submit(cx, "copy", uris, Some(dir), Some(ConflictPolicy::KeepBoth));
        }
    }

    /// A job ended: re-list the polled folders it touched.
    pub fn job_finished(&mut self, job: &JobView, cx: &mut Context<Self>) {
        let mut dirs: HashSet<String> = job.sources.iter().map(|s| crate::format::uri_parent(s)).collect();
        if let Some(d) = &job.dest {
            dirs.insert(d.trim_end_matches('/').to_string());
        }
        let mut reload = vec![];
        for t in self.all_tabs() {
            let s = t.folder.read(cx);
            if s.kind == SourceKind::Folder && s.live != Some(cx_engine::WatchMode::Live) && dirs.contains(s.dir_uri().trim_end_matches('/')) {
                reload.push(t.folder.clone());
            }
        }
        for f in reload {
            f.update(cx, |s, cx| s.load(true, cx));
        }
    }
}

pub fn describe(items: &[ItemRef]) -> String {
    if items.len() == 1 {
        format!("“{}”", items[0].entry.name)
    } else {
        format!("{} items", items.len())
    }
}

/// What to show for a local path: (folder URI, file name to select).
/// A folder shows itself; a file shows its parent folder with it selected.
/// `None` if the path doesn't exist.
pub fn local_target(path: &std::path::Path) -> Option<(String, Option<String>)> {
    // Drops a trailing slash and "." parts, so URIs match the ones tabs use.
    let path: std::path::PathBuf = path.components().collect();
    let meta = std::fs::metadata(&path).ok()?;
    if meta.is_dir() {
        return Some((url::Url::from_file_path(&path).ok()?.to_string(), None));
    }
    let parent = path.parent()?;
    let name = path.file_name()?.to_string_lossy().into_owned();
    Some((url::Url::from_file_path(parent).ok()?.to_string(), Some(name)))
}

/// A local path from a `file://` URL (what Launch Services hands over) or a
/// plain path (the command line, relative to the current folder).
pub fn local_path_of(arg: &str) -> Option<std::path::PathBuf> {
    if arg.starts_with("file:") {
        return url::Url::parse(arg).ok()?.to_file_path().ok();
    }
    if arg.is_empty() || arg.contains("://") {
        return None;
    }
    let p = std::path::Path::new(arg);
    Some(if p.is_absolute() { p.to_path_buf() } else { std::env::current_dir().ok()?.join(p) })
}

/// The workspace, from anywhere.
/// file:// URI of the user's home folder (the Home page if unknown).
pub fn user_home_uri() -> String {
    cx_core::location::home_dir()
        .and_then(|h| url::Url::from_file_path(h).ok())
        .map(|u| u.to_string())
        .unwrap_or_else(|| HOME_URI.to_string())
}

pub fn ws(cx: &App) -> Entity<Workspace> {
    AppState::get(cx).workspace.clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_matches_like_lowercase_contains() {
        for (name, q) in [("Report_2024.PDF", "port_2"), ("abc", "abcd"), ("ABC", ""), ("Ärger.txt", "ärg"), ("x", "x"), ("Photos", "tos"), ("ab", "B")] {
            let q = q.to_lowercase();
            assert_eq!(contains_folded(name, &q), name.to_lowercase().contains(&q), "{name} / {q}");
        }

    }

    #[test]
    fn system_paths_open_as_folder_or_selected_file() {
        let dir = std::env::temp_dir().join(format!("cx-open-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a b.txt");
        std::fs::write(&file, "x").unwrap();
        let dir_uri = url::Url::from_file_path(dir.components().collect::<std::path::PathBuf>()).unwrap().to_string();

        // Launch Services hands folders over with a trailing slash.
        let url = url::Url::from_directory_path(&dir).unwrap().to_string();
        assert!(url.ends_with('/'));
        assert_eq!(local_target(&local_path_of(&url).unwrap()), Some((dir_uri.clone(), None)));
        // A file opens its folder with the file selected.
        let furl = url::Url::from_file_path(&file).unwrap().to_string();
        assert_eq!(local_target(&local_path_of(&furl).unwrap()), Some((dir_uri, Some("a b.txt".into()))));
        assert_eq!(local_target(&dir.join("missing")), None);
        assert_eq!(local_path_of("sftp://host/x"), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
