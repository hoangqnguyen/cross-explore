//! The command bar: New folder, clipboard and file actions, Sort / View /
//! More menus, recently used commands, and the preview toggle.

use crate::commands::{self, by_id, enabled, item, item_as, shortcut};
use crate::icons::{icon, Icon};
use crate::settings::{Settings, ViewMode};
use crate::state::{self, MenuItem};
use crate::theme::Theme;
use crate::ui::{separator_v, tool_button, tooltip};
use crate::views::file_list::sort_menu;
use crate::workspace::ws;
use gpui::{div, point, prelude::*, px, AnyElement, App, ClickEvent, ElementId, SharedString, Window};

fn tip(id: &str, cx: &App) -> String {
    let label = by_id(id).map(|c| c.label).unwrap_or("");
    match shortcut(id, cx) {
        Some(s) => format!("{label} ({s})"),
        None => label.to_string(),
    }
}

fn below(e: &ClickEvent) -> gpui::Point<gpui::Pixels> {
    let p = e.position();
    point(p.x - px(12.), p.y + px(16.))
}

fn view_menu(cx: &App) -> Vec<MenuItem> {
    let s = Settings::get(cx);
    let w = ws(cx).read(cx);
    let tab = w.active_tab(cx);
    let v = |id: &'static str, m: ViewMode| {
        let mut it = item(id, cx).checked(tab.view == m);
        if let MenuItem::Action { icon, .. } = &mut it {
            *icon = None;
        }
        it
    };
    let mut items = vec![
        v("view.details", ViewMode::Details),
        v("view.icons", ViewMode::Icons),
        v("view.columns", ViewMode::Columns),
        v("view.gallery", ViewMode::Gallery),
        MenuItem::Separator,
        item_as("view.preview", "Preview pane", cx).checked(s.preview_pane),
        item_as("pane.dual", "Dual pane", cx).checked(s.dual),
        MenuItem::Separator,
        item_as("view.hidden", "Hidden items", cx).checked(s.show_hidden),
        item_as("view.compact", "Compact spacing", cx).checked(s.compact),
        item_as("view.stripes", "Alternating row colors", cx).checked(s.stripes),
        item_as("view.pathBar", "Path bar", cx).checked(s.path_bar),
    ];
    if !tab.expanded.is_empty() {
        items.push(MenuItem::Separator);
        items.push(item("view.collapseAll", cx));
    }
    for i in items.iter_mut() {
        if let MenuItem::Action { icon, checked: Some(_), .. } = i {
            *icon = None;
        }
    }
    items
}

fn more_menu(cx: &App) -> Vec<MenuItem> {
    let dir = ws(cx).read(cx).active_tab(cx).dir_uri(cx);
    let fav = Settings::get(cx).bookmarks.iter().any(|b| b.uri == dir);
    let mut v = vec![
        item("sel.all", cx),
        item("sel.none", cx),
        item("sel.invert", cx),
        item("sel.pattern", cx),
        MenuItem::Separator,
        item("file.copyTo", cx),
        item("file.moveTo", cx),
        item("file.delete", cx),
        MenuItem::Separator,
        item("file.multiRename", cx),
        item("file.compress", cx),
        item("file.extract", cx),
        item("file.calcSize", cx),
        item("file.compareDirs", cx),
        item("file.diff", cx),
        MenuItem::Separator,
        item("view.search", cx),
        item("view.searchContent", cx),
        MenuItem::Separator,
        item("file.copyPath", cx),
        item("file.reveal", cx),
        item("file.terminal", cx),
    ];
    v.extend(crate::devapps::KNOWN.iter().filter(|a| crate::devapps::is_installed(a.id)).map(|a| item(a.command_id, cx)));
    v.extend([
        item_as("bookmark.toggle", if fav { "Remove from Favorites" } else { "Add to Favorites" }, cx),
        MenuItem::Separator,
        item("net.connect", cx),
        item("file.sendTo", cx),
        item("app.saveWorkspace", cx),
    ]);
    v
}

fn recent_menu(id: String) -> Vec<MenuItem> {
    vec![
        MenuItem::new("Remove from recent", move |_, cx| {
            let id = id.clone();
            Settings::update(cx, |d| d.recent_commands.retain(|x| *x != id))
        }),
        MenuItem::new("Clear recent commands", |_, cx| Settings::update(cx, |d| d.recent_commands.clear())),
    ]
}

/// The bar's height for a theme (the root lays it out before drawing it).
pub fn height(t: &Theme) -> f32 {
    if t.compact {
        38.
    } else {
        42.
    }
}

pub fn render(_window: &mut Window, cx: &mut App) -> AnyElement {
    let t = *Theme::get(cx);
    let (can_trash, view, listing) = {
        let w = ws(cx).read(cx);
        let tab = w.active_tab(cx);
        (tab.can_trash(cx), tab.view, tab.source(cx).kind != crate::folder::SourceKind::Home)
    };
    let actions: [(&'static str, Icon); 6] = [
        ("edit.cut", Icon::Cut),
        ("edit.copy", Icon::Copy),
        ("edit.paste", Icon::Paste),
        ("file.rename", Icon::Rename),
        ("file.sendTo", Icon::Send),
        (if can_trash { "file.trash" } else { "file.delete" }, Icon::Trash),
    ];
    let view_icon = match view {
        ViewMode::Icons => Icon::Grid,
        ViewMode::Columns => Icon::Columns,
        ViewMode::Gallery => Icon::Gallery,
        ViewMode::Details => Icon::Rows,
    };
    let recent: Vec<&'static commands::Command> = Settings::get(cx)
        .recent_commands
        .iter()
        .filter_map(|id| by_id(id))
        .filter(|c| !(c.hidden)(cx))
        .take(6)
        .collect();
    let preview_on = Settings::get(cx).preview_pane;
    let dual_on = Settings::get(cx).dual;
    let chevron = |cx: &App| icon(Icon::ChevronDown, px(12.), Theme::get(cx).text2);

    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(2.))
        .h(px(height(&t)))
        .px(px(8.))
        .bg(t.chrome)
        .border_b_1()
        .border_color(t.stroke)
        .child(
            tool_button("new-folder", Some(Icon::NewFolder), Some("New folder".into()), enabled("file.newFolder", cx), cx)
                .tooltip(tooltip(tip("file.newFolder", cx)))
                .on_click(|_, w, cx| commands::run("file.newFolder", w, cx)),
        )
        .child(separator_v(cx))
        .children(actions.into_iter().map(|(id, ic)| {
            tool_button(ElementId::Name(id.into()), Some(ic), None, enabled(id, cx), cx).tooltip(tooltip(tip(id, cx))).on_click(move |_, w, cx| commands::run(id, w, cx))
        }))
        .child(separator_v(cx))
        .child(
            tool_button("sort", Some(Icon::Sort), Some("Sort".into()), listing, cx)
                .child(chevron(cx))
                .on_click(|e, _, cx| {
                    let items = match sort_menu(cx) {
                        MenuItem::Submenu { items, .. } => items.as_ref().clone(),
                        m => vec![m],
                    };
                    state::open_menu(cx, items, below(e))
                }),
        )
        .child(
            tool_button("view", Some(view_icon), Some("View".into()), true, cx)
                .child(chevron(cx))
                .on_click(|e, _, cx| {
                    let items = view_menu(cx);
                    state::open_menu(cx, items, below(e))
                }),
        )
        .child(
            tool_button("more", Some(Icon::More), None, true, cx).tooltip(tooltip("More")).on_click(|e, _, cx| {
                let items = more_menu(cx);
                state::open_menu(cx, items, below(e))
            }),
        )
        .when(!recent.is_empty(), |d| {
            d.child(separator_v(cx)).child(
                div().flex().flex_1().min_w_0().overflow_hidden().gap(px(2.)).children(recent.into_iter().map(|c| {
                    let id = c.id;
                    let label: SharedString = c.label.trim_end_matches('…').to_string().into();
                    tool_button(SharedString::from(format!("recent-{id}")), Some(c.icon.unwrap_or(Icon::Command)), Some(label), (c.when)(cx), cx)
                        .tooltip(tooltip(tip(id, cx)))
                        .on_click(move |_, w, cx| commands::run(id, w, cx))
                        .on_mouse_down(gpui::MouseButton::Right, move |e, _, cx| {
                            cx.stop_propagation();
                            state::open_menu(cx, recent_menu(id.to_string()), e.position)
                        })
                })),
            )
        })
        .child(div().flex_1())
        .child(
            tool_button("dual", Some(Icon::DualPane), None, true, cx)
                .when(dual_on, |d| d.bg(t.pressed))
                .tooltip(tooltip(tip("pane.dual", cx)))
                .on_click(|_, w, cx| commands::run("pane.dual", w, cx)),
        )
        .child(
            tool_button("preview", Some(Icon::SidebarRight), None, true, cx)
                .when(preview_on, |d| d.bg(t.pressed))
                .tooltip(tooltip(format!("Preview pane ({})", shortcut("view.preview", cx).unwrap_or_default())))
                .on_click(|_, w, cx| commands::run("view.preview", w, cx)),
        )
        .into_any_element()
}
