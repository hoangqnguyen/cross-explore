//! A pane's address bar: back / forward / up, the breadcrumb (or a path
//! field with folder completion), the Live indicator and the filter box.

use crate::backend;
use crate::commands::{self, shortcut};
use crate::folder::{search_uri, SourceKind, SHARING_URI};
use crate::format::child_uri;
use crate::icons::{icon, Icon};
use crate::state::{self, MenuItem};
use crate::theme::{with_alpha, Theme};
use crate::ui::text_input::{TextInput, TextInputEvent};
use crate::ui::{icon_button, tooltip};
use crate::views::file_list::{drop_files, DraggedFiles};
use crate::workspace::ws;
use cx_engine::{ListEvent, WatchMode};
use gpui::{anchored, deferred, div, point, prelude::*, px, App, Context, Entity, MouseButton, Subscription, Task, Window};

pub struct AddressBar {
    pane: usize,
    editing: bool,
    path: Entity<TextInput>,
    filter: Entity<TextInput>,
    suggestions: Vec<(String, String)>,
    picked: Option<usize>,
    listed: Option<(String, Vec<(String, bool)>)>,
    complete_task: Option<Task<()>>,
    /// Width the breadcrumb had last frame: decides how many crumbs fit.
    crumbs_w: f32,
    _subs: Vec<Subscription>,
}

/// List the subfolders of `uri`: (name, hidden), sorted naturally.
pub fn subfolders(uri: String, cx: &App) -> impl std::future::Future<Output = Option<Vec<(String, bool)>>> {
    let fut = backend::run(cx, move |e| async move {
        let mut dirs = vec![];
        let r = e
            .list_dir(&uri, |ev| {
                if let ListEvent::Batch { entries } = ev {
                    dirs.extend(entries.into_iter().filter(|x| x.is_dir).map(|x| {
                        let h = x.hidden || x.name.starts_with('.');
                        (x.name, h)
                    }));
                }
                true
            })
            .await;
        r.ok().map(|_| dirs)
    });
    async move {
        let mut d = fut.await?;
        d.sort_by(|a, b| crate::sort::natural_cmp(&a.0, &b.0));
        Some(d)
    }
}

impl AddressBar {
    pub fn new(pane: usize, window: &mut Window, cx: &mut Context<Self>) -> AddressBar {
        let path = cx.new(|cx| {
            let mut i = TextInput::new(cx).with_placeholder("Path, ~/folder, smb://server/share, sftp://user@host…");
            i.tab_completes = true;
            i
        });
        let filter = cx.new(|cx| TextInput::new(cx).with_placeholder("Filter"));
        let subs = vec![
            cx.subscribe_in(&path, window, |this: &mut AddressBar, input, e: &TextInputEvent, window, cx| match e {
                TextInputEvent::Changed(_) => this.update_suggestions(cx),
                TextInputEvent::Submit => this.commit(window, cx),
                TextInputEvent::Cancel => {
                    if !this.suggestions.is_empty() {
                        this.suggestions.clear();
                        this.picked = None;
                        cx.notify();
                    } else {
                        this.stop_editing(window, cx);
                    }
                }
                TextInputEvent::Complete => {
                    if !this.suggestions.is_empty() {
                        this.accept(this.picked.unwrap_or(0), window, cx);
                    }
                }
                TextInputEvent::Up | TextInputEvent::Down => {
                    let n = this.suggestions.len();
                    if n > 0 {
                        let down = *e == TextInputEvent::Down;
                        this.picked = Some(match (this.picked, down) {
                            (None, true) => 0,
                            (None, false) => n - 1,
                            (Some(p), true) => (p + 1) % n,
                            (Some(p), false) => (p + n - 1) % n,
                        });
                        cx.notify();
                    }
                }
                TextInputEvent::Blur => {
                    if this.editing && !input.read(cx).is_focused(window) {
                        this.editing = false;
                        this.suggestions.clear();
                        cx.notify();
                    }
                }
                _ => {}
            }),
            cx.subscribe_in(&filter, window, |this: &mut AddressBar, input, e: &TextInputEvent, window, cx| {
                let pane = this.pane;
                match e {
                    TextInputEvent::Changed(text) => {
                        let text = text.clone();
                        ws(cx).update(cx, |w, cx| {
                            let id = w.panes[pane].active;
                            if let Some(t) = w.tab_mut(id) {
                                t.filter = text;
                                cx.notify();
                            }
                        });
                    }
                    TextInputEvent::Submit => {
                        let text = input.read(cx).text();
                        if window.modifiers().secondary(cx) && !text.trim().is_empty() {
                            let dir = ws(cx).read(cx).panes[pane].active_tab().dir_uri(cx);
                            let uri = search_uri(&dir, text.trim(), false);
                            ws(cx).update(cx, |w, cx| {
                                let id = w.panes[pane].active;
                                w.navigate(id, &uri, None, cx)
                            });
                        }
                        commands::focus_list(cx);
                    }
                    TextInputEvent::Down => commands::focus_list(cx),
                    TextInputEvent::Cancel => {
                        input.update(cx, |i, cx| i.set_text_and_emit("", cx));
                        commands::focus_list(cx);
                    }
                    _ => {}
                }
            }),
            cx.observe(&ws(cx), |_, _, cx| cx.notify()),
        ];
        AddressBar { pane, editing: false, path, filter, suggestions: vec![], picked: None, listed: None, complete_task: None, crumbs_w: 0., _subs: subs }
    }

    pub fn edit_path(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (display, folder) = {
            let w = ws(cx).read(cx);
            let s = w.panes[self.pane].active_tab().source(cx);
            (s.info.as_ref().map(|i| i.display.clone()).unwrap_or_default(), s.kind == SourceKind::Folder)
        };
        self.editing = true;
        self.suggestions.clear();
        self.picked = None;
        self.listed = None;
        self.path.update(cx, |i, cx| {
            i.set_text(if folder { display } else { String::new() }, cx);
            i.select_all_text(cx);
            i.focus(window, cx);
        });
        cx.notify();
    }

    pub fn focus_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.filter.update(cx, |i, cx| {
            i.select_all_text(cx);
            i.focus(window, cx)
        });
    }

    fn stop_editing(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.editing = false;
        self.suggestions.clear();
        commands::focus_list(cx);
        cx.notify();
    }

    fn commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target = match self.picked.and_then(|p| self.suggestions.get(p)) {
            Some((_, path)) => path.clone(),
            None => self.path.read(cx).text(),
        };
        let target = target.trim().to_string();
        self.stop_editing(window, cx);
        if target.is_empty() {
            return;
        }
        let pane = self.pane;
        ws(cx).update(cx, |w, cx| {
            let id = w.panes[pane].active;
            w.navigate(id, &target, None, cx)
        });
    }

    fn accept(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, path)) = self.suggestions.get(i).cloned() else { return };
        self.path.update(cx, |p, cx| {
            p.set_text(path, cx);
            p.focus(window, cx);
        });
        self.update_suggestions(cx);
    }

    fn update_suggestions(&mut self, cx: &mut Context<Self>) {
        self.picked = None;
        let text = self.path.read(cx).text();
        let Some(i) = text.rfind(['/', '\\']) else {
            self.suggestions.clear();
            cx.notify();
            return;
        };
        let parent = text[..=i].to_string();
        if parent.ends_with("://") || parent.ends_with(":/") {
            self.suggestions.clear();
            return;
        }
        let prefix = text[i + 1..].to_string();
        let sep = text[i..=i].to_string();
        let show = move |this: &mut AddressBar, dirs: &[(String, bool)], cx: &mut Context<Self>| {
            let p = prefix.to_lowercase();
            let hidden = p.starts_with('.');
            this.suggestions = dirs
                .iter()
                .filter(|(n, h)| (hidden || !h) && n.to_lowercase().starts_with(&p) && *n != prefix)
                .take(12)
                .map(|(n, _)| (n.clone(), format!("{parent}{n}{sep}")))
                .collect();
            cx.notify();
        };
        if let Some((lp, dirs)) = &self.listed {
            if *lp == text[..=i] {
                let dirs = dirs.clone();
                show(self, &dirs, cx);
                return;
            }
        }
        let parent_uri = text[..=i].to_string();
        let fut = subfolders(parent_uri.clone(), cx);
        self.complete_task = Some(cx.spawn(async move |this, cx| {
            let dirs = fut.await.unwrap_or_default();
            let _ = this.update(cx, |this, cx| {
                if !this.editing {
                    return;
                }
                this.listed = Some((parent_uri, dirs.clone()));
                show(this, &dirs, cx);
            });
        }));
    }

    fn crumb_menu(&self, uri: String, position: gpui::Point<gpui::Pixels>, cx: &mut Context<Self>) {
        let pane = self.pane;
        let fut = subfolders(uri.clone(), cx);
        cx.spawn(async move |_, cx| {
            let dirs = fut.await.unwrap_or_default();
            cx.update(|cx| {
                let items: Vec<MenuItem> = if dirs.iter().any(|d| !d.1) {
                    dirs.into_iter()
                        .filter(|d| !d.1)
                        .take(60)
                        .map(|(name, _)| {
                            let u = child_uri(&uri, &name);
                            MenuItem::new(name, move |_, cx| {
                                let u = u.clone();
                                ws(cx).update(cx, |w, cx| {
                                    let id = w.panes[pane].active;
                                    w.navigate(id, &u, None, cx)
                                })
                            })
                            .icon(Icon::Folder)
                        })
                        .collect()
                } else {
                    vec![MenuItem::new("No subfolders", |_, _| {}).enabled(false)]
                };
                state::open_menu(cx, items, position);
            });
        })
        .detach();
    }
}

impl Render for AddressBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *Theme::get(cx);
        let pane = self.pane;
        // Requests from commands (⌘L, ⌘F).
        let (edit_req, filter_req) = {
            let u = state::ui(cx);
            (u.edit_path_request == Some(pane), u.focus_filter_request == Some(pane))
        };
        if edit_req {
            state::update_ui(cx, |u| u.edit_path_request = None);
            self.edit_path(window, cx);
        }
        if filter_req {
            state::update_ui(cx, |u| u.focus_filter_request = None);
            self.focus_filter(window, cx);
        }
        let w = ws(cx).read(cx);
        let tab = w.panes[pane].active_tab();
        let src = tab.source(cx);
        let info = src.info.clone();
        let kind = src.kind;
        let loading = src.refreshing || src.status == crate::folder::Status::Loading;
        let live = src.live;
        let (can_back, can_fwd) = (tab.can_back(), tab.can_forward());
        let has_parent = info.as_ref().is_some_and(|i| i.parent.is_some());
        let filter_text = tab.filter.clone();
        let name = info.as_ref().map(|i| i.name.clone()).unwrap_or_default();
        let compact = t.compact;
        // Keep the filter field in step with the tab (switching tabs, Esc in the list).
        if self.filter.read(cx).text() != filter_text {
            self.filter.update(cx, |i, cx| i.set_text(filter_text.clone(), cx));
        }
        self.filter.update(cx, |i, _| i.placeholder = format!("Filter {name}").into());

        let nav = |id: &'static str, i: Icon, enabled: bool, cmd: &'static str, label: &'static str, cx: &App| {
            let tip = match shortcut(cmd, cx) {
                Some(s) => format!("{label} ({s})"),
                None => label.to_string(),
            };
            icon_button(id, i, enabled, cx).size(px(if compact { 28. } else { 32. })).tooltip(tooltip(tip)).on_click(move |_, w, cx| {
                if enabled {
                    let p = pane;
                    ws(cx).update(cx, |ws, cx| ws.focus_pane(p, cx));
                    commands::run(cmd, w, cx)
                }
            })
        };

        let crumbs_el = if self.editing {
            div()
                .relative()
                .flex()
                .flex_1()
                .items_center()
                .h_full()
                .px(px(10.))
                .child(self.path.clone())
                .when(!self.suggestions.is_empty(), |d| {
                    let picked = self.picked;
                    d.child(
                        deferred(
                            anchored().child(
                                div()
                                    .occlude()
                                    .mt(px(34.))
                                    .ml(px(-10.))
                                    .w(px(420.))
                                    .p(px(4.))
                                    .rounded(px(8.))
                                    .bg(t.flyout)
                                    .border_1()
                                    .border_color(t.stroke_strong)
                                    .shadow_lg()
                                    .text_size(px(13.))
                                    .children(self.suggestions.iter().enumerate().map(|(i, (n, _))| {
                                        div()
                                            .id(("sugg", i))
                                            .flex()
                                            .items_center()
                                            .gap(px(8.))
                                            .h(px(28.))
                                            .px(px(8.))
                                            .rounded(px(5.))
                                            .text_color(t.text)
                                            .when(picked == Some(i), |d| d.bg(t.hover))
                                            .hover(|s| s.bg(t.hover))
                                            .cursor_pointer()
                                            .child(icon(Icon::Folder, px(14.), t.text2))
                                            .child(n.clone())
                                            .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, w, cx| {
                                                cx.stop_propagation();
                                                this.accept(i, w, cx)
                                            }))
                                    }))
                                    .child(div().px(px(8.)).pt(px(4.)).text_size(px(11.)).text_color(t.text3).child("Tab to complete · Enter to go")),
                            ),
                        )
                        .with_priority(1),
                    )
                })
                .into_any_element()
        } else {
            let crumbs = info.as_ref().map(|i| i.crumbs.clone()).unwrap_or_default();
            let last = crumbs.len().saturating_sub(1);
            let mut row = div()
                .id(("crumbs", pane))
                .flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .h_full()
                .px(px(4.))
                .overflow_hidden()
                .cursor_text()
                .tooltip(tooltip(format!("Click to type a path ({})", shortcut("nav.editPath", cx).unwrap_or_default())))
                .on_click(cx.listener(|this, _, w, cx| this.edit_path(w, cx)));
            // A deep path keeps its first crumb and its last three; the ones
            // between fold into "…", which lists them.
            // Estimate each crumb's width and keep as many trailing crumbs as fit
            // (always the first and the current one).
            let est = |c: &cx_core::location::Crumb| c.label.chars().count() as f32 * 7.3 + 12. + 18. + if c.icon == "folder" || c.icon == "share" { 0. } else { 19. };
            let avail = if self.crumbs_w > 0. { self.crumbs_w - 8. } else { f32::MAX };
            let n = crumbs.len();
            let mut keep_from = 1;
            if n > 2 {
                let mut used = est(&crumbs[0]) + est(&crumbs[n - 1]);
                keep_from = n - 1;
                while keep_from > 1 && used + est(&crumbs[keep_from - 1]) + if keep_from - 1 > 1 { 34. } else { 0. } <= avail {
                    used += est(&crumbs[keep_from - 1]);
                    keep_from -= 1;
                }
            }
            let hidden: Vec<(String, String)> = crumbs[1..keep_from.max(1)].iter().map(|c| (c.uri.clone(), c.label.to_string())).collect();
            let weak = cx.entity().downgrade();
            row = row.child(
                gpui::canvas(
                    move |bounds, _, cx| {
                        let w = f32::from(bounds.size.width);
                        if let Some(e) = weak.upgrade() {
                            e.update(cx, |a, cx| {
                                if (a.crumbs_w - w).abs() > 1. {
                                    a.crumbs_w = w;
                                    cx.notify();
                                }
                            });
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            );
            for (i, c) in crumbs.iter().enumerate() {
                if !hidden.is_empty() && i >= 1 && i < keep_from {
                    if i == 1 {
                        let list = hidden.clone();
                        row = row
                            .child(div().flex_none().px(px(2.)).child(icon(Icon::ChevronRight, px(12.), t.text3)))
                            .child(
                                div()
                                    .id("crumb-more")
                                    .flex_none()
                                    .h(px(24.))
                                    .px(px(6.))
                                    .flex()
                                    .items_center()
                                    .rounded(px(5.))
                                    .text_color(t.text2)
                                    .hover(|s| s.bg(t.hover))
                                    .cursor_pointer()
                                    .child("…")
                                    .on_click(cx.listener(move |_, e: &gpui::ClickEvent, _, cx| {
                                        cx.stop_propagation();
                                        let items = list
                                            .iter()
                                            .map(|(u, label)| {
                                                let u = u.clone();
                                                crate::state::MenuItem::new(label.clone(), move |_, cx| {
                                                    let u = u.clone();
                                                    ws(cx).update(cx, |w, cx| {
                                                        let id = w.panes[pane].active;
                                                        w.navigate(id, &u, None, cx)
                                                    })
                                                })
                                                .icon(Icon::Folder)
                                            })
                                            .collect();
                                        let pos = e.position();
                                        crate::state::open_menu(cx, items, point(pos.x - px(8.), pos.y + px(14.)));
                                    })),
                            );
                    }
                    continue;
                }
                if i > 0 {
                    let parent = crumbs[i - 1].uri.clone();
                    row = row.child(
                        div()
                            .id(("sep", i))
                            .flex_none()
                            .px(px(2.))
                            .py(px(4.))
                            .rounded(px(4.))
                            .hover(|s| s.bg(t.hover))
                            .cursor_pointer()
                            .child(icon(Icon::ChevronRight, px(12.), t.text3))
                            .on_click(cx.listener(move |this, e: &gpui::ClickEvent, _, cx| {
                                cx.stop_propagation();
                                let pos = e.position();
                                this.crumb_menu(parent.clone(), point(pos.x - px(8.), pos.y + px(14.)), cx)
                            })),
                    );
                }
                let ic = if c.uri == SHARING_URI {
                    Some(Icon::Share)
                } else {
                    match c.icon {
                        "folder" | "share" => None,
                        k => Icon::from_key(k),
                    }
                };
                let uri = c.uri.clone();
                let droppable = !matches!(c.icon, "search" | "tag");
                let drop_uri = c.uri.clone();
                row = row.child(
                    div()
                        .id(("crumb", i))
                        .flex()
                        // The current folder keeps its name; the others give way when room runs out.
                        .when(i == last, |d| d.flex_none())
                        .when(i != last, |d| d.flex_shrink_1().min_w_0().overflow_hidden())
                        .items_center()
                        .gap(px(5.))
                        .h(px(24.))
                        .px(px(6.))
                        .rounded(px(5.))
                        .text_color(if i == last { t.text } else { t.text2 })
                        .when(i == last, |d| d.font_weight(gpui::FontWeight::MEDIUM))
                        .hover(|s| s.bg(t.hover))
                        .cursor_pointer()
                        .when_some(ic, |d, ic| d.child(icon(ic, px(14.), t.text2)))
                        .child(div().min_w_0().truncate().child(c.label.clone()))
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.stop_propagation();
                            let u = uri.clone();
                            ws(cx).update(cx, |w, cx| {
                                let id = w.panes[pane].active;
                                w.navigate(id, &u, None, cx)
                            })
                        }))
                        .when(droppable, |d| {
                            d.drag_over::<DraggedFiles>(move |s, _, _, _| s.bg(with_alpha(t.accent, 0.2)))
                                .on_drop(move |f: &DraggedFiles, w, cx| drop_files(f, drop_uri.clone(), w, cx))
                        }),
                );
            }
            row.into_any_element()
        };

        let state_el = if self.editing {
            None
        } else if loading {
            Some(div().flex_none().px(px(8.)).child(crate::ui::spinner(14., cx)).into_any_element())
        } else {
            live.map(|m| {
                let (color, label, tip) = match m {
                    WatchMode::Live => (t.live, "Live", "Live: changes to this folder appear automatically"),
                    _ => (t.warning, "Auto", "This server can't push changes, so the folder is checked every few seconds"),
                };
                div()
                    .id("live")
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(5.))
                    .px(px(8.))
                    .text_size(px(12.))
                    .text_color(t.text2)
                    .tooltip(tooltip(tip))
                    .child(div().size(px(7.)).rounded_full().bg(color))
                    .when(!compact, |d| d.child(label))
                    .into_any_element()
            })
        };

        let show_filter = !matches!(kind, SourceKind::Home | SourceKind::Compare | SourceKind::Sharing);
        let filter_focused = self.filter.read(cx).is_focused(window);
        let path_focused = self.editing;
        let filter_active = !filter_text.is_empty();

        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .h(px(if compact { 38. } else { 44. }))
            .pl(px(6.))
            .pr(px(10.))
            .bg(t.layer)
            .text_size(px(13.))
            .child(
                div()
                    .flex()
                    .gap(px(2.))
                    .child(nav("back", Icon::Back, can_back, "nav.back", "Back", cx))
                    .child(nav("fwd", Icon::Forward, can_fwd, "nav.forward", "Forward", cx))
                    .child(nav("up", Icon::Up, has_parent, "nav.up", if cfg!(target_os = "macos") { "Enclosing folder" } else { "Up" }, cx)),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .h(px(if compact { 28. } else { 32. }))
                    .rounded(px(6.))
                    .bg(t.layer2)
                    .border_1()
                    .border_color(if path_focused { t.accent } else { t.stroke_strong })
                    .child(crumbs_el)
                    .children(state_el),
            )
            .when(show_filter, |d| {
                let pane = self.pane;
                d.child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(6.))
                        .w(px(if filter_focused || filter_active { 260. } else { 200. }))
                        .h(px(if compact { 28. } else { 32. }))
                        .px(px(10.))
                        .rounded(px(6.))
                        .bg(t.layer2)
                        .border_1()
                        .border_color(if filter_focused { t.accent } else if filter_active { with_alpha(t.accent, 0.6) } else { t.stroke_strong })
                        .child(icon(Icon::Search, px(14.), t.text3))
                        .child(self.filter.clone())
                        .when(filter_active, |d| {
                            d.child(
                                div()
                                    .id("deep")
                                    .p(px(3.))
                                    .rounded(px(4.))
                                    .hover(|s| s.bg(t.hover))
                                    .cursor_pointer()
                                    .tooltip(tooltip(format!("Search subfolders too ({}Enter)", if cfg!(target_os = "macos") { "⌘" } else { "Ctrl+" })))
                                    .child(icon(Icon::Radar, px(13.), t.text2))
                                    .on_click(move |_, _, cx| {
                                        let w = ws(cx).read(cx);
                                        let tab = w.panes[pane].active_tab();
                                        let uri = search_uri(&tab.dir_uri(cx), tab.filter.trim(), false);
                                        ws(cx).update(cx, |w, cx| {
                                            let id = w.panes[pane].active;
                                            w.navigate(id, &uri, None, cx)
                                        });
                                    }),
                            )
                            .child(
                                div()
                                    .id("clear")
                                    .p(px(3.))
                                    .rounded(px(4.))
                                    .hover(|s| s.bg(t.hover))
                                    .cursor_pointer()
                                    .child(icon(Icon::Close, px(12.), t.text2))
                                    .on_click(cx.listener(|this, _, _, cx| this.filter.update(cx, |i, cx| i.set_text_and_emit("", cx)))),
                            )
                        }),
                )
            })
    }
}
