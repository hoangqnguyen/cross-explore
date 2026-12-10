//! Total Commander's "Synchronize dirs": compare two folders (any mix of
//! local, network and peer locations) and copy what's missing or newer.
//! A port of CompareView.svelte; the tab's URI is `cx:compare?left=…&right=…`.

use super::file_list::FileList;
use crate::backend::{self, error_text};
use crate::file_icon::file_icon;
use crate::folder::cx_params;
use crate::format::{format_date, format_size, now_ms, uri_name};
use crate::icons::{icon, Icon};
use crate::state::{toast, toast_error, AppState};
use crate::theme::{hex, Theme};
use crate::ui::{checkbox, tooltip};
use cx_core::Entry;
use cx_transfer::{DiffItem, DiffKind, SyncDirection};
use gpui::{div, prelude::*, px, uniform_list, AnyElement, App, Context, Entity, Hsla, SharedString, Task, UniformListScrollHandle, Window};
use std::sync::Arc;

pub struct CompareState {
    left: String,
    right: String,
    by_content: bool,
    show_same: bool,
    /// None while comparing.
    items: Option<Arc<Vec<DiffItem>>>,
    error: Option<String>,
    /// What the current result was computed for.
    loaded_for: Option<(String, String, bool)>,
    scroll: UniformListScrollHandle,
    _task: Option<Task<()>>,
}

impl CompareState {
    fn new() -> CompareState {
        CompareState {
            left: String::new(),
            right: String::new(),
            by_content: false,
            show_same: false,
            items: None,
            error: None,
            loaded_for: None,
            scroll: UniformListScrollHandle::new(),
            _task: None,
        }
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        self.items = None;
        self.error = None;
        let key = (self.left.clone(), self.right.clone(), self.by_content);
        self.loaded_for = Some(key.clone());
        let (l, r, by) = key.clone();
        let fut = backend::run(cx, move |e| async move { e.compare_dirs(&l, &r, by).await });
        self._task = Some(cx.spawn(async move |this, cx| {
            let res = fut.await;
            let _ = this.update(cx, |s, cx| {
                if s.loaded_for.as_ref() != Some(&key) {
                    return;
                }
                match res {
                    Ok(v) => s.items = Some(Arc::new(v)),
                    Err(e) => s.error = Some(error_text(&e)),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Copy missing and newer files one way or both. Like the web UI,
    /// "different" items (no safe winner) are never copied.
    fn sync(&self, dir: SyncDirection, cx: &mut App) {
        let Some(items) = &self.items else { return };
        let kinds: &[DiffKind] = match dir {
            SyncDirection::LeftToRight => &[DiffKind::LeftOnly, DiffKind::NewerLeft],
            SyncDirection::RightToLeft => &[DiffKind::RightOnly, DiffKind::NewerRight],
            SyncDirection::Both => &[DiffKind::LeftOnly, DiffKind::NewerLeft, DiffKind::RightOnly, DiffKind::NewerRight],
        };
        let diff: Vec<DiffItem> = items.iter().filter(|i| kinds.contains(&i.kind)).cloned().collect();
        if diff.is_empty() {
            toast(cx, "Nothing to copy");
            return;
        }
        match backend::engine(cx).sync_dirs(&self.left, &self.right, &diff, dir) {
            Ok(ids) if ids.is_empty() => toast(cx, "Nothing to copy"),
            Ok(_) => {
                let t = AppState::get(cx).transfers.clone();
                t.update(cx, |t, cx| {
                    t.flyout_open = true;
                    cx.notify();
                });
            }
            Err(e) => toast_error(cx, error_text(&e)),
        }
    }
}

struct Symbol {
    icon: Icon,
    label: &'static str,
    tone: Tone,
}

#[derive(Clone, Copy, PartialEq)]
enum Tone {
    Left,
    Right,
    Diff,
    Same,
}

fn symbol(k: DiffKind) -> Symbol {
    match k {
        DiffKind::LeftOnly => Symbol { icon: Icon::Forward, label: "Only on the left", tone: Tone::Left },
        DiffKind::RightOnly => Symbol { icon: Icon::Back, label: "Only on the right", tone: Tone::Right },
        DiffKind::NewerLeft => Symbol { icon: Icon::Forward, label: "Newer on the left", tone: Tone::Left },
        DiffKind::NewerRight => Symbol { icon: Icon::Back, label: "Newer on the right", tone: Tone::Right },
        DiffKind::Different => Symbol { icon: Icon::Diff, label: "Different", tone: Tone::Diff },
        DiffKind::Same => Symbol { icon: Icon::Check, label: "Identical", tone: Tone::Same },
    }
}

const KIND_ORDER: [DiffKind; 6] = [DiffKind::LeftOnly, DiffKind::RightOnly, DiffKind::NewerLeft, DiffKind::NewerRight, DiffKind::Different, DiffKind::Same];

fn tone_color(tone: Tone, cx: &App) -> Hsla {
    let t = Theme::get(cx);
    match tone {
        Tone::Left => t.accent,
        Tone::Right => hex("#c2410c"),
        Tone::Diff => t.danger,
        Tone::Same => t.text3,
    }
}

fn bar_button(id: &'static str, i: Icon, label: &str, title: &'static str, cx: &App) -> gpui::Stateful<gpui::Div> {
    let t = *Theme::get(cx);
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(6.))
        .h(px(28.))
        .px(px(10.))
        .rounded(px(6.))
        .bg(t.layer2)
        .border_1()
        .border_color(t.stroke_strong)
        .cursor_pointer()
        .hover(|s| s.bg(t.hover))
        .tooltip(tooltip(title))
        .child(icon(i, px(14.), t.text))
        .when(!label.is_empty(), |d| d.child(label.to_string()))
}

fn cell(e: Option<&Entry>, rel: &str, now: i64, cx: &App) -> AnyElement {
    let t = *Theme::get(cx);
    let base = div().flex().flex_1().min_w_0().h_full().items_center().gap(px(8.)).px(px(8.)).rounded(px(4.));
    match e {
        Some(e) => base
            .child(file_icon(&e.name, e.is_dir, e.executable, 16., cx))
            .child(div().flex_1().min_w_0().truncate().child(rel.to_string()))
            .child(
                div()
                    .flex_none()
                    .text_size(px(11.5))
                    .text_color(t.text3)
                    .child(format!("{} · {}", if e.is_dir { String::new() } else { format_size(e.size) }, format_date(e.modified, now, false))),
            )
            .into_any_element(),
        // Missing on this side: a hatched look in the web UI; a soft fill here.
        None => base.bg(t.hover).into_any_element(),
    }
}

pub fn render(list: &mut FileList, window: &mut Window, cx: &mut Context<FileList>) -> AnyElement {
    let t = *Theme::get(cx);
    let uri = list.with_tab(cx, |tab, _| tab.source(cx).uri.clone());
    let p = cx_params(&uri);
    let (left, right) = (p.get("left").cloned().unwrap_or_default(), p.get("right").cloned().unwrap_or_default());
    let state: Entity<CompareState> = window.use_keyed_state(("compare-view", list.pane), cx, |_, _| CompareState::new());
    {
        let (l, r) = (left.clone(), right.clone());
        state.update(cx, |s, cx| {
            s.left = l;
            s.right = r;
            let want = (s.left.clone(), s.right.clone(), s.by_content);
            if s.loaded_for.as_ref() != Some(&want) {
                s.load(cx);
            }
        });
    }
    let s = state.read(cx);
    let items = s.items.clone();
    let error = s.error.clone();
    let show_same = s.show_same;
    let by_content = s.by_content;
    let scroll = s.scroll.clone();

    let shown: Arc<Vec<DiffItem>> = Arc::new(items.as_ref().map(|v| v.iter().filter(|i| show_same || i.kind != DiffKind::Same).cloned().collect()).unwrap_or_default());
    let mut counts: Vec<(DiffKind, usize)> = vec![];
    if let Some(v) = &items {
        for k in KIND_ORDER {
            let n = v.iter().filter(|i| i.kind == k).count();
            if n > 0 {
                counts.push((k, n));
            }
        }
    }

    let side = |label: String, right_side: bool| {
        div()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(px(6.))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .overflow_hidden()
            .whitespace_nowrap()
            .when(right_side, |d| d.justify_end())
            .when(!right_side, |d| d.child(icon(Icon::Folder, px(14.), t.text2)))
            .child(div().truncate().child(label))
            .when(right_side, |d| d.child(icon(Icon::Folder, px(14.), t.text2)))
    };
    let name_or = |u: &str| {
        let n = uri_name(u);
        if n.is_empty() {
            u.to_string()
        } else {
            n
        }
    };

    let (s1, s2, s3, s4, s5, s6) = (state.clone(), state.clone(), state.clone(), state.clone(), state.clone(), state.clone());
    let bar = div()
        .flex()
        .items_center()
        .gap(px(12.))
        .px(px(16.))
        .py(px(10.))
        .border_b_1()
        .border_color(t.stroke)
        .child(side(name_or(&left), false).id("cmp-left").tooltip(tooltip(left.clone())))
        .child(
            div()
                .flex()
                .flex_none()
                .gap(px(6.))
                .child(bar_button("cmp-right", Icon::Forward, "Update right", "Copy missing and newer files to the right", cx).on_click(move |_, _, cx| {
                    let st = s1.clone();
                    st.update(cx, |s, cx| s.sync(SyncDirection::LeftToRight, cx))
                }))
                .child(bar_button("cmp-both", Icon::Sync, "Sync both", "Copy missing and newer files both ways", cx).on_click(move |_, _, cx| {
                    let st = s2.clone();
                    st.update(cx, |s, cx| s.sync(SyncDirection::Both, cx))
                }))
                .child(bar_button("cmp-left-btn", Icon::Back, "Update left", "Copy missing and newer files to the left", cx).on_click(move |_, _, cx| {
                    let st = s3.clone();
                    st.update(cx, |s, cx| s.sync(SyncDirection::RightToLeft, cx))
                })),
        )
        .child(side(name_or(&right), true).id("cmp-rightname").tooltip(tooltip(right.clone())));

    let filters = div()
        .flex()
        .items_center()
        .gap(px(16.))
        .px(px(16.))
        .py(px(6.))
        .text_size(px(12.))
        .text_color(t.text2)
        .border_b_1()
        .border_color(t.stroke)
        .child(checkbox("cmp-same", show_same, "Show identical", cx, move |_, _, cx| {
            s4.update(cx, |s, cx| {
                s.show_same = !s.show_same;
                cx.notify();
            })
        }))
        .child(checkbox("cmp-content", by_content, "Compare contents", cx, move |_, _, cx| {
            s5.update(cx, |s, cx| {
                s.by_content = !s.by_content;
                s.load(cx);
            })
        }))
        .child(div().flex().flex_1().gap(px(10.)).children(counts.iter().map(|(k, n)| {
            let sym = symbol(*k);
            let color = if matches!(sym.tone, Tone::Left | Tone::Right) { tone_color(sym.tone, cx) } else { t.text2 };
            div().text_color(color).child(format!("{n} {}", sym.label.to_lowercase()))
        })))
        .child(bar_button("cmp-reload", Icon::Reload, "", "Compare again", cx).on_click(move |_, _, cx| s6.update(cx, |s, cx| s.load(cx))));

    let msg = |text: String| div().flex().justify_center().p(px(40.)).text_color(t.text3).child(text).into_any_element();
    let body = if let Some(e) = error {
        msg(e)
    } else if items.is_none() {
        msg("Comparing…".into())
    } else if shown.is_empty() {
        msg("The folders are identical".into())
    } else {
        let rows = shown.clone();
        let now = now_ms();
        uniform_list("compare-rows", rows.len(), move |range: std::ops::Range<usize>, _, cx: &mut App| {
            let t = *Theme::get(cx);
            range
                .map(|i| {
                    let it = &rows[i];
                    let sym = symbol(it.kind);
                    div()
                        .id(("cmp-row", i))
                        .flex()
                        .items_center()
                        .w_full()
                        .h(px(30.))
                        .rounded(px(4.))
                        .hover(|s| s.bg(t.hover))
                        .child(cell(it.left.as_ref(), &it.rel_path, now, cx))
                        .child(
                            div()
                                .id(SharedString::from(format!("cmp-state-{i}")))
                                .w(px(36.))
                                .flex_none()
                                .flex()
                                .justify_center()
                                .tooltip(tooltip(sym.label))
                                .child(icon(sym.icon, px(14.), tone_color(sym.tone, cx))),
                        )
                        .child(cell(it.right.as_ref(), &it.rel_path, now, cx))
                        .into_any_element()
                })
                .collect()
        })
        .track_scroll(&scroll)
        .flex_1()
        .min_h_0()
        .px(px(12.))
        .py(px(4.))
        .into_any_element()
    };

    div().flex().flex_col().flex_1().min_h_0().text_size(px(13.)).text_color(t.text).child(bar).child(filters).child(body).into_any_element()
}
