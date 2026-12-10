//! The native menu bar (macOS) built from the command registry, so menu
//! shortcuts match the active keymap.

use crate::commands::{by_id, RunCommand};
use gpui::{actions, App, Menu, MenuItem, SystemMenuType};

actions!(app, [Quit, Hide, HideOthers, ShowAll, Minimize, Zoom]);

fn c(id: &'static str) -> MenuItem {
    let label = by_id(id).map(|c| c.label).unwrap_or(id);
    MenuItem::action(label, RunCommand(id))
}

fn named(label: &'static str, id: &'static str) -> MenuItem {
    MenuItem::action(label, RunCommand(id))
}

pub fn init(cx: &mut App) {
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.on_action(|_: &Hide, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
    cx.bind_keys([
        gpui::KeyBinding::new("cmd-q", Quit, None),
        gpui::KeyBinding::new("cmd-h", Hide, None),
        gpui::KeyBinding::new("cmd-alt-h", HideOthers, None),
    ]);
    set(cx);
}

pub fn set(cx: &mut App) {
    let mut app_items = vec![c("app.settings"), c("app.shortcuts"), MenuItem::separator()];
    app_items.extend([
        MenuItem::os_submenu("Services", SystemMenuType::Services),
        MenuItem::separator(),
        MenuItem::action("Hide Cross Explore", Hide),
        MenuItem::action("Hide Others", HideOthers),
        MenuItem::action("Show All", ShowAll),
        MenuItem::separator(),
        MenuItem::action("Quit Cross Explore", Quit),
    ]);
    let mut open_in: Vec<MenuItem> = crate::devapps::KNOWN.iter().filter(|a| crate::devapps::is_installed(a.id)).map(|a| c(a.command_id)).collect();
    if !open_in.is_empty() {
        open_in.insert(0, MenuItem::separator());
    }
    let mut file = vec![
        c("tab.new"),
        c("file.newFolder"),
        MenuItem::separator(),
        c("file.open"),
        c("file.openTab"),
        c("file.quicklook"),
        c("file.info"),
        MenuItem::separator(),
        c("file.rename"),
        c("file.multiRename"),
        c("edit.duplicate"),
        c("file.compress"),
        c("file.extract"),
        c("file.tags"),
        MenuItem::separator(),
        c("file.copyTo"),
        c("file.moveTo"),
        c("file.sendTo"),
        c("file.share"),
        MenuItem::separator(),
        c("file.trash"),
        c("file.delete"),
        MenuItem::separator(),
        c("file.copyPath"),
        c("file.reveal"),
        c("file.terminal"),
    ];
    file.extend(open_in);
    file.extend([MenuItem::separator(), c("tab.close"), c("tab.reopen")]);
    cx.set_menus([
        Menu { name: "Cross Explore".into(), items: app_items, disabled: false },
        Menu { name: "File".into(), items: file, disabled: false },
        Menu {
            name: "Edit".into(),
            items: vec![
                c("edit.undo"),
                MenuItem::separator(),
                c("edit.cut"),
                c("edit.copy"),
                c("edit.paste"),
                MenuItem::separator(),
                c("sel.all"),
                c("sel.none"),
                c("sel.invert"),
                c("sel.pattern"),
                MenuItem::separator(),
                c("view.find"),
                c("view.search"),
                c("view.searchContent"),
            ],
            disabled: false,
        },
        Menu {
            name: "View".into(),
            items: vec![
                c("view.icons"),
                c("view.details"),
                c("view.columns"),
                c("view.gallery"),
                MenuItem::separator(),
                named("Preview Pane", "view.preview"),
                named("Dual Pane", "pane.dual"),
                named("Terminal Panel", "view.terminal"),
                named("Path Bar", "view.pathBar"),
                MenuItem::separator(),
                named("Show Hidden Items", "view.hidden"),
                named("Compact Spacing", "view.compact"),
                named("Alternating Row Colors", "view.stripes"),
                c("view.collapseAll"),
                MenuItem::separator(),
                c("nav.reload"),
                c("app.palette"),
            ],
            disabled: false,
        },
        Menu {
            name: "Go".into(),
            items: vec![
                c("nav.back"),
                c("nav.forward"),
                c("nav.up"),
                MenuItem::separator(),
                c("nav.home"),
                c("nav.userHome"),
                c("go.sharing"),
                c("nav.editPath"),
                MenuItem::separator(),
                c("bookmark.toggle"),
                c("net.connect"),
                c("net.cloud"),
                c("net.pair"),
                c("net.scan"),
            ],
            disabled: false,
        },
        Menu {
            name: "Window".into(),
            items: vec![
                c("tab.next"),
                c("tab.prev"),
                MenuItem::separator(),
                c("pane.switch"),
                c("pane.swap"),
                c("pane.mirror"),
                c("file.compareDirs"),
                MenuItem::separator(),
                c("transfers.show"),
                c("app.saveWorkspace"),
            ],
            disabled: false,
        },
    ]);
}
