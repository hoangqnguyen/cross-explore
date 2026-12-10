//! What a tab shows: a live folder (streamed listing + watcher patches, kept
//! sorted), search results, a tag collection, or a page (Home, Compare,
//! Sharing). A port of folder.svelte.ts and search.svelte.ts.

use crate::backend::{self, error_text};
use crate::format::uri_name;
use crate::sort::{compare, SortSpec};
use cx_core::{Capabilities, Change, CxError, Entry, LocationInfo};
use cx_engine::{Engine, ListEvent, SearchEvent, SearchRequest, WatchMode};
use futures::channel::mpsc;
use futures::StreamExt;
use gpui::{App, AppContext, Context, Entity, Task};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const HOME_URI: &str = "cx:home";
pub const SHARING_URI: &str = "cx:sharing";

/// One row: an entry, plus where it lives when that isn't the tab's folder
/// (search hits, tagged files, rows of a folder expanded in place).
#[derive(Debug, Clone)]
pub struct Item {
    pub entry: Entry,
    pub uri: Option<String>,
    pub parent: Option<String>,
    pub depth: u16,
    pub rel_path: Option<String>,
    pub snippet: Option<String>,
    pub line: Option<u64>,
}

impl Item {
    pub fn new(entry: Entry) -> Item {
        Item { entry, uri: None, parent: None, depth: 0, rel_path: None, snippet: None, line: None }
    }
    /// Stable identity of a row within its source.
    pub fn key(&self) -> &str {
        self.uri.as_deref().unwrap_or(&self.entry.name)
    }
}

pub type ItemRef = Arc<Item>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceKind {
    Folder,
    Search,
    Tag,
    Home,
    Compare,
    Sharing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Loading,
    Ready,
    Error,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Timing {
    pub first_rows_ms: f64,
    pub total_ms: f64,
    pub count: usize,
}

/// What the listing task sends the UI while a folder lists.
enum Listed {
    Meta(LocationInfo, Capabilities),
    /// All rows so far, sorted.
    Rows(Arc<Vec<ItemRef>>),
}

/// How long a newly appeared row keeps its highlight.
const FRESH_MS: u64 = 1600;

// ---- remembered listings ----

struct Snapshot {
    info: Option<LocationInfo>,
    caps: Option<Capabilities>,
    items: Arc<Vec<ItemRef>>,
    sort: SortSpec,
}

const SNAPSHOTS: usize = 64;
const SNAPSHOT_ROWS: usize = 300_000;

thread_local! {
    static SNAPS: RefCell<(Vec<String>, HashMap<String, Snapshot>, usize)> = RefCell::new((Vec::new(), HashMap::new(), 0));
}

fn keep_snapshot(uri: &str, snap: Snapshot) {
    SNAPS.with(|s| {
        let (order, map, rows) = &mut *s.borrow_mut();
        if let Some(old) = map.remove(uri) {
            *rows -= old.items.len();
            order.retain(|u| u != uri);
        }
        *rows += snap.items.len();
        map.insert(uri.to_string(), snap);
        order.push(uri.to_string());
        while (order.len() > SNAPSHOTS || *rows > SNAPSHOT_ROWS) && order.len() > 1 {
            let k = order.remove(0);
            if let Some(v) = map.remove(&k) {
                *rows -= v.items.len();
            }
        }
    });
}

fn drop_snapshot(uri: &str) {
    SNAPS.with(|s| {
        let (order, map, rows) = &mut *s.borrow_mut();
        if let Some(old) = map.remove(uri) {
            *rows -= old.items.len();
            order.retain(|u| u != uri);
        }
    });
}

/// Opening this folder would show rows at once.
pub fn has_snapshot(uri: &str) -> bool {
    SNAPS.with(|s| s.borrow().1.contains_key(uri))
}

pub fn search_uri(root: &str, text: &str, content: bool) -> String {
    let mut q = url::form_urlencoded::Serializer::new(String::new());
    q.append_pair("root", root).append_pair("q", text);
    if content {
        q.append_pair("content", "1");
    }
    format!("cx:search?{}", q.finish())
}

pub fn tag_uri(tag: &str) -> String {
    let mut q = url::form_urlencoded::Serializer::new(String::new());
    q.append_pair("name", tag);
    format!("cx:tag?{}", q.finish())
}

pub fn compare_uri(left: &str, right: &str) -> String {
    let mut q = url::form_urlencoded::Serializer::new(String::new());
    q.append_pair("left", left).append_pair("right", right);
    format!("cx:compare?{}", q.finish())
}

/// Query parameters of a `cx:` URI.
pub fn cx_params(uri: &str) -> HashMap<String, String> {
    let q = uri.split_once('?').map(|(_, q)| q).unwrap_or("");
    url::form_urlencoded::parse(q.as_bytes()).into_owned().collect()
}

pub struct Source {
    pub uri: String,
    pub kind: SourceKind,
    pub info: Option<LocationInfo>,
    pub caps: Option<Capabilities>,
    pub status: Status,
    /// Re-listing in the background while the old rows stay on screen.
    pub refreshing: bool,
    pub error: Option<String>,
    pub error_detail: Option<CxError>,
    /// How changes reach us: pushed, re-listed, or not at all.
    pub live: Option<WatchMode>,
    /// All entries (hidden ones included), sorted.
    pub items: Arc<Vec<ItemRef>>,
    by_name: HashMap<String, ItemRef>,
    /// Keys that just appeared through a live update.
    pub fresh: HashSet<String>,
    pub timing: Option<Timing>,
    /// Bumped whenever `items` changes (views cache derived rows by it).
    pub revision: u64,
    sort: SortSpec,
    stale: bool,
    load_gen: u64,
    watch_id: Option<u64>,
    want_watch: bool,
    buffer: Option<Vec<Change>>,
    load_task: Option<Task<()>>,
    watch_task: Option<Task<()>>,
    search_task: Option<u64>,
    fresh_owner: HashMap<String, u64>,
    fresh_batch: u64,
    fresh_tasks: Vec<Task<()>>,
    engine: Arc<Engine>,
}

impl Source {
    pub fn new(uri: &str, sort: SortSpec, cx: &mut App) -> Entity<Source> {
        let engine = backend::engine(cx);
        let kind = if uri == HOME_URI {
            SourceKind::Home
        } else if uri.starts_with("cx:search") {
            SourceKind::Search
        } else if uri.starts_with("cx:tag") {
            SourceKind::Tag
        } else if uri.starts_with("cx:compare") {
            SourceKind::Compare
        } else if uri == SHARING_URI {
            SourceKind::Sharing
        } else {
            SourceKind::Folder
        };
        cx.new(|_| {
            let mut s = Source {
                uri: uri.to_string(),
                kind,
                info: None,
                caps: None,
                status: Status::Loading,
                refreshing: false,
                error: None,
                error_detail: None,
                live: None,
                items: Arc::new(Vec::new()),
                by_name: HashMap::new(),
                fresh: HashSet::new(),
                timing: None,
                revision: 0,
                sort,
                stale: false,
                load_gen: 0,
                watch_id: None,
                want_watch: false,
                buffer: None,
                load_task: None,
                watch_task: None,
                search_task: None,
                fresh_owner: HashMap::new(),
                fresh_batch: 0,
                fresh_tasks: Vec::new(),
                engine,
            };
            s.init_info();
            s
        })
    }

    fn page_info(uri: &str, name: &str, icon: &'static str) -> LocationInfo {
        LocationInfo {
            uri: uri.into(),
            scheme: "cx",
            display: name.into(),
            name: name.into(),
            parent: None,
            crumbs: vec![cx_core::location::Crumb { label: name.into(), uri: uri.into(), icon }],
            local: true,
        }
    }

    fn init_info(&mut self) {
        match self.kind {
            SourceKind::Home => {
                self.info = Some(Self::page_info(&self.uri, "Home", "home"));
                self.status = Status::Ready;
            }
            SourceKind::Compare => {
                self.info = Some(Self::page_info(&self.uri, "Compare folders", "search"));
                self.status = Status::Ready;
            }
            SourceKind::Sharing => {
                self.info = Some(Self::page_info(&self.uri, "Sharing", "share"));
                self.status = Status::Ready;
            }
            SourceKind::Search => {
                let p = cx_params(&self.uri);
                let root = p.get("root").cloned().unwrap_or_else(|| "~".into());
                let text = p.get("q").cloned().unwrap_or_default();
                let content = p.get("content").map(|v| v == "1").unwrap_or(false);
                let mut where_ = uri_name(&root);
                if where_.is_empty() {
                    where_ = root.clone();
                }
                self.info = Some(LocationInfo {
                    uri: self.uri.clone(),
                    scheme: "search",
                    display: text.clone(),
                    name: format!("“{text}”"),
                    parent: Some(root.clone()),
                    crumbs: vec![
                        cx_core::location::Crumb { label: where_, uri: root.clone(), icon: "folder" },
                        cx_core::location::Crumb {
                            label: format!("{} “{text}”", if content { "Files containing" } else { "Search" }),
                            uri: self.uri.clone(),
                            icon: "search",
                        },
                    ],
                    local: root.starts_with("file:"),
                });
            }
            SourceKind::Tag => {
                let tag = cx_params(&self.uri).get("name").cloned().unwrap_or_default();
                self.info = Some(LocationInfo {
                    uri: self.uri.clone(),
                    scheme: "tag",
                    display: tag.clone(),
                    name: tag.clone(),
                    parent: None,
                    crumbs: vec![cx_core::location::Crumb { label: tag, uri: self.uri.clone(), icon: "tag" }],
                    local: true,
                });
            }
            SourceKind::Folder => {
                // A remembered listing shows at once; the next load replaces it quietly.
                let snap = SNAPS.with(|s| {
                    s.borrow().1.get(&self.uri).map(|sn| (sn.info.clone(), sn.caps, sn.items.clone(), sn.sort))
                });
                if let Some((info, caps, items, sort)) = snap {
                    let items = if sort == self.sort {
                        items
                    } else {
                        let mut v = (*items).clone();
                        let spec = self.sort;
                        v.sort_by(|a, b| compare(spec, &a.entry, &b.entry));
                        Arc::new(v)
                    };
                    self.by_name = items.iter().map(|i| (i.entry.name.clone(), i.clone())).collect();
                    self.items = items;
                    self.info = info;
                    self.caps = caps;
                    self.status = Status::Ready;
                    self.stale = true;
                }
            }
        }
    }

    pub fn is_folder(&self) -> bool {
        self.kind == SourceKind::Folder
    }

    pub fn name(&self) -> String {
        self.info.as_ref().map(|i| i.name.clone()).unwrap_or_default()
    }

    /// The folder's canonical URI (what child URIs are built from).
    pub fn dir_uri(&self) -> String {
        self.info.as_ref().map(|i| i.uri.clone()).unwrap_or_else(|| self.uri.clone())
    }

    pub fn get(&self, key: &str) -> Option<ItemRef> {
        if self.kind == SourceKind::Folder {
            self.by_name.get(key).cloned()
        } else {
            self.items.iter().find(|i| i.key() == key).cloned()
        }
    }

    pub fn sort(&self) -> SortSpec {
        self.sort
    }

    pub fn set_sort(&mut self, spec: SortSpec, cx: &mut Context<Self>) {
        if spec == self.sort {
            return;
        }
        self.sort = spec;
        let mut v = (*self.items).clone();
        v.sort_by(|a, b| compare(spec, &a.entry, &b.entry));
        self.set_items(v);
        cx.notify();
    }

    fn set_items(&mut self, v: Vec<ItemRef>) {
        self.items = Arc::new(v);
        self.revision += 1;
    }

    fn keep(&self) {
        if self.status != Status::Ready || self.kind != SourceKind::Folder {
            return;
        }
        let mk = || Snapshot { info: self.info.clone(), caps: self.caps, items: self.items.clone(), sort: self.sort };
        keep_snapshot(&self.uri, mk());
        if let Some(info) = &self.info {
            if info.uri != self.uri {
                keep_snapshot(&info.uri, mk());
            }
        }
    }

    /// List (or search). `quiet` is for refreshes nobody asked for: no
    /// spinner, new rows glow, and a failure keeps what's on screen.
    pub fn load(&mut self, quiet: bool, cx: &mut Context<Self>) {
        match self.kind {
            SourceKind::Folder => self.load_folder(quiet, cx),
            SourceKind::Search => self.load_search(cx),
            SourceKind::Tag => self.load_tag(cx),
            _ => {}
        }
    }

    fn load_folder(&mut self, quiet: bool, cx: &mut Context<Self>) {
        self.load_gen += 1;
        let gen = self.load_gen;
        let refresh = !self.items.is_empty();
        let stale = self.stale && refresh;
        self.stale = false;
        let quiet = quiet && refresh && !stale;
        let before: Option<HashSet<String>> = quiet.then(|| self.by_name.keys().cloned().collect());
        if refresh && !quiet && !stale {
            self.refreshing = true;
        } else if !refresh {
            self.status = Status::Loading;
        }
        self.buffer = Some(Vec::new());
        cx.notify();

        // The engine's side sorts and merges the batches as they arrive, so
        // the UI thread only swaps in finished snapshots (a 20k-entry folder
        // costs tens of milliseconds of sorting).
        let (tx, mut rx) = mpsc::unbounded::<Listed>();
        let uri = self.uri.clone();
        let spec = self.sort;
        let t0 = Instant::now();
        let listing = backend::run(cx, move |e| async move {
            let mut acc: Vec<ItemRef> = Vec::new();
            let mut last_publish: Option<Instant> = None;
            let r = e
                .list_dir(&uri, |ev| match ev {
                    ListEvent::Meta { info, capabilities } => tx.unbounded_send(Listed::Meta(info, capabilities)).is_ok(),
                    ListEvent::Batch { entries } => {
                        let mut batch: Vec<ItemRef> = entries.into_iter().map(|e| Arc::new(Item::new(e))).collect();
                        batch.sort_by(|a, b| compare(spec, &a.entry, &b.entry));
                        acc = merge_sorted(std::mem::take(&mut acc), batch, spec);
                        // A first listing shows rows as they stream in (throttled);
                        // a refresh swaps them in once, at the end.
                        if !refresh && last_publish.is_none_or(|t| t.elapsed() > Duration::from_millis(60)) {
                            last_publish = Some(Instant::now());
                            return tx.unbounded_send(Listed::Rows(Arc::new(acc.clone()))).is_ok();
                        }
                        !tx.is_closed()
                    }
                    ListEvent::Done { .. } => true,
                })
                .await;
            r.map(|_| {
                let map: HashMap<String, ItemRef> = acc.iter().map(|i| (i.entry.name.clone(), i.clone())).collect();
                (acc, map)
            })
        });
        self.load_task = Some(cx.spawn(async move |this, cx| {
            let mut first_rows: Option<f64> = None;
            while let Some(ev) = rx.next().await {
                match ev {
                    Listed::Meta(info, capabilities) => {
                        let _ = this.update(cx, |s, cx| {
                            if s.load_gen == gen {
                                s.info = Some(info);
                                s.caps = Some(capabilities);
                                cx.notify();
                            }
                        });
                    }
                    Listed::Rows(snapshot) => {
                        first_rows.get_or_insert(t0.elapsed().as_secs_f64() * 1e3);
                        let _ = this.update(cx, |s, cx| {
                            if s.load_gen == gen {
                                s.items = snapshot;
                                s.revision += 1;
                                s.status = Status::Ready;
                                cx.notify();
                            }
                        });
                    }
                }
            }
            let result = listing.await;
            let _ = this.update(cx, |s, cx| {
                if s.load_gen != gen {
                    return;
                }
                match result {
                    Ok((acc, map)) => {
                        let mut acc = acc;
                        if s.sort != spec {
                            let ns = s.sort;
                            acc.sort_by(|a, b| compare(ns, &a.entry, &b.entry));
                        }
                        let count = acc.len();
                        s.by_name = map;
                        s.set_items(acc);
                        s.status = Status::Ready;
                        s.error = None;
                        s.error_detail = None;
                        s.refreshing = false;
                        let total = t0.elapsed().as_secs_f64() * 1e3;
                        s.timing = Some(Timing { first_rows_ms: first_rows.unwrap_or(total), total_ms: total, count });
                        s.keep();
                        if let Some(buffered) = s.buffer.take() {
                            if !buffered.is_empty() {
                                s.apply(buffered, true, cx);
                            }
                        }
                        if let Some(before) = before {
                            let added: Vec<String> =
                                s.items.iter().filter(|i| !before.contains(&i.entry.name)).map(|i| i.entry.name.clone()).collect();
                            if !added.is_empty() && added.len() < s.items.len() {
                                s.mark_fresh(added, cx);
                            }
                        }
                    }
                    Err(e) => {
                        s.buffer = None;
                        if quiet {
                            return; // keep the rows; the next change or poll tries again
                        }
                        drop_snapshot(&s.uri);
                        s.by_name.clear();
                        s.set_items(Vec::new());
                        s.refreshing = false;
                        s.status = Status::Error;
                        s.error = Some(error_text(&e));
                        if matches!(e, CxError::AuthRequired { .. } | CxError::HostKeyUnknown { .. }) {
                            // Ask for the sign-in / host key right away (ViewStates.svelte).
                            let (uri, err) = (s.uri.clone(), e.clone());
                            cx.defer(move |cx| crate::dialogs::connect::location_failed(uri, err, cx));
                        }
                        s.error_detail = Some(e);
                    }
                }
                cx.notify();
            });
        }));
    }

    fn load_search(&mut self, cx: &mut Context<Self>) {
        self.load_gen += 1;
        let gen = self.load_gen;
        self.set_items(Vec::new());
        self.status = Status::Loading;
        self.refreshing = true;
        if let Some(id) = self.search_task.take() {
            self.engine.cancel_task(id);
        }
        cx.notify();
        let p = cx_params(&self.uri);
        let root = p.get("root").cloned().unwrap_or_else(|| "~".into());
        let text = p.get("q").cloned().unwrap_or_default();
        let content = p.get("content").map(|v| v == "1").unwrap_or(false);
        let req = if content {
            SearchRequest { text: String::new(), content: Some(text), ..Default::default() }
        } else {
            let mode = if text.contains('*') || text.contains('?') { "glob" } else { "substring" };
            SearchRequest { text, mode: Some(mode.into()), ..Default::default() }
        };
        let (tx, mut rx) = mpsc::unbounded::<SearchEvent>();
        let engine = self.engine.clone();
        let started = engine.search_start(&root, req, move |ev| {
            let _ = tx.unbounded_send(ev);
        });
        let id = match started {
            Ok(id) => id,
            Err(e) => {
                self.status = Status::Error;
                self.refreshing = false;
                self.error = Some(error_text(&e));
                self.error_detail = Some(e);
                return;
            }
        };
        self.search_task = Some(id);
        let t0 = Instant::now();
        self.load_task = Some(cx.spawn(async move |this, cx| {
            while let Some(ev) = rx.next().await {
                let done = matches!(ev, SearchEvent::Done { .. });
                let _ = this.update(cx, |s, cx| {
                    if s.load_gen != gen {
                        return;
                    }
                    match ev {
                        SearchEvent::Hits { hits } => {
                            let spec = s.sort;
                            let mut batch: Vec<ItemRef> = hits
                                .into_iter()
                                .map(|h| {
                                    Arc::new(Item {
                                        entry: h.entry,
                                        uri: Some(h.uri),
                                        parent: Some(h.parent),
                                        depth: 0,
                                        rel_path: Some(h.rel_path),
                                        snippet: h.snippet,
                                        line: h.line,
                                    })
                                })
                                .collect();
                            batch.sort_by(|a, b| compare(spec, &a.entry, &b.entry));
                            let merged = merge_sorted((*s.items).clone(), batch, spec);
                            s.set_items(merged);
                            s.status = Status::Ready;
                        }
                        SearchEvent::Done { .. } => {
                            s.refreshing = false;
                            s.status = Status::Ready;
                            s.search_task = None;
                            s.timing = Some(Timing { first_rows_ms: 0., total_ms: t0.elapsed().as_secs_f64() * 1e3, count: s.items.len() });
                        }
                    }
                    cx.notify();
                });
                if done {
                    break;
                }
            }
        }));
    }

    fn load_tag(&mut self, cx: &mut Context<Self>) {
        self.load_gen += 1;
        let gen = self.load_gen;
        self.status = Status::Loading;
        cx.notify();
        let tag = cx_params(&self.uri).get("name").cloned().unwrap_or_default();
        let hits = backend::run(cx, move |e| async move { e.tags_find(&tag).await });
        self.load_task = Some(cx.spawn(async move |this, cx| {
            let hits = hits.await;
            let _ = this.update(cx, |s, cx| {
                if s.load_gen != gen {
                    return;
                }
                let spec = s.sort;
                let mut v: Vec<ItemRef> = hits
                    .into_iter()
                    .map(|h| {
                        Arc::new(Item {
                            entry: h.entry,
                            uri: Some(h.uri),
                            parent: Some(h.parent),
                            depth: 0,
                            rel_path: Some(h.rel_path),
                            snippet: None,
                            line: None,
                        })
                    })
                    .collect();
                v.sort_by(|a, b| compare(spec, &a.entry, &b.entry));
                s.set_items(v);
                s.status = Status::Ready;
                cx.notify();
            });
        }));
    }

    /// Start pushing live changes into `items`. Idempotent.
    pub fn watch(&mut self, cx: &mut Context<Self>) {
        if self.want_watch || self.kind != SourceKind::Folder {
            return;
        }
        self.want_watch = true;
        let (tx, mut rx) = mpsc::unbounded::<Vec<Change>>();
        let uri = self.uri.clone();
        let sink: cx_core::WatchSink = Arc::new(move |c| {
            let _ = tx.unbounded_send(c);
        });
        let start = backend::run(cx, move |e| async move { e.watch_dir(&uri, sink).await });
        self.watch_task = Some(cx.spawn(async move |this, cx| {
            let started = start.await;
            let ok = this
                .update(cx, |s, cx| match started {
                    Ok(info) => {
                        if !s.want_watch {
                            s.engine.unwatch_dir(info.id);
                            return false;
                        }
                        s.watch_id = Some(info.id);
                        s.live = Some(info.mode);
                        cx.notify();
                        true
                    }
                    Err(_) => {
                        s.want_watch = false;
                        s.live = None;
                        cx.notify();
                        false
                    }
                })
                .unwrap_or(false);
            if !ok {
                return;
            }
            while let Some(changes) = rx.next().await {
                // Coalesce whatever else is already queued.
                let mut all = changes;
                while let Ok(more) = rx.try_recv() {
                    all.extend(more);
                }
                if this.update(cx, |s, cx| s.on_changes(all, cx)).is_err() {
                    break;
                }
            }
        }));
    }

    pub fn unwatch(&mut self) {
        self.want_watch = false;
        self.live = None;
        self.watch_task = None;
        if let Some(id) = self.watch_id.take() {
            self.engine.unwatch_dir(id);
        }
    }

    /// Stop everything (the tab moved on). Keeps the listing for next time.
    pub fn dispose(&mut self) {
        self.keep();
        self.load_gen += 1;
        self.load_task = None;
        self.unwatch();
        self.fresh_tasks.clear();
        if let Some(id) = self.search_task.take() {
            self.engine.cancel_task(id);
        }
    }

    /// Apply our own operation's result right away; the watcher confirms later.
    pub fn upsert_local(&mut self, entry: Entry, cx: &mut Context<Self>) {
        if self.kind == SourceKind::Folder {
            self.apply(vec![Change::Upsert { entry }], false, cx);
        }
    }

    pub fn remove_local(&mut self, keys: &[String], cx: &mut Context<Self>) {
        if self.kind == SourceKind::Folder {
            self.apply(keys.iter().map(|k| Change::Remove { name: k.clone() }).collect(), false, cx);
        } else {
            let gone: HashSet<&String> = keys.iter().collect();
            let v: Vec<ItemRef> = self.items.iter().filter(|i| !gone.contains(&i.key().to_string())).cloned().collect();
            self.set_items(v);
            cx.notify();
        }
    }

    fn on_changes(&mut self, changes: Vec<Change>, cx: &mut Context<Self>) {
        if let Some(b) = self.buffer.as_mut() {
            b.extend(changes);
        } else {
            self.apply(changes, true, cx);
        }
    }

    fn apply(&mut self, changes: Vec<Change>, highlight: bool, cx: &mut Context<Self>) {
        if changes.iter().any(|c| matches!(c, Change::Reset)) {
            self.load(true, cx);
            return;
        }
        let spec = self.sort;
        let mut added = Vec::new();
        let mut touched: HashSet<String> = HashSet::new();
        for c in changes {
            match c {
                Change::Upsert { entry } => {
                    let name = entry.name.clone();
                    let prev = self.by_name.insert(name.clone(), Arc::new(Item::new(entry)));
                    if prev.is_none() {
                        added.push(name.clone());
                    }
                    touched.insert(name);
                }
                Change::Remove { name } => {
                    self.by_name.remove(&name);
                    touched.insert(name);
                }
                Change::Reset => {}
            }
        }
        // Keep the untouched rows (already sorted) and merge in the changed
        // ones: O(n + k log k) instead of re-sorting the whole folder.
        let kept: Vec<ItemRef> = self.items.iter().filter(|i| !touched.contains(&i.entry.name)).cloned().collect();
        let mut changed: Vec<ItemRef> = touched.iter().filter_map(|n| self.by_name.get(n).cloned()).collect();
        changed.sort_by(|a, b| compare(spec, &a.entry, &b.entry));
        self.set_items(merge_sorted(kept, changed, spec));
        if highlight && !added.is_empty() {
            self.mark_fresh(added, cx);
        }
        cx.notify();
    }

    fn mark_fresh(&mut self, names: Vec<String>, cx: &mut Context<Self>) {
        self.fresh_batch += 1;
        let batch = self.fresh_batch;
        for n in &names {
            self.fresh.insert(n.clone());
            self.fresh_owner.insert(n.clone(), batch);
        }
        self.fresh_tasks.retain(|t| !t.is_ready());
        self.fresh_tasks.push(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(FRESH_MS)).await;
            let _ = this.update(cx, |s, cx| {
                for n in &names {
                    if s.fresh_owner.get(n) == Some(&batch) {
                        s.fresh_owner.remove(n);
                        s.fresh.remove(n);
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        if let Some(id) = self.watch_id.take() {
            self.engine.unwatch_dir(id);
        }
        if let Some(id) = self.search_task.take() {
            self.engine.cancel_task(id);
        }
    }
}

/// Merge two sorted lists in O(n).
pub fn merge_sorted(a: Vec<ItemRef>, b: Vec<ItemRef>, spec: SortSpec) -> Vec<ItemRef> {
    if a.is_empty() {
        return b;
    }
    if b.is_empty() {
        return a;
    }
    let mut out = Vec::with_capacity(a.len() + b.len());
    let mut ai = a.into_iter().peekable();
    let mut bi = b.into_iter().peekable();
    loop {
        match (ai.peek(), bi.peek()) {
            (Some(x), Some(y)) => {
                if compare(spec, &x.entry, &y.entry) != std::cmp::Ordering::Greater {
                    out.push(ai.next().unwrap());
                } else {
                    out.push(bi.next().unwrap());
                }
            }
            (Some(_), None) => out.extend(ai.by_ref()),
            (None, Some(_)) => out.extend(bi.by_ref()),
            (None, None) => break,
        }
    }
    out
}
