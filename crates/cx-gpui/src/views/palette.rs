//! The command palette: fuzzy search over commands, open tabs, favorites,
//! recent folders, drives, devices, servers, workspaces and tags, plus "Go
//! to <path>" for anything that looks like a path. A port of
//! CommandPalette.svelte and fuzzy.ts.

use crate::commands::{self, COMMANDS};
use crate::folder::tag_uri;
use crate::format::{uri_name, uri_to_path};
use crate::icons::{icon, Icon};
use crate::settings::Settings;
use crate::state::{self, AppState};
use crate::theme::Theme;
use crate::ui::text_input::{TextInput, TextInputEvent};
use crate::views::sidebar::TAG_COLORS;
use crate::workspace::ws;
use gpui::{AnimationExt, 
    div, prelude::*, px, App, Context, Entity, FocusHandle, FontWeight, HighlightStyle, MouseButton, ScrollHandle, SharedString, StyledText, Subscription,
    Window,
};
use std::rc::Rc;

// ---- fuzzy matching ----

pub struct Match {
    pub score: f32,
    /// Char indices of the matched characters.
    pub positions: Vec<usize>,
}

fn lower(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

/// Subsequence match with bonuses for word starts and runs (fuzzy.ts).
pub fn fuzzy(query: &str, text: &str) -> Option<Match> {
    if query.is_empty() {
        return Some(Match { score: 0., positions: vec![] });
    }
    let orig: Vec<char> = text.chars().collect();
    let t: Vec<char> = orig.iter().map(|c| lower(*c)).collect();
    let q: Vec<char> = query.chars().map(lower).collect();
    let mut positions = Vec::new();
    let mut score = 0f32;
    let mut ti = 0usize;
    let mut prev: isize = -2;
    for &ch in &q {
        if ch == ' ' {
            continue;
        }
        let i = (ti..t.len()).find(|&i| t[i] == ch)?;
        let word_start = i == 0
            || matches!(t[i - 1], ' ' | '\t' | '/' | '_' | '-' | '.' | '·' | ':')
            || (orig[i] != t[i] && orig[i - 1] == t[i - 1]);
        score += 1. + if word_start { 6. } else { 0. } + if i as isize == prev + 1 { 4. } else { 0. } - ((i - ti) as f32 * 0.05).min(3.);
        positions.push(i);
        prev = i as isize;
        ti = i + 1;
    }
    score -= orig.len() as f32 * 0.02 + positions.first().copied().unwrap_or(0) as f32 * 0.1;
    if t.starts_with(&q) {
        score += 10.;
    }
    Some(Match { score, positions })
}

/// Does the query look like a path or URI ("~", "/", "\\", "C:\", "smb://")?
fn looks_like_path(q: &str) -> bool {
    if q.starts_with('~') || q.starts_with('/') || q.starts_with("\\\\") {
        return true;
    }
    let b = q.as_bytes();
    if b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/') {
        return true;
    }
    match q.find("://") {
        Some(i) if i > 0 => q[..i].chars().all(|c| c.is_alphanumeric() || c == '_'),
        _ => false,
    }
}

// ---- entries ----

type Run = Rc<dyn Fn(&mut Window, &mut App)>;

struct Entry {
    label: String,
    detail: Option<String>,
    icon: Icon,
    kind: &'static str,
    keys: Option<String>,
    /// Ranks recently used commands and folders higher (0 = not recent).
    boost: f32,
    run: Run,
}

fn go(uri: String) -> Run {
    Rc::new(move |_, cx| {
        let u = uri.clone();
        ws(cx).update(cx, |w, cx| w.navigate_active(&u, cx));
    })
}

fn collect(cx: &App) -> Vec<Entry> {
    let mut out = Vec::new();
    let s = Settings::get(cx);
    // Newest first: the first recent entry gets the biggest boost.
    let recent_cmd = |id: &str| s.recent_commands.iter().position(|x| x == id).map(|i| 12. - (i.min(10) as f32)).unwrap_or(0.);
    for c in COMMANDS.iter() {
        if !(c.when)(cx) || (c.hidden)(cx) {
            continue;
        }
        let k = commands::keys_for(c, cx).into_iter().next();
        let id = c.id;
        out.push(Entry {
            label: c.label.to_string(),
            detail: Some(c.group.label().to_string()),
            icon: c.icon.unwrap_or(Icon::Command),
            kind: "Command",
            keys: k.map(|k| commands::format_combo(&k)),
            boost: recent_cmd(id),
            run: Rc::new(move |w, cx| commands::run(id, w, cx)),
        });
    }
    let w = ws(cx).read(cx);
    let panes = if w.dual(cx) { 2 } else { 1 };
    for p in 0..panes {
        for t in &w.panes[p].tabs {
            let title = t.title(cx);
            let id = t.id;
            out.push(Entry {
                label: if title.is_empty() { "Tab".into() } else { title },
                detail: t.source(cx).info.as_ref().map(|i| i.display.clone()),
                icon: Icon::Folder,
                kind: "Tab",
                keys: None,
                boost: 0.,
                run: Rc::new(move |_, cx| {
                    ws(cx).update(cx, |w, cx| {
                        w.focus_pane(p, cx);
                        w.activate_tab(p, id, cx);
                    })
                }),
            });
        }
    }
    let entry = |label: String, detail: Option<String>, icon: Icon, kind: &'static str, boost: f32, run: Run| Entry { label, detail, icon, kind, keys: None, boost, run };
    if let Some(places) = &w.places {
        for f in &places.favorites {
            out.push(entry(f.name.clone(), Some(uri_to_path(&f.uri)), Icon::from_key(f.icon).unwrap_or(Icon::Folder), "Favorite", 0., go(f.uri.clone())));
        }
    }
    for b in &s.bookmarks {
        out.push(entry(b.name.clone(), Some(uri_to_path(&b.uri)), Icon::Star, "Favorite", 0., go(b.uri.clone())));
    }
    for (i, r) in s.recent.iter().enumerate() {
        let name = uri_name(r);
        out.push(entry(if name.is_empty() { r.clone() } else { name }, Some(uri_to_path(r)), Icon::Folder, "Recent", 8. - (i as f32 * 0.5).min(7.), go(r.clone())));
    }
    if let Some(places) = &w.places {
        for v in &places.volumes {
            out.push(entry(v.name.clone(), Some(uri_to_path(&v.uri)), Icon::Drive, "Drive", 0., go(v.uri.clone())));
        }
    }
    for d in AppState::get(cx).devices.read(cx).list.iter().filter(|d| !d.is_self()) {
        for sv in &d.services {
            out.push(entry(format!("{} — {}", d.name, sv.label), Some(sv.uri.clone()), Icon::Server, "Device", 0., go(sv.uri.clone())));
        }
    }
    for sv in &s.servers {
        out.push(entry(sv.name.clone(), Some(sv.uri.clone()), Icon::Server, "Server", 0., go(sv.uri.clone())));
    }
    for saved in &s.workspaces {
        let snap = saved.clone();
        out.push(entry(
            format!("Open workspace “{}”", saved.name),
            None,
            Icon::Columns,
            "Workspace",
            0.,
            Rc::new(move |_, cx| {
                let snap = snap.clone();
                ws(cx).update(cx, |w, cx| w.restore(&snap, cx));
            }),
        ));
    }
    for (tag, _) in TAG_COLORS {
        out.push(entry(format!("Tag: {tag}"), None, Icon::Tag, "Tag", 0., go(tag_uri(tag))));
    }
    out
}

// ---- the view ----

struct Hit {
    /// Index into `entries`, or None for the "Go to <path>" row.
    entry: Option<usize>,
    positions: Vec<usize>,
}

pub struct Palette {
    input: Entity<TextInput>,
    entries: Vec<Entry>,
    hits: Vec<Hit>,
    path: Option<String>,
    active: usize,
    scroll: ScrollHandle,
    focus: FocusHandle,
    focused: bool,
    /// Enter was pressed: run the active row on the next render (needs the window).
    pending: bool,
    _sub: Subscription,
}

impl Palette {
    fn new(cx: &mut Context<Self>) -> Palette {
        let input = cx.new(|cx| TextInput::new(cx).with_placeholder("Type a command, folder, device or path…"));
        let sub = cx.subscribe(&input, |p: &mut Palette, _, e: &TextInputEvent, cx| match e {
            TextInputEvent::Changed(_) => {
                p.refilter(cx);
                cx.notify();
            }
            TextInputEvent::Down => p.step(1, cx),
            TextInputEvent::Up => p.step(-1, cx),
            TextInputEvent::Cancel => close(cx),
            TextInputEvent::Submit => {
                // Running a command needs the window: done on the next render.
                p.pending = true;
                cx.notify();
            }
            _ => {}
        });
        let mut p = Palette {
            input,
            entries: collect(cx),
            hits: vec![],
            path: None,
            active: 0,
            scroll: ScrollHandle::new(),
            focus: cx.focus_handle(),
            focused: false,
            pending: false,
            _sub: sub,
        };
        p.refilter(cx);
        p
    }

    fn refilter(&mut self, cx: &App) {
        let q = self.input.read(cx).text().trim().to_string();
        let mut scored: Vec<(f32, Hit)> = self
            .entries
            .iter()
            .enumerate()
            .filter_map(|(i, e)| {
                let (score, positions) = match fuzzy(&q, &e.label) {
                    Some(m) => (m.score, m.positions),
                    None => (fuzzy(&q, e.detail.as_deref()?)?.score - 8., vec![]),
                };
                // Typed: best match first, nudged by recent use. Empty: what you used last on top.
                let rank = if q.is_empty() { e.boost } else { score + e.boost * 0.5 };
                Some((rank, Hit { entry: Some(i), positions }))
            })
            .collect();
        scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
        let mut hits: Vec<Hit> = scored.into_iter().take(60).map(|(_, h)| h).collect();
        self.path = None;
        if looks_like_path(&q) {
            hits.insert(0, Hit { entry: None, positions: vec![] });
            self.path = Some(q);
        }
        self.hits = hits;
        self.active = 0;
        self.scroll.scroll_to_item(0);
    }

    fn step(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.hits.is_empty() {
            return;
        }
        self.active = (self.active as isize + delta).clamp(0, self.hits.len() as isize - 1) as usize;
        self.scroll.scroll_to_item(self.active);
        cx.notify();
    }

    fn choose(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(h) = self.hits.get(i) else { return };
        let run = match h.entry {
            Some(e) => self.entries[e].run.clone(),
            None => go(self.path.clone().unwrap_or_default()),
        };
        close(cx);
        run(window, cx);
    }
}

impl Render for Palette {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.focused {
            self.focused = true;
            let input = self.input.clone();
            input.update(cx, |i, cx| i.focus(window, cx));
        }
        if std::mem::take(&mut self.pending) {
            let i = self.active;
            self.choose(i, window, cx);
        }
        let t = *Theme::get(cx);
        let hl = HighlightStyle { color: Some(t.accent), font_weight: Some(FontWeight::SEMIBOLD), ..Default::default() };
        let rows: Vec<gpui::AnyElement> = self
            .hits
            .iter()
            .enumerate()
            .map(|(i, h)| {
                let (label, detail, ic, kind, keys) = match h.entry {
                    Some(e) => {
                        let e = &self.entries[e];
                        (e.label.clone(), e.detail.clone(), e.icon, e.kind, e.keys.clone())
                    }
                    None => (format!("Go to {}", self.path.clone().unwrap_or_default()), None, Icon::Forward, "Path", None),
                };
                // Char positions → byte ranges for highlighting.
                let ranges: Vec<(std::ops::Range<usize>, HighlightStyle)> = label
                    .char_indices()
                    .enumerate()
                    .filter(|(ci, _)| h.positions.contains(ci))
                    .map(|(_, (b, c))| (b..b + c.len_utf8(), hl))
                    .collect();
                let active = i == self.active;
                div()
                    .id(("palette-row", i))
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(10.))
                    .w_full()
                    .h(px(32.))
                    .px(px(10.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .when(active, |d| d.bg(t.sel))
                    .on_mouse_move(cx.listener(move |p, _, _, cx| {
                        if p.active != i {
                            p.active = i;
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |p, _, w, cx| p.choose(i, w, cx)))
                    .child(div().flex_none().child(icon(ic, px(16.), t.text2)))
                    .child(div().flex_none().whitespace_nowrap().child(StyledText::new(SharedString::from(label)).with_highlights(ranges)))
                    .child(div().flex_1().min_w_0().truncate().text_size(px(12.)).text_color(t.text3).children(detail))
                    .map(|d| match keys {
                        Some(k) => d.child(div().flex_none().ml_auto().px(px(6.)).py(px(2.)).rounded(px(4.)).bg(t.hover).text_size(px(11.)).text_color(t.text2).child(k)),
                        None if kind != "Command" => d.child(div().flex_none().ml_auto().text_size(px(11.)).text_color(t.text3).child(kind)),
                        None => d,
                    })
                    .into_any_element()
            })
            .collect();
        let empty = rows.is_empty();

        div()
            .absolute()
            .inset_0()
            .key_context("Palette")
            .track_focus(&self.focus)
            .child(
                div()
                    .id("palette-backdrop")
                    .absolute()
                    .inset_0()
                    .bg(gpui::hsla(0., 0., 0., 0.12))
                    .occlude()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| close(cx))
                    .on_mouse_down(MouseButton::Right, |_, _, cx| close(cx)),
            )
            .child(
                div().absolute().top(px(72.)).left_0().right_0().flex().justify_center().child(
                    div()
                        .id("palette")
                        .occlude()
                        .w(px(640.))
                        .max_w(gpui::relative(0.95))
                        .flex()
                        .flex_col()
                        .rounded(px(12.))
                        .bg(t.flyout)
                        .border_1()
                        .border_color(t.stroke_strong)
                        .shadow_2xl()
                        .overflow_hidden()
                        .text_size(px(13.))
                        .text_color(t.text)
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(10.))
                                .px(px(16.))
                                .h(px(50.))
                                .border_b_1()
                                .border_color(t.stroke)
                                .child(icon(Icon::Search, px(16.), t.text3))
                                .child(div().flex_1().text_size(px(15.)).child(self.input.clone())),
                        )
                        .child(
                            div()
                                .id("palette-results")
                                .flex()
                                .flex_col()
                                .max_h(px(420.))
                                .overflow_y_scroll()
                                .track_scroll(&self.scroll)
                                .p(px(6.))
                                .children(rows)
                                .when(empty, |d| d.child(div().p(px(20.)).flex().justify_center().text_color(t.text3).child("No matches"))),
                        ).with_animation("palette-pop", crate::ui::pop_in(), |el, d| el.opacity(d).mt(px(-6. * (1. - d))))),
            )
    }
}

fn close(cx: &mut App) {
    state::update_ui(cx, |u| {
        u.palette = None;
        u.focus_list_request = true;
    });
}

/// Open the palette, or close it when it's open.
pub fn toggle(_: &mut Window, cx: &mut App) {
    if state::ui(cx).palette.is_some() {
        close(cx);
        return;
    }
    let view = cx.new(Palette::new);
    state::update_ui(cx, |u| u.palette = Some(view.into()));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fuzzy_ranks() {
        assert!(fuzzy("xyz", "New folder").is_none());
        let a = fuzzy("nf", "New folder").unwrap();
        assert_eq!(a.positions, vec![0, 4]);
        assert!(fuzzy("new", "New tab").unwrap().score > fuzzy("new", "Rename multiple").map(|m| m.score).unwrap_or(-1e9));
        assert!(looks_like_path("~/x") && looks_like_path("smb://h/") && looks_like_path("C:\\") && !looks_like_path("copy"));
    }
}
