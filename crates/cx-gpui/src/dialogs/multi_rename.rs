//! Rename multiple: a port of MultiRenameDialog.svelte, Total Commander's
//! multi-rename tool. Masks with tokens, find & replace (plain or regular
//! expression), case changes and a counter, with a live preview of every
//! new name before anything changes.

use super::controls::select;
use crate::backend::{self, error_text};
use crate::folder::{ItemRef, SourceKind};
use crate::state::{close_dialog, toast, toast_error, AppState};
use crate::theme::{mono_font, with_alpha, Theme};
use crate::ui::modal::{labeled, modal_frame, ModalConfirm};
use crate::ui::text_input::{field, TextInput, TextInputEvent};
use crate::ui::{button, checkbox, ButtonKind};
use crate::workspace::ws;
use chrono::{Datelike, Local, TimeZone, Timelike};
use cx_transfer::UndoOp;
use gpui::{div, prelude::*, px, uniform_list, App, Context, Entity, FocusHandle, FontWeight, SharedString, Subscription, Window};
use regex::Regex;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::LazyLock;

#[derive(Clone, Copy, PartialEq, Eq)]
enum CaseMode {
    Keep,
    Lower,
    Upper,
    Title,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Problem {
    None,
    Invalid,
    Duplicate,
}

struct Row {
    item: ItemRef,
    to: String,
    problem: Problem,
}

pub struct MultiRenameDialog {
    tab_id: u64,
    dir_uri: String,
    folder_title: String,
    reload_after: bool,
    items: Vec<ItemRef>,
    /// Lower-cased names in the folder that aren't being renamed.
    others: HashSet<String>,
    name_mask: Entity<TextInput>,
    ext_mask: Entity<TextInput>,
    search: Entity<TextInput>,
    replace: Entity<TextInput>,
    start: Entity<TextInput>,
    step: Entity<TextInput>,
    digits: Entity<TextInput>,
    regex: bool,
    case: CaseMode,
    busy: bool,
    rows: Rc<Vec<Row>>,
    focus: FocusHandle,
    focused: bool,
    pending_submit: bool,
    _subs: Vec<Subscription>,
}

/// Rename the selected items (or, with one or none selected, every visible one).
pub fn show(_: &mut Window, cx: &mut App) {
    let w = ws(cx);
    let w = w.read(cx);
    let tab = w.active_tab(cx);
    let sel = tab.selected_entries(cx);
    let items: Vec<ItemRef> = if sel.len() > 1 { sel } else { tab.visible(cx).iter().cloned().collect() };
    if items.is_empty() {
        toast(cx, "Nothing to rename here");
        return;
    }
    let src = tab.source(cx);
    let renaming: HashSet<String> = items.iter().map(|e| e.entry.name.to_lowercase()).collect();
    let others = src.items.iter().map(|e| e.entry.name.to_lowercase()).filter(|n| !renaming.contains(n)).collect();
    let reload_after = src.kind != SourceKind::Folder || src.live != Some(cx_engine::WatchMode::Live);
    let (tab_id, dir_uri, folder_title) = (tab.id, tab.dir_uri(cx), tab.title(cx));

    let view = cx.new(|cx: &mut Context<MultiRenameDialog>| {
        let input = |cx: &mut Context<MultiRenameDialog>, text: &str| cx.new(|cx| TextInput::new(cx).with_text(text.to_string()));
        let name_mask = input(cx, "[N]");
        let ext_mask = input(cx, "[E]");
        let search = input(cx, "");
        let replace = input(cx, "");
        let start = input(cx, "1");
        let step = input(cx, "1");
        let digits = input(cx, "2");
        let subs = [&name_mask, &ext_mask, &search, &replace, &start, &step, &digits]
            .into_iter()
            .map(|i| {
                cx.subscribe(i, |d: &mut MultiRenameDialog, _, e: &TextInputEvent, cx| match e {
                    TextInputEvent::Changed(_) => d.refresh(cx),
                    TextInputEvent::Submit => {
                        // Needs the window: handled on the next render.
                        d.pending_submit = true;
                        cx.notify();
                    }
                    TextInputEvent::Cancel => close_dialog(cx),
                    _ => cx.notify(),
                })
            })
            .collect();
        let mut d = MultiRenameDialog {
            tab_id,
            dir_uri,
            folder_title,
            reload_after,
            items,
            others,
            name_mask,
            ext_mask,
            search,
            replace,
            start,
            step,
            digits,
            regex: false,
            case: CaseMode::Keep,
            busy: false,
            rows: Rc::new(vec![]),
            focus: cx.focus_handle(),
            focused: false,
            pending_submit: false,
            _subs: subs,
        };
        d.refresh(cx);
        d
    });
    crate::state::open_dialog(cx, view.into());
}

fn pad(n: i64, d: usize) -> String {
    if n < 0 {
        format!("-{:0>d$}", -n, d = d.saturating_sub(1))
    } else {
        format!("{n:0>d$}")
    }
}

fn split(name: &str, is_dir: bool) -> (String, String) {
    match name.rfind('.') {
        Some(i) if !is_dir && i > 0 => (name[..i].to_string(), name[i + 1..].to_string()),
        _ => (name.to_string(), String::new()),
    }
}

static TOKEN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[(N|E)(\d+)?(?:-(\d+))?\]|\[C\]|\[YMD\]|\[hms\]|\[P\]").unwrap());
static TITLE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(^|[\s_\-.(])(\p{L})").unwrap());

struct Opts<'a> {
    name_mask: String,
    ext_mask: String,
    search: String,
    replace: String,
    re: Option<Regex>,
    case: CaseMode,
    start: i64,
    step: i64,
    digits: usize,
    folder: &'a str,
}

fn apply_mask(mask: &str, stem: &str, ext: &str, i: usize, e: &ItemRef, o: &Opts) -> String {
    let d = e.entry.modified.and_then(|ms| Local.timestamp_millis_opt(ms).single());
    TOKEN
        .replace_all(mask, |c: &regex::Captures| {
            let m = &c[0];
            match m {
                "[C]" => pad(o.start + i as i64 * o.step, o.digits),
                "[YMD]" => d.map(|d| format!("{}-{:02}-{:02}", d.year(), d.month(), d.day())).unwrap_or_default(),
                "[hms]" => d.map(|d| format!("{:02}.{:02}.{:02}", d.hour(), d.minute(), d.second())).unwrap_or_default(),
                "[P]" => o.folder.to_string(),
                _ => {
                    let src: Vec<char> = if &c[1] == "N" { stem.chars().collect() } else { ext.chars().collect() };
                    let Some(a) = c.get(2) else { return src.iter().collect() };
                    let from = a.as_str().parse::<usize>().unwrap_or(1).saturating_sub(1);
                    match c.get(3) {
                        Some(b) => {
                            let to = b.as_str().parse::<usize>().unwrap_or(0).min(src.len());
                            if from >= to {
                                String::new()
                            } else {
                                src[from..to].iter().collect()
                            }
                        }
                        None => src.get(from).map(|c| c.to_string()).unwrap_or_default(),
                    }
                }
            }
        })
        .into_owned()
}

fn transform(e: &ItemRef, i: usize, o: &Opts) -> String {
    let (stem, ext) = split(&e.entry.name, e.entry.is_dir);
    let name = apply_mask(&o.name_mask, &stem, &ext, i, e, o);
    let new_ext = if e.entry.is_dir { String::new() } else { apply_mask(&o.ext_mask, &stem, &ext, i, e, o) };
    let mut full = if new_ext.is_empty() { name } else { format!("{name}.{new_ext}") };
    if !o.search.is_empty() {
        full = match &o.re {
            Some(re) => re.replace_all(&full, o.replace.as_str()).into_owned(),
            None => full.replace(&o.search, &o.replace),
        };
    }
    match o.case {
        CaseMode::Keep => full,
        CaseMode::Lower => full.to_lowercase(),
        CaseMode::Upper => full.to_uppercase(),
        CaseMode::Title => TITLE.replace_all(&full.to_lowercase(), |c: &regex::Captures| format!("{}{}", &c[1], c[2].to_uppercase())).into_owned(),
    }
}

impl MultiRenameDialog {
    fn num(&self, input: &Entity<TextInput>, default: i64, cx: &App) -> i64 {
        input.read(cx).text().trim().parse().unwrap_or(default)
    }

    /// Recompute the preview and the problems in it.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let search = self.search.read(cx).text();
        let regex_bad = self.regex && !search.is_empty() && Regex::new(&search).is_err();
        let o = Opts {
            name_mask: self.name_mask.read(cx).text(),
            ext_mask: self.ext_mask.read(cx).text(),
            re: if self.regex && !search.is_empty() { Regex::new(&search).ok() } else { None },
            // With a broken regular expression nothing is searched yet.
            search: if regex_bad { String::new() } else { search },
            replace: self.replace.read(cx).text(),
            case: self.case,
            start: self.num(&self.start, 1, cx),
            step: self.num(&self.step, 1, cx),
            digits: self.num(&self.digits, 2, cx).clamp(1, 9) as usize,
            folder: &self.folder_title,
        };
        let tos: Vec<String> = self.items.iter().enumerate().map(|(i, e)| transform(e, i, &o)).collect();
        let mut counts: HashMap<String, usize> = HashMap::new();
        for to in &tos {
            *counts.entry(to.to_lowercase()).or_default() += 1;
        }
        let rows = self
            .items
            .iter()
            .zip(tos)
            .map(|(e, to)| {
                let lower = to.to_lowercase();
                let problem = if to.is_empty() || to.contains('/') || to.contains('\0') {
                    Problem::Invalid
                } else if counts.get(&lower).copied().unwrap_or(0) > 1 || self.others.contains(&lower) {
                    Problem::Duplicate
                } else {
                    Problem::None
                };
                Row { item: e.clone(), to, problem }
            })
            .collect();
        self.rows = Rc::new(rows);
        cx.notify();
    }

    fn changes(&self) -> usize {
        self.rows.iter().filter(|r| r.to != r.item.entry.name).count()
    }

    fn blocked(&self) -> bool {
        self.rows.iter().any(|r| r.problem != Problem::None)
    }

    fn add_token(&mut self, token: &str, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.name_mask.read(cx).text() + token;
        self.name_mask.update(cx, |i, cx| {
            i.set_text_and_emit(text, cx);
            i.focus(window, cx);
        });
    }

    fn apply(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.blocked() || self.changes() == 0 {
            return;
        }
        self.busy = true;
        cx.notify();
        let stamp = crate::format::now_ms();
        // (dir, from, temporary, to) for every name that changes.
        let plan: Vec<(String, String, String, String)> = self
            .rows
            .iter()
            .filter(|r| r.to != r.item.entry.name)
            .enumerate()
            .map(|(i, r)| (r.item.parent.clone().unwrap_or_else(|| self.dir_uri.clone()), r.item.entry.name.clone(), format!(".cx-rename-{stamp}-{i}"), r.to.clone()))
            .collect();
        let new_keys: Vec<String> = self
            .rows
            .iter()
            .filter(|r| r.to != r.item.entry.name)
            .map(|r| match &r.item.uri {
                Some(u) => crate::format::child_uri(&crate::format::uri_parent(u), &r.to),
                None => r.to.clone(),
            })
            .collect();
        let fut = backend::run(cx, move |e| async move {
            // Two phases so swaps (a→b, b→a) never collide.
            for (dir, from, tmp, _) in &plan {
                e.rename(dir, from, tmp).await?;
            }
            let mut done = vec![];
            for (dir, from, tmp, to) in &plan {
                e.rename(dir, tmp, to).await?;
                done.push(UndoOp::Rename { dir: dir.clone(), from: from.clone(), to: to.clone() });
            }
            Ok::<_, cx_core::CxError>(done)
        });
        let (tab_id, reload) = (self.tab_id, self.reload_after);
        cx.spawn(async move |this, cx| {
            let r = fut.await;
            let _ = this.update(cx, |d: &mut MultiRenameDialog, cx| match r {
                Ok(done) => {
                    let n = done.len();
                    let tr = AppState::get(cx).transfers.clone();
                    tr.update(cx, |t, _| t.push_undo(format!("Rename {n} items"), done));
                    toast(cx, format!("Renamed {n} {}", if n == 1 { "item" } else { "items" }));
                    ws(cx).update(cx, |w, cx| {
                        if let Some(t) = w.tab_mut(tab_id) {
                            t.selection = new_keys.into_iter().collect();
                            t.cursor = None;
                        }
                        if reload {
                            w.reload(tab_id, cx);
                        }
                        cx.notify();
                    });
                    close_dialog(cx);
                }
                Err(e) => {
                    toast_error(cx, format!("Rename stopped: {}", error_text(&e)));
                    d.busy = false;
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

impl Render for MultiRenameDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.pending_submit) {
            self.apply(cx);
        }
        if !self.focused {
            self.focused = true;
            let i = self.name_mask.clone();
            i.update(cx, |i, cx| {
                i.select_all_text(cx);
                i.focus(window, cx);
            });
        }
        let t = *Theme::get(cx);

        let grow = |d: gpui::Div, g: f32| {
            let mut d = d.flex_basis(px(0.)).min_w_0();
            d.style().flex_grow = Some(g);
            d
        };
        let grid = div()
            .flex()
            .gap(px(10.))
            .child(grow(labeled("Name", field(&self.name_mask, window, cx), cx), 2.))
            .child(grow(labeled("Extension", field(&self.ext_mask, window, cx), cx), 1.))
            .child(grow(labeled("Find", field(&self.search, window, cx), cx), 1.5))
            .child(grow(labeled("Replace with", field(&self.replace, window, cx), cx), 1.5));

        let inline = |label: &'static str, input: &Entity<TextInput>| {
            div().flex().items_center().gap(px(6.)).text_size(px(12.)).text_color(t.text2).child(label).child(field(input, window, cx).w(px(64.)))
        };
        let case = select(
            "case",
            vec![(CaseMode::Keep, "Unchanged".into()), (CaseMode::Lower, "lowercase".into()), (CaseMode::Upper, "UPPERCASE".into()), (CaseMode::Title, "Title Case".into())],
            self.case,
            cx,
            {
                let me = cx.entity().downgrade();
                move |v, _, cx| {
                    let _ = me.update(cx, |d, cx| {
                        d.case = v;
                        d.refresh(cx);
                    });
                }
            },
        );
        let opts = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(14.))
            .child(checkbox("regex", self.regex, "Regular expression", cx, cx.listener(|d, _, _, cx| {
                d.regex = !d.regex;
                d.refresh(cx);
            })))
            .child(div().flex().items_center().gap(px(6.)).text_size(px(12.)).text_color(t.text2).child("Case").child(case))
            .child(inline("Counter from", &self.start))
            .child(inline("step", &self.step))
            .child(inline("digits", &self.digits));

        const TOKENS: [(&str, &str); 7] = [("[N]", "name"), ("[N1-3]", "name chars 1–3"), ("[E]", "extension"), ("[C]", "counter"), ("[YMD]", "date"), ("[hms]", "time"), ("[P]", "folder")];
        let tokens = div().flex().flex_wrap().gap(px(6.)).my(px(10.)).children(TOKENS.iter().map(|&(tok, label)| {
            div()
                .id(tok)
                .flex()
                .items_center()
                .gap(px(4.))
                .px(px(8.))
                .py(px(3.))
                .rounded(px(10.))
                .bg(t.hover)
                .text_size(px(11.5))
                .cursor_pointer()
                .hover(|s| s.bg(t.pressed))
                .tooltip(crate::ui::tooltip(label))
                .child(div().font_family(mono_font()).child(tok))
                .child(div().text_color(t.text3).child(label))
                .on_click(cx.listener(move |d, _, w, cx| d.add_token(tok, w, cx)))
        }));

        let rows = self.rows.clone();
        let n = rows.len();
        let table_h = (n as f32 * 26. + 8.).min(280.);
        let table = div()
            .h(px(table_h))
            .rounded(px(6.))
            .border_1()
            .border_color(t.stroke)
            .p(px(4.))
            .child(
                uniform_list("rename-preview", n, move |range, _, cx| {
                    let t = *Theme::get(cx);
                    range
                        .filter_map(|i| rows.get(i).map(|r| (i, r)))
                        .map(|(i, r)| {
                            let changed = r.to != r.item.entry.name;
                            let bad = r.problem != Problem::None;
                            div()
                                .id(i)
                                .flex()
                                .items_center()
                                .w_full()
                                .h(px(26.))
                                .px(px(8.))
                                .rounded(px(4.))
                                .text_size(px(12.5))
                                .when(bad, |d| d.bg(with_alpha(t.danger, 0.12)))
                                .child(div().flex_1().min_w_0().truncate().text_color(t.text2).child(r.item.entry.name.clone()))
                                .child(div().w(px(24.)).flex_none().text_center().text_color(t.text3).child("→"))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .when(changed, |d| d.text_color(t.accent).font_weight(FontWeight::MEDIUM))
                                        .child(r.to.clone()),
                                )
                                .when(bad, |d| {
                                    d.child(div().flex_none().pl(px(8.)).text_size(px(11.)).text_color(t.danger).child(if r.problem == Problem::Duplicate { "name taken" } else { "invalid" }))
                                })
                        })
                        .collect()
                })
                .size_full(),
            );

        let changes = self.changes();
        let disabled = self.busy || self.blocked() || changes == 0;
        let footer = div()
            .flex()
            .flex_1()
            .items_center()
            .gap(px(8.))
            .child(div().flex_1().text_size(px(12.5)).text_color(t.text3).child(format!("{changes} will change")))
            .child(button("cancel", "Cancel", ButtonKind::Secondary, cx).on_click(|_, _, cx| close_dialog(cx)))
            .child(
                button("ok", if self.busy { "Renaming…" } else { "Rename" }, ButtonKind::Primary, cx)
                    .when(disabled, |b| b.opacity(0.5))
                    .on_click(cx.listener(|d, _, _, cx| d.apply(cx))),
            )
            .into_any_element();
        let body = div().flex().flex_col().child(grid).child(opts).child(tokens).child(table);
        let title: SharedString = format!("Rename {n} items").into();
        modal_frame(title, 760., &self.focus, body, Some(footer), cx).on_action(cx.listener(|d, _: &ModalConfirm, _, cx| d.apply(cx)))
    }
}
