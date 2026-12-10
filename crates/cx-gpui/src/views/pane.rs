//! A pane: its tab strip (in dual mode), address bar and file list.

use crate::commands::shortcut;
use crate::file_icon::file_icon;
use crate::folder::SourceKind;
use crate::icons::{icon, Icon};
use crate::settings::Settings;
use crate::state::{self, MenuItem};
use crate::theme::{with_alpha, Theme};
use crate::ui::tooltip;
use crate::views::address_bar::AddressBar;
use crate::views::file_list::{drop_files, DraggedFiles, FileList};
use crate::workspace::{ws, Tab};
use gpui::{div, prelude::*, px, AnyElement, App, Context, Entity, MouseButton, SharedString, Subscription, Window};

pub struct PaneView {
    pub pane: usize,
    pub address: Entity<AddressBar>,
    pub list: Entity<FileList>,
    _subs: Vec<Subscription>,
}

impl PaneView {
    pub fn new(pane: usize, window: &mut Window, cx: &mut Context<Self>) -> PaneView {
        let address = cx.new(|cx| AddressBar::new(pane, window, cx));
        let list = cx.new(|cx| FileList::new(pane, cx));
        let subs = vec![cx.observe(&ws(cx), |_, _, cx| cx.notify())];
        PaneView { pane, address, list, _subs: subs }
    }
}

/// A tab being dragged to another position.
#[derive(Clone)]
pub struct DraggedTab {
    pub id: u64,
    pub title: SharedString,
}

impl Render for DraggedTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = Theme::get(cx);
        div().px(px(10.)).py(px(5.)).rounded(px(6.)).bg(t.flyout).border_1().border_color(t.stroke_strong).shadow_md().text_size(px(12.)).text_color(t.text).child(self.title.clone())
    }
}

fn tab_icon(tab: &Tab, cx: &App) -> Option<Icon> {
    let s = tab.source(cx);
    match s.kind {
        SourceKind::Home => return Some(Icon::Home),
        SourceKind::Search => return Some(if s.uri.starts_with("cx:tag") { Icon::Tag } else { Icon::Search }),
        SourceKind::Compare => return Some(Icon::Sync),
        SourceKind::Sharing => return Some(Icon::Share),
        _ => {}
    }
    let c = s.info.as_ref().map(|i| &i.crumbs)?;
    if c.len() == 1 && c[0].icon == "home" {
        return Some(Icon::Home);
    }
    match c.last()?.icon {
        "server" | "share" => Some(Icon::Server),
        "archive" => Some(Icon::Archive),
        "cloud" => Some(Icon::Cloud),
        _ => None,
    }
}

fn tab_menu(pane: usize, id: u64, cx: &App) -> Vec<MenuItem> {
    let w = ws(cx).read(cx);
    let p = &w.panes[pane];
    let i = p.tabs.iter().position(|t| t.id == id).unwrap_or(0);
    let many = p.tabs.len() > 1;
    let last = i + 1 == p.tabs.len();
    let (uri, view) = p.tabs.get(i).map(|t| (t.folder.read(cx).uri.clone(), t.view)).unwrap_or_default();
    let dual = w.dual(cx);
    let u1 = uri.clone();
    let u2 = uri.clone();
    let mut v = vec![
        MenuItem::new("New tab", move |_, cx| ws(cx).update(cx, |w, cx| {
            w.focus_pane(pane, cx);
            w.add_tab(pane, crate::folder::HOME_URI, true, None, None, cx);
        }))
        .icon(Icon::Plus)
        .shortcut(shortcut("tab.new", cx)),
        MenuItem::new("Duplicate tab", move |_, cx| ws(cx).update(cx, |w, cx| {
            w.focus_pane(pane, cx);
            w.add_tab(pane, &u1, true, Some(view), Some(i + 1), cx);
        }))
        .icon(Icon::Copy),
    ];
    if dual {
        v.push(
            MenuItem::new("Open in other pane", move |_, cx| ws(cx).update(cx, |w, cx| {
                let o = 1 - pane;
                w.focus_pane(o, cx);
                w.add_tab(o, &u2, true, Some(view), None, cx);
            }))
            .icon(Icon::Columns),
        );
    }
    v.extend([
        MenuItem::Separator,
        MenuItem::new("Close tab", move |_, cx| ws(cx).update(cx, |w, cx| w.close_tab(Some(id), cx))).shortcut(shortcut("tab.close", cx)),
        MenuItem::new("Close other tabs", move |_, cx| ws(cx).update(cx, |w, cx| w.close_others(id, false, cx))).enabled(many),
        MenuItem::new("Close tabs to the right", move |_, cx| ws(cx).update(cx, |w, cx| w.close_others(id, true, cx))).enabled(!last),
        MenuItem::Separator,
        MenuItem::new("Reopen closed tab", move |_, cx| ws(cx).update(cx, |w, cx| {
            w.focus_pane(pane, cx);
            w.reopen_closed(cx)
        }))
        .shortcut(shortcut("tab.reopen", cx))
        .enabled(!p.closed.is_empty()),
    ]);
    v
}

/// The tabs of `pane`, plus a "+" button. Used in the title bar (single pane)
/// and above each pane (dual).
pub fn tab_strip(pane: usize, in_titlebar: bool, cx: &App) -> AnyElement {
    let t = *Theme::get(cx);
    let w = ws(cx).read(cx);
    let p = &w.panes[pane];
    let pane_active = !w.dual(cx) || w.active_pane == pane;
    let n = p.tabs.len();
    div()
        .flex()
        .flex_1()
        .min_w_0()
        .items_end()
        .gap(px(2.))
        .h_full()
        .children(p.tabs.iter().enumerate().map(|(i, tab)| {
            let id = tab.id;
            let active = id == p.active;
            let title: SharedString = {
                let s = tab.title(cx);
                if s.is_empty() { "Loading…".into() } else { s.into() }
            };
            let display = tab.source(cx).info.as_ref().map(|i| i.display.clone()).unwrap_or_default();
            let writable = tab.writable(cx);
            let dir = tab.dir_uri(cx);
            let ic = tab_icon(tab, cx);
            let dragged = DraggedTab { id, title: title.clone() };
            div()
                .id(SharedString::from(format!("tab-{id}")))
                .group("tab")
                .relative()
                .flex()
                .items_center()
                .gap(px(7.))
                .h(px(if in_titlebar { 34. } else { 32. }))
                .min_w(px(80.))
                .max_w(px(220.))
                .flex_1()
                .pl(px(10.))
                .pr(px(4.))
                .rounded_t(px(8.))
                .text_size(px(12.5))
                .when(active, |d| {
                    d.bg(t.layer)
                        .text_color(t.text)
                        .when(!in_titlebar, |d| d.border_1().border_b_0().border_color(t.stroke))
                })
                .when(!active, |d| d.text_color(t.text2).hover(|s| s.bg(with_alpha(t.text, 0.05))))
                .when(active && pane_active && !in_titlebar && w.dual(cx), |d| d.child(div().absolute().top_0().left(px(8.)).right(px(8.)).h(px(2.)).rounded_full().bg(t.accent)))
                .tooltip(tooltip(display))
                .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                    ws(cx).update(cx, |w, cx| {
                        w.focus_pane(pane, cx);
                        w.activate_tab(pane, id, cx);
                    });
                    crate::commands::focus_list(cx);
                })
                .on_mouse_down(MouseButton::Middle, move |_, _, cx| ws(cx).update(cx, |w, cx| w.close_tab(Some(id), cx)))
                .on_mouse_down(MouseButton::Right, move |e, _, cx| {
                    cx.stop_propagation();
                    let items = tab_menu(pane, id, cx);
                    state::open_menu(cx, items, e.position);
                })
                .on_drag(dragged, |d, _, _, cx| cx.new(|_| d.clone()))
                .drag_over::<DraggedTab>(move |s, _, _, _| s.bg(with_alpha(t.accent, 0.15)))
                .on_drop(move |d: &DraggedTab, _, cx| {
                    let from = d.id;
                    ws(cx).update(cx, |w, cx| {
                        if w.pane_of(from) == pane {
                            w.move_tab(from, i, cx)
                        } else {
                            // Across panes: open there, close here.
                            let tab = w.tab(from).map(|t| (t.folder.read(cx).uri.clone(), t.view));
                            if let Some((uri, view)) = tab {
                                w.add_tab(pane, &uri, true, Some(view), Some(i), cx);
                                w.close_tab(Some(from), cx);
                            }
                        }
                    })
                })
                .when(writable, |d| {
                    d.drag_over::<DraggedFiles>(move |s, _, _, _| s.bg(with_alpha(t.accent, 0.2)))
                        .on_drop(move |f: &DraggedFiles, w, cx| drop_files(f, dir.clone(), w, cx))
                })
                .child(match ic {
                    Some(ic) => icon(ic, px(15.), t.text2).flex_none().into_any_element(),
                    None => file_icon("", true, false, 16., cx),
                })
                .child(div().flex_1().min_w_0().truncate().child(title))
                .child(
                    div()
                        .id(SharedString::from(format!("tab-close-{id}")))
                        .flex_none()
                        .size(px(20.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(4.))
                        .when(!active && n > 1, |d| d.invisible().group_hover("tab", |s| s.visible()))
                        .hover(|s| s.bg(t.hover))
                        .tooltip(tooltip(format!("Close tab ({})", shortcut("tab.close", cx).unwrap_or_default())))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(move |_, _, cx| ws(cx).update(cx, |w, cx| w.close_tab(Some(id), cx)))
                        .child(icon(Icon::Close, px(12.), t.text2)),
                )
        }))
        .child(
            div()
                .id(("new-tab", pane))
                .flex_none()
                .self_center()
                .size(px(28.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.))
                .hover(|s| s.bg(t.hover))
                .tooltip(tooltip(format!("New tab ({})", shortcut("tab.new", cx).unwrap_or_default())))
                .on_click(move |_, _, cx| {
                    ws(cx).update(cx, |w, cx| {
                        w.focus_pane(pane, cx);
                        w.add_tab(pane, crate::folder::HOME_URI, true, None, None, cx);
                    })
                })
                .child(icon(Icon::Plus, px(14.), t.text2)),
        )
        .into_any_element()
}

impl Render for PaneView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *Theme::get(cx);
        let dual = Settings::get(cx).dual;
        let pane = self.pane;
        let active = !dual || ws(cx).read(cx).active_pane == pane;
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                if dual {
                    ws(cx).update(cx, |w, cx| {
                        if w.active_pane != pane {
                            w.focus_pane(pane, cx)
                        }
                    })
                }
            })
            .when(dual, |d| d.child(div().flex().flex_none().h(px(38.)).px(px(6.)).pt(px(4.)).bg(t.chrome).child(tab_strip(pane, false, cx))))
            .child(self.address.clone())
            .child(div().h(px(1.)).bg(t.stroke).flex_none())
            .child(self.list.clone())
            .when(dual && !active, |d| d.opacity(0.92))
    }
}
