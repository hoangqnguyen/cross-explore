//! `CX_GPUI_SMOKE=1`: drive the window through every view, overlay and
//! dialog, then quit. Exits non-zero if anything panics (the process dies).

use crate::commands;
use crate::state;
use gpui::{AnyWindowHandle, App, AsyncApp};
use std::time::Duration;

const STEPS: &[&str] = &[
    "view.details", "view.icons", "view.columns", "view.gallery", "view.details",
    "view.preview", "file.quicklook", "file.quicklook", "view.preview",
    "pane.dual", "pane.switch", "pane.dual",
    "view.terminal", "view.terminalDock", "view.terminal",
    "app.palette", "app.palette",
    "transfers.show", "transfers.show",
    "nav.home", "go.sharing", "nav.userHome",
    "tab.new", "tab.close",
    "view.hidden", "view.hidden", "view.compact", "view.compact",
    "app.settings", "@close", "app.shortcuts", "@close",
    "net.connect", "@close", "net.cloud", "@close", "net.pair", "@close",
    "sel.all", "file.tags", "@close", "file.multiRename", "@close", "file.copyTo", "@close",
    "sel.none", "@menu", "@closemenu",
];

pub fn run(window: AnyWindowHandle, cx: &mut App) {
    cx.spawn(async move |cx: &mut AsyncApp| {
        cx.background_executor().timer(Duration::from_millis(2500)).await;
        for step in STEPS {
            eprintln!("smoke: {step}");
            let _ = window.update(cx, |_, window, cx| match *step {
                "@close" => state::close_dialog(cx),
                "@menu" => {
                    let items = crate::views::file_list::background_menu(cx);
                    state::open_menu(cx, items, gpui::point(gpui::px(300.), gpui::px(300.)));
                }
                "@closemenu" => {
                    let ui = state::AppState::get(cx).ui.clone();
                    ui.update(cx, |u, cx| u.close_menu(cx));
                }
                id => {
                    if commands::by_id(id).is_none() {
                        eprintln!("smoke: unknown command {id}");
                    }
                    commands::run(id, window, cx)
                }
            });
            cx.background_executor().timer(Duration::from_millis(700)).await;
        }
        eprintln!("smoke: ok");
        cx.update(|cx| cx.quit());
    })
    .detach();
}
