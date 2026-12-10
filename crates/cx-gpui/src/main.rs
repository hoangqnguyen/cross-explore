//! Cross Explore, native: the whole UI drawn with GPUI.

mod app_menu;
mod apps;
mod backend;
mod commands;
mod devapps;
mod dialogs;
mod file_icon;
mod folder;
mod format;
mod icons;
mod opening;
mod preview;
mod settings;
mod smoke;
mod sizes;
mod sort;
mod state;
mod term;
mod theme;
mod thumbs;
mod ui;
mod views;
mod workspace;

use futures::StreamExt;
use gpui::{point, prelude::*, px, size, App, Bounds, TitlebarOptions, WindowBounds, WindowOptions};
use settings::Settings;
use state::AppState;
use theme::Theme;

fn main() {
    let (backend, mut events) = match backend::Backend::start() {
        Ok(b) => b,
        Err(e) => {
            eprintln!("Cross Explore couldn't start its engine: {e:#}");
            std::process::exit(1);
        }
    };
    gpui_platform::application().with_assets(icons::Assets).run(move |cx: &mut App| {
        cx.set_global(backend);
        let data_dir = dirs::data_dir().unwrap_or_else(std::env::temp_dir).join("cross-explore");
        let _ = std::fs::create_dir_all(&data_dir);
        Settings::init(data_dir.join("gpui-settings.json"), cx);
        {
            let s = Settings::get(cx);
            cx.set_global(Theme::for_appearance(&s.theme, cx.window_appearance(), s.compact));
        }
        opening::Openings::init(cx);
        // Scan installed apps now, so the first "Open With" menu is instant.
        std::thread::spawn(|| drop(apps::find_apps("txt".into())));
        sizes::Sizes::init(cx);
        let st = AppState {
            workspace: cx.new(workspace::Workspace::new),
            toasts: cx.new(|_| Default::default()),
            transfers: cx.new(|_| Default::default()),
            devices: cx.new(|_| Default::default()),
            ui: cx.new(|_| Default::default()),
        };
        cx.set_global(st.clone());
        views::transfers::init(cx);

        // Engine events → the foreground.
        cx.spawn(async move |cx| {
            while let Some(e) = events.next().await {
                cx.update(|cx| state::on_engine_event(e, cx));
            }
        })
        .detach();

        commands::bind_all(cx);
        app_menu::init(cx);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        // Rebind keys (and the menu bar's shortcuts) only when they change.
        let mut keys_seen = (Settings::get(cx).keymap, Settings::get(cx).key_bindings.clone());
        cx.observe(&Settings::entity(cx), move |_, cx| {
            let s = Settings::get(cx).clone();
            let t = Theme::for_appearance(&s.theme, cx.window_appearance(), s.compact);
            cx.set_global(t);
            if keys_seen.0 != s.keymap || keys_seen.1 != s.key_bindings {
                keys_seen = (s.keymap, s.key_bindings);
                commands::bind_all(cx);
                app_menu::set(cx);
            }
        })
        .detach();
        cx.on_app_quit(|cx| {
            let w = AppState::get(cx).workspace.clone();
            let snap = w.read(cx).ready.then(|| w.read(cx).snapshot("session", cx));
            if let Some(snap) = snap {
                Settings::entity(cx).update(cx, |s, _| s.data.session = Some(snap));
            }
            Settings::save_now(cx);
            async {}
        })
        .detach();

        let start = std::env::args().nth(1);
        st.workspace.update(cx, |w, cx| w.init(start, cx));
        st.devices.update(cx, |d, cx| d.init(cx));

        let bounds = Bounds::centered(None, size(px(1240.), px(780.)), cx);
        let win = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions { title: Some("Cross Explore".into()), appears_transparent: true, traffic_light_position: Some(point(px(14.), px(14.))) }),
                window_min_size: Some(size(px(640.), px(420.))),
                app_id: Some("cross-explore".into()),
                ..Default::default()
            },
            |window, cx| cx.new(|cx| views::root::Root::new(window, cx)),
        );
        cx.spawn(async move |cx| match win.await {
            Err(e) => eprintln!("Cross Explore couldn't open its window: {e:#}"),
            Ok(w) => {
                if std::env::var("CX_GPUI_SMOKE").is_ok() {
                    let h: gpui::AnyWindowHandle = w.into();
                    cx.update(|cx| smoke::run(h, cx));
                }
            }
        })
        .detach();
        cx.activate(true);
    });
}
