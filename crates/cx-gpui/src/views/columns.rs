//! Finder's column (Miller) view, a port of ColumnsView.svelte. The tab's
//! folder is the focused column; columns to the left are its ancestors (up
//! to three), and the column to the right lists the selected folder, or
//! previews the selected file.

use super::file_list::{background_menu, drop_files, item_menu, DragPreview, DraggedFiles, FileList, RowCtx};
use crate::file_icon::file_icon;
use crate::folder::{has_snapshot, ItemRef, Source, SourceKind, Status};
use crate::format::{child_uri, format_date_full, format_size, type_label, uri_name};
use crate::icons::{icon, Icon};
use crate::settings::Settings;
use crate::sort::SortSpec;
use crate::state;
use crate::theme::Theme;
use crate::thumbs::{thumb, Fit};
use crate::workspace::ws;
use gpui::{
    canvas, div, prelude::*, px, uniform_list, AnyElement, App, ClickEvent, Context, Entity, FontWeight, MouseButton, MouseDownEvent, Pixels, Point,
    ScrollHandle, ScrollStrategy, SharedString, Subscription, Task, UniformListScrollHandle, Window,
};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

const MAX_ANCESTORS: usize = 3;
const ROW_H: f32 = 26.;
/// Folders kept listed (and watched) for the side columns, least recent first.
const CACHE_SIZE: usize = 8;

/// A column's right edge being dragged. Like Finder, a drag resizes that
/// column alone; holding Option resizes every column together.
#[derive(Clone, Copy)]
struct ColumnEdge;

const MIN_W: f32 = 140.;
const MAX_W: f32 = 480.;

/// A resize in progress: the column, and where the mouse and its width started.
#[derive(Clone)]
struct Resize {
    uri: String,
    start_x: Pixels,
    start_w: f32,
}

struct Blank;
impl Render for Blank {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

struct Ancestor {
    uri: String,
    /// The crumb this column leads into (highlighted as the trail).
    child_uri: String,
    child_label: String,
}

struct ColumnsState {
    cache: Vec<(String, Entity<Source>, Subscription)>,
    last_crumbs: Vec<(String, String)>,
    /// Per side column: its scroll and the trail row it last scrolled to.
    scrolls: HashMap<String, (UniformListScrollHandle, Option<usize>)>,
    hscroll: ScrollHandle,
    /// The folder the next column lists, once the cursor has settled.
    next: Option<String>,
    pending: Option<String>,
    _timer: Option<Task<()>>,
    /// What the horizontal scroll last brought into view.
    shown: Option<(String, Option<String>)>,
    preview_box: (f32, f32),
    /// Columns given their own width (by folder), for this window's session.
    widths: HashMap<String, f32>,
    resize: Option<Resize>,
    /// The shared width while an Option-drag is under way (saved when it ends).
    live_all: Option<f32>,
}

impl ColumnsState {
    fn new() -> ColumnsState {
        ColumnsState {
            cache: vec![],
            last_crumbs: vec![],
            scrolls: HashMap::new(),
            hscroll: ScrollHandle::new(),
            next: None,
            pending: None,
            _timer: None,
            shown: None,
            preview_box: (0., 0.),
            widths: HashMap::new(),
            resize: None,
            live_all: None,
        }
    }

    fn width(&self, uri: &str, base: f32) -> f32 {
        self.widths.get(uri).copied().unwrap_or(self.live_all.unwrap_or(base))
    }

    fn folder(&mut self, uri: &str, sort: SortSpec, cx: &mut Context<Self>) -> Entity<Source> {
        if let Some(i) = self.cache.iter().position(|(u, _, _)| u == uri) {
            let entry = self.cache.remove(i); // most recent goes last
            let src = entry.1.clone();
            self.cache.push(entry);
            if src.read(cx).sort() != sort {
                src.update(cx, |s, cx| s.set_sort(sort, cx));
            }
            return src;
        }
        let src = Source::new(uri, sort, cx);
        let local = uri.starts_with("file:") || uri.starts_with('/') || uri.starts_with('~');
        src.update(cx, |s, cx| {
            s.load(false, cx);
            if local {
                s.watch(cx);
            }
        });
        let sub = cx.observe(&src, |_, _, cx| cx.notify());
        self.cache.push((uri.to_string(), src.clone(), sub));
        src
    }

    /// Drop folders no column shows any more, oldest first.
    fn trim(&mut self, keep: &[String], cx: &mut App) {
        let mut i = 0;
        while self.cache.len() > CACHE_SIZE && i < self.cache.len() {
            if keep.contains(&self.cache[i].0) {
                i += 1;
                continue;
            }
            let (uri, src, _) = self.cache.remove(i);
            src.update(cx, |s, _| s.dispose());
            self.scrolls.remove(&uri);
        }
    }
}

pub fn render(list: &mut FileList, window: &mut Window, cx: &mut Context<FileList>) -> AnyElement {
    let t = *Theme::get(cx);
    let s = Settings::get(cx);
    let base_w = s.column_width.clamp(MIN_W, MAX_W);
    let show_hidden = s.show_hidden;
    let state = window.use_keyed_state(("columns", list.pane), cx, |_, _| ColumnsState::new());
    // A resize ended: keep an Option-drag's width as the default for every column.
    if !cx.has_active_drag() && state.read(cx).resize.is_some() {
        let all = state.update(cx, |st, _| {
            st.resize = None;
            st.live_all.take()
        });
        if let Some(w) = all {
            cx.defer(move |cx| Settings::update(cx, |d| d.column_width = w));
        }
    }
    let col_w = |uri: &str, cx: &App| state.read(cx).width(uri, base_w);

    let (kind, crumbs_known, src_uri, dir, sort, cursor_row, sel_len) = list.with_tab(cx, |tab, _| {
        let src = tab.source(cx);
        let crumbs: Vec<(String, String)> = src.info.as_ref().map(|i| i.crumbs.iter().map(|c| (c.uri.clone(), c.label.clone())).collect()).unwrap_or_default();
        (src.kind, crumbs, src.uri.clone(), tab.dir_uri(cx), src.sort(), tab.cursor_entry(cx), tab.selection.len())
    });

    // A folder doesn't know where it sits until its first listing answers.
    // Meanwhile keep the columns already on screen (going up: drop the tail;
    // into a child: add it) rather than clearing them and drawing them again.
    let crumbs: Vec<(String, String)> = if kind != SourceKind::Folder {
        vec![]
    } else if !crumbs_known.is_empty() {
        state.update(cx, |st, _| st.last_crumbs = crumbs_known.clone());
        crumbs_known
    } else {
        let last = state.read(cx).last_crumbs.clone();
        if let Some(i) = last.iter().position(|(u, _)| *u == src_uri) {
            last[..=i].to_vec()
        } else if last.last().is_some_and(|(u, _)| child_uri(u, &uri_name(&src_uri)) == src_uri) {
            let mut v = last;
            v.push((src_uri.clone(), uri_name(&src_uri)));
            v
        } else {
            vec![]
        }
    };
    let ancestors: Vec<Ancestor> = if crumbs.len() > 1 {
        let from = crumbs.len().saturating_sub(1 + MAX_ANCESTORS);
        (from..crumbs.len() - 1)
            .map(|i| Ancestor { uri: crumbs[i].0.clone(), child_uri: crumbs[i + 1].0.clone(), child_label: crumbs[i + 1].1.clone() })
            .collect()
    } else {
        vec![]
    };

    // The next column: the selected folder. Holding an arrow key over folders
    // shouldn't list each one it passes: folders not listed yet wait for the
    // cursor to settle (ones seen lately show at once).
    let want_next = cursor_row.as_ref().filter(|r| r.entry.is_dir && sel_len <= 1 && kind == SourceKind::Folder).map(|r| r.uri.clone().unwrap_or_else(|| child_uri(&dir, &r.entry.name)));
    let weak = state.downgrade();
    state.update(cx, |st, cx| match &want_next {
        None => {
            st.next = None;
            st.pending = None;
            st._timer = None;
        }
        Some(w) if st.next.as_ref() == Some(w) => {}
        Some(w) if st.cache.iter().any(|(u, _, _)| u == w) || has_snapshot(w) => {
            st.next = Some(w.clone());
            st.pending = None;
            st._timer = None;
        }
        Some(w) if st.pending.as_ref() == Some(w) => {}
        Some(w) => {
            st.pending = Some(w.clone());
            let w = w.clone();
            st._timer = Some(cx.spawn(async move |_, cx| {
                cx.background_executor().timer(Duration::from_millis(100)).await;
                if let Some(st) = weak.upgrade() {
                    st.update(cx, |st, cx| {
                        if st.pending.as_ref() == Some(&w) {
                            st.next = Some(w);
                            st.pending = None;
                            cx.notify();
                        }
                    });
                }
            }));
        }
    });
    let next = state.read(cx).next.clone();

    // Sources for the side columns.
    let ancestor_srcs: Vec<Entity<Source>> = ancestors.iter().map(|a| state.update(cx, |st, cx| st.folder(&a.uri, sort, cx))).collect();
    let next_src = next.as_ref().map(|u| state.update(cx, |st, cx| st.folder(u, sort, cx)));
    let mut keep: Vec<String> = ancestors.iter().map(|a| a.uri.clone()).collect();
    keep.extend(next.clone());
    state.update(cx, |st, cx| st.trim(&keep, cx));

    let mut columns: Vec<AnyElement> = Vec::new();
    let mut index = 0usize;
    for (a, src) in ancestors.iter().zip(ancestor_srcs) {
        let rows = side_rows(&src, show_hidden, cx);
        let trail = rows
            .iter()
            .position(|e| child_uri(&a.uri, &e.entry.name).trim_end_matches('/') == a.child_uri.trim_end_matches('/'))
            .or_else(|| rows.iter().position(|e| e.entry.name == a.child_label));
        let scroll = side_scroll(&state, &a.uri, trail, cx);
        let w = col_w(&a.uri, cx);
        let grip = edge(index, a.uri.clone(), w, &state, &t);
        columns.push(side_column(index, a.uri.clone(), rows, true, trail, scroll, false, w, grip, &t, cx));
        index += 1;
    }

    let w = col_w(&dir, cx);
    let grip = edge(index, dir.clone(), w, &state, &t);
    columns.push(current_column(list, index, w, grip, &t, cx));
    index += 1;

    let has_next = next.is_some();
    if let (Some(uri), Some(src)) = (next.clone(), next_src) {
        let rows = side_rows(&src, show_hidden, cx);
        let empty = src.read(cx).status == Status::Ready && rows.is_empty();
        let scroll = side_scroll(&state, &uri, None, cx);
        let w = col_w(&uri, cx);
        let grip = edge(index, uri.clone(), w, &state, &t);
        let col = side_column(index, uri, rows, false, None, scroll, empty, w, grip, &t, cx);
        columns.push(col);
    } else if let Some(f) = cursor_row.as_ref().filter(|r| !r.entry.is_dir) {
        columns.push(preview_column(list, f.clone(), &state, &t, window, cx));
    }
    if has_next || cursor_row.as_ref().is_none_or(|r| r.entry.is_dir) {
        // Empty room to the right; a right-click there is the folder's menu.
        columns.push(div().id("columns-filler").flex_1().min_w(px(40.)).h_full().into_any_element());
    }

    // Keep the focused column (and what it opens) in view.
    let shown_key = (dir.clone(), next.clone());
    let hscroll = state.read(cx).hscroll.clone();
    if state.read(cx).shown.as_ref() != Some(&shown_key) {
        let last_col = if has_next || cursor_row.as_ref().is_some_and(|r| !r.entry.is_dir) { ancestors.len() + 1 } else { ancestors.len() };
        hscroll.scroll_to_item(last_col);
        state.update(cx, |st, _| st.shown = Some(shown_key));
    }

    div()
        .id(("columns", list.pane))
        .flex()
        .size_full()
        .overflow_x_scroll()
        .track_scroll(&hscroll)
        .on_drag_move({
            let state = state.downgrade();
            move |e: &gpui::DragMoveEvent<ColumnEdge>, _, cx| {
                let Some(state) = state.upgrade() else { return };
                // Measured from where the drag began, not from the column's
                // bounds (they move as the strip scrolls and reflows).
                let all = e.event.modifiers.alt;
                state.update(cx, |st, cx| {
                    let Some(r) = st.resize.clone() else { return };
                    let w = (r.start_w + f32::from(e.event.position.x - r.start_x)).clamp(MIN_W, MAX_W).round();
                    if all {
                        if st.live_all == Some(w) && st.widths.is_empty() {
                            return;
                        }
                        st.widths.clear();
                        st.live_all = Some(w);
                    } else {
                        if st.widths.get(&r.uri) == Some(&w) {
                            return;
                        }
                        st.widths.insert(r.uri.clone(), w);
                    }
                    cx.notify();
                });
            }
        })
        .children(columns)
        .into_any_element()
}

fn side_rows(src: &Entity<Source>, show_hidden: bool, cx: &App) -> Arc<Vec<ItemRef>> {
    let items = src.read(cx).items.clone();
    if show_hidden {
        items
    } else {
        Arc::new(items.iter().filter(|e| !e.entry.hidden).cloned().collect())
    }
}

fn side_scroll(state: &Entity<ColumnsState>, uri: &str, trail: Option<usize>, cx: &mut App) -> UniformListScrollHandle {
    state.update(cx, |st, _| {
        let entry = st.scrolls.entry(uri.to_string()).or_insert_with(|| (UniformListScrollHandle::new(), None));
        if trail.is_some() && entry.1 != trail {
            if let Some(i) = trail {
                entry.0.scroll_to_item(i, ScrollStrategy::Center);
            }
            entry.1 = trail;
        }
        entry.0.clone()
    })
}

/// The resize grip on a column's right edge.
fn edge(index: usize, uri: String, width: f32, state: &Entity<ColumnsState>, t: &Theme) -> AnyElement {
    let hover = t.accent_soft;
    let state = state.downgrade();
    div()
        .id(("column-edge", index))
        .absolute()
        .right_0()
        .top_0()
        .bottom_0()
        .w(px(6.))
        .cursor_col_resize()
        .hover(move |s| s.bg(hover))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(|_, _, cx| cx.stop_propagation())
        .on_drag(ColumnEdge, move |_, _, window, cx| {
            let start_x = window.mouse_position().x;
            if let Some(st) = state.upgrade() {
                st.update(cx, |st, _| st.resize = Some(Resize { uri: uri.clone(), start_x, start_w: width }));
            }
            cx.new(|_| Blank)
        })
        .into_any_element()
}

/// The common box of a folder column.
fn column_box(id: (&'static str, usize), col_w: f32, t: &Theme) -> gpui::Stateful<gpui::Div> {
    div().id(id).relative().flex().flex_col().flex_none().w(px(col_w)).h_full().border_r_1().border_color(t.stroke)
}

/// A column other than the focused one: an ancestor, or the selected folder.
#[allow(clippy::too_many_arguments)]
fn side_column(
    index: usize,
    uri: String,
    rows: Arc<Vec<ItemRef>>,
    ancestor: bool,
    trail: Option<usize>,
    scroll: UniformListScrollHandle,
    empty: bool,
    col_w: f32,
    grip: AnyElement,
    t: &Theme,
    cx: &mut Context<FileList>,
) -> AnyElement {
    let n = rows.len();
    let t2 = *t;
    let u_list = uri.clone();
    let body = uniform_list(
        SharedString::from(format!("col-{index}")),
        n,
        cx.processor(move |_this: &mut FileList, range: std::ops::Range<usize>, _window, cx| {
            range
                .filter_map(|i| rows.get(i).cloned().map(|r| (i, r)))
                .map(|(i, row)| {
                    let e = &row.entry;
                    let is_dir = e.is_dir;
                    let name = e.name.clone();
                    let item_uri = child_uri(&u_list, &name);
                    let (u1, u2, n1, n2, iu1, iu2) = (u_list.clone(), u_list.clone(), name.clone(), name.clone(), item_uri.clone(), item_uri.clone());
                    div()
                        .id(SharedString::from(format!("c{index}-{i}")))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .w_full()
                        .h(px(ROW_H))
                        .px(px(8.))
                        .rounded(px(4.))
                        .text_size(px(13.))
                        .text_color(t2.text)
                        .when(e.hidden, |d| d.opacity(0.55))
                        .map(|d| if trail == Some(i) { d.bg(t2.pressed) } else { d.hover(|s| s.bg(t2.hover)) })
                        .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                            let id = this.tab_id(cx);
                            if ev.click_count() >= 2 {
                                if !is_dir {
                                    crate::opening::open_uri(iu1.clone(), cx);
                                }
                                return;
                            }
                            // A folder in an ancestor opens it; anything else selects it in its folder.
                            if is_dir && ancestor {
                                ws(cx).update(cx, |w, cx| w.navigate(id, &iu1, None, cx));
                            } else {
                                let (u, n) = (u1.clone(), n1.clone());
                                ws(cx).update(cx, |w, cx| w.navigate(id, &u, Some(n), cx));
                            }
                        }))
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |this, ev: &MouseDownEvent, w, cx| {
                                cx.stop_propagation();
                                menu_in(this, u2.clone(), Some(n2.clone()), ev.position, w, cx);
                            }),
                        )
                        .when(is_dir, |d| d.on_drop(move |files: &DraggedFiles, w, cx| drop_files(files, iu2.clone(), w, cx)).drag_over::<DraggedFiles>(move |s, _, _, _| s.bg(t2.accent_soft)))
                        .child(file_icon(&e.name, e.is_dir, e.executable, 16., cx))
                        .child(div().flex_1().min_w_0().truncate().child(name))
                        .when(is_dir, |d| d.child(icon(Icon::ChevronRight, px(11.), t2.text3)))
                        .into_any_element()
                })
                .collect()
        }),
    )
    .track_scroll(&scroll)
    .flex_1()
    .p(px(6.));
    let u_menu = uri.clone();
    let u_drop = uri.clone();
    let accent_soft = t.accent_soft;
    column_box(("side-column", index), col_w, t)
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _, w, cx| {
                // Don't let the list clear its selection: that would close this column.
                cx.stop_propagation();
                window_focus(this, w, cx);
            }),
        )
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, ev: &MouseDownEvent, w, cx| {
                cx.stop_propagation();
                menu_in(this, u_menu.clone(), None, ev.position, w, cx);
            }),
        )
        .drag_over::<DraggedFiles>(move |s, _, _, _| s.bg(accent_soft))
        .on_drop(move |files: &DraggedFiles, w, cx| drop_files(files, u_drop.clone(), w, cx))
        .child(body)
        .when(empty, |d| d.child(div().absolute().top(px(6.)).left(px(6.)).p(px(12.)).text_size(px(12.)).text_color(t.text3).child("Empty folder")))
        .child(grip)
        .into_any_element()
}

fn window_focus(list: &mut FileList, window: &mut Window, cx: &mut Context<FileList>) {
    // Make this pane the active one and give the list the keyboard.
    list.update_tab(cx, |_, _| {});
    window.focus(&list.focus, cx);
}

/// The focused column: the tab's folder, with all of the list's behavior.
fn current_column(list: &mut FileList, index: usize, col_w: f32, grip: AnyElement, t: &Theme, cx: &mut Context<FileList>) -> AnyElement {
    let (rows, scroll) = list.with_tab(cx, |tab, _| (tab.visible(cx), tab.list_scroll.clone()));
    let n = rows.len();
    let reveal = list.with_tab(cx, |tab, _| tab.reveal_cursor.replace(false).then(|| tab.cursor.as_ref().and_then(|k| tab.index_of(k, cx))).flatten());
    if let Some(i) = reveal {
        scroll.scroll_to_item(i, ScrollStrategy::Nearest);
    }
    let state_el = list.render_state(cx);
    let body = uniform_list(
        "col-current",
        n,
        cx.processor(move |this: &mut FileList, range: std::ops::Range<usize>, window, cx| {
            let rows = this.with_tab(cx, |tab, _| tab.visible(cx));
            if crate::perf::enabled() && !range.is_empty() {
                let uri = this.with_tab(cx, |tab, _| tab.source(cx).uri.clone());
                crate::perf::rows_shown(&uri, rows.len());
            }
            let ctx = this.row_ctx(window, cx);
            let dir = this.with_tab(cx, |tab, _| tab.dir_uri(cx));
            range.filter_map(|i| rows.get(i).cloned().map(|r| (i, r))).map(|(i, row)| current_row(this, &ctx, &dir, i, row, cx)).collect()
        }),
    )
    .track_scroll(&scroll)
    .flex_1()
    .p(px(6.));
    column_box(("current-column", index), col_w, t)
        .child(body)
        .when_some(state_el, |d, s| d.child(div().absolute().inset_0().child(s)))
        .child(grip)
        .into_any_element()
}

fn current_row(list: &mut FileList, ctx: &RowCtx, dir: &str, i: usize, row: ItemRef, cx: &mut Context<FileList>) -> AnyElement {
    let t = *Theme::get(cx);
    let (bg, border, opacity) = list.row_colors_in(ctx, &row, 0, cx);
    let focused = ctx.focused;
    let selected = list.with_tab(cx, |tab, _| tab.selection.contains(row.key()));
    // Finder: the selection is solid accent while the column has the keyboard.
    let (bg, fg, chevron) = if selected && focused { (t.accent, t.accent_text, t.accent_text) } else { (bg, t.text, t.text3) };
    let e = &row.entry;
    let uri = row.uri.clone().unwrap_or_else(|| child_uri(dir, &e.name));
    let rename = list.rename_input(row.key());
    let payload = list.drag_payload(&row);
    let (r1, r2) = (row.clone(), row.clone());
    let is_dir = e.is_dir;
    div()
        .id(("col-row", i))
        .flex()
        .items_center()
        .gap(px(8.))
        .w_full()
        .h(px(ROW_H))
        .px(px(8.))
        .rounded(px(4.))
        .bg(bg)
        .border_1()
        .border_color(border.unwrap_or(gpui::transparent_black()))
        .opacity(if e.hidden { 0.55 } else { opacity })
        .text_size(px(13.))
        .text_color(fg)
        .when(bg == gpui::transparent_black(), |d| d.hover(|s| s.bg(t.hover)))
        .on_mouse_down(MouseButton::Right, cx.listener(move |this, ev, w, cx| this.row_mouse_down(&r1, ev, w, cx)))
        .on_click(cx.listener(move |this, ev, w, cx| this.click_row(&r2, ev, w, cx)))
        .when(rename.is_none(), |d| d.on_drag(payload, move |d, _, _, cx| cx.new(|_| DragPreview(d.clone()))).external_drag_payload(|d: &DraggedFiles, _, cx| crate::views::file_list::external_payload(d, cx)))
        .when(is_dir, |d| {
            d.drag_over::<DraggedFiles>(move |s, _, _, _| s.bg(t.accent_soft)).on_drop(move |files: &DraggedFiles, w, cx| drop_files(files, uri.clone(), w, cx))
        })
        .child(file_icon(&e.name, e.is_dir, e.executable, 16., cx))
        .map(|d| match rename {
            Some(input) => d.child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .h(px(ROW_H - 6.))
                    .px(px(4.))
                    .items_center()
                    .rounded(px(4.))
                    .bg(t.layer2)
                    .border_1()
                    .border_color(t.accent)
                    .text_color(t.text)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(input),
            ),
            None => d.child(div().flex_1().min_w_0().truncate().child(e.name.clone())),
        })
        .when(is_dir, |d| d.child(icon(Icon::ChevronRight, px(11.), chevron)))
        .into_any_element()
}

/// Finder's preview column: the picture, what it is, how big, when it changed.
fn preview_column(list: &mut FileList, row: ItemRef, state: &Entity<ColumnsState>, t: &Theme, window: &mut Window, cx: &mut Context<FileList>) -> AnyElement {
    let e = &row.entry;
    let uri = list.with_tab(cx, |tab, _| tab.uri_of(&row, cx));
    let (bw, bh) = state.read(cx).preview_box;
    let side = if bw > 0. { bw.min(bh) } else { 240. }.clamp(48., 1024.);
    let viewer = cx.entity_id();
    let picture = thumb(&e.name, e.is_dir, e.executable, e.modified, &uri, side, Fit::Contain, (128. / side).min(0.78), viewer, window, cx);
    let s2 = state.clone();
    let probe = canvas(
        move |bounds, _, cx| {
            let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
            let (ow, oh) = s2.read(cx).preview_box;
            if (ow - w).abs() > 0.5 || (oh - h).abs() > 0.5 {
                let s3 = s2.clone();
                cx.defer(move |cx| {
                    s3.update(cx, |s, cx| {
                        s.preview_box = (w, h);
                        cx.notify();
                    })
                });
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .size_full();
    let mut dates: Vec<(&'static str, String)> = vec![];
    if e.created.is_some() {
        dates.push(("Created", format_date_full(e.created)));
    }
    if e.modified.is_some() {
        dates.push(("Modified", format_date_full(e.modified)));
    }
    let t2 = *t;
    div()
        .id("columns-preview")
        .flex()
        .flex_col()
        .flex_1()
        .min_w(px(300.))
        .h_full()
        .gap(px(8.))
        .p(px(16.))
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(|this, ev: &MouseDownEvent, w, cx| {
                cx.stop_propagation();
                window_focus(this, w, cx);
                let items = item_menu(cx);
                state::open_menu(cx, items, ev.position);
            }),
        )
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(div().relative().flex().flex_1().min_h_0().items_center().justify_center().overflow_hidden().child(probe).child(picture))
        .child(
            div()
                .flex_none()
                .pt(px(10.))
                .border_t_1()
                .border_color(t.stroke)
                .text_size(px(12.))
                .child(div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).text_color(t.text).line_clamp(2).child(e.name.clone()))
                .child(div().mt(px(2.)).text_color(t.text2).child(format!("{} · {}", type_label(e), format_size(e.size))))
                .child(div().flex().flex_col().gap(px(3.)).mt(px(8.)).children(dates.into_iter().map(move |(k, v)| {
                    div()
                        .flex()
                        .gap(px(12.))
                        .child(div().flex_none().text_color(t2.text3).child(k))
                        .child(div().flex_1().min_w_0().text_right().text_color(t2.text2).child(v))
                }))),
        )
        .into_any_element()
}

/// Right-click in a column other than the focused one: focus that column
/// (like Finder), select the item under the pointer, then show the same
/// menu the focused column would.
fn menu_in(list: &mut FileList, uri: String, name: Option<String>, at: Point<Pixels>, window: &mut Window, cx: &mut Context<FileList>) {
    let id = list.tab_id(cx);
    window_focus(list, window, cx);
    ws(cx).update(cx, |w, cx| w.navigate(id, &uri, name.clone(), cx));
    cx.spawn(async move |this, cx| {
        for _ in 0..100 {
            let ready = this
                .update(cx, |this, cx| {
                    this.with_tab(cx, |tab, _| {
                        let s = tab.source(cx);
                        let same = s.uri == uri || s.info.as_ref().is_some_and(|i| i.uri == uri);
                        if !same {
                            return Some(false);
                        }
                        if s.status != Status::Ready {
                            return None;
                        }
                        match &name {
                            Some(n) if !tab.visible(cx).iter().any(|e| e.entry.name == *n) => None,
                            _ => Some(true),
                        }
                    })
                })
                .ok()
                .flatten();
            match ready {
                Some(true) => {
                    let has_item = name.is_some();
                    let _ = this.update(cx, |_, cx| {
                        let items = if has_item { item_menu(cx) } else { background_menu(cx) };
                        state::open_menu(cx, items, at);
                    });
                    return;
                }
                Some(false) => return,
                None => cx.background_executor().timer(Duration::from_millis(30)).await,
            }
        }
    })
    .detach();
}
