//! Cross Explore, native: the whole UI drawn with GPUI.

mod app_menu;
mod apps;
mod backend;
mod bench;
mod commands;
mod default_app;
mod devapps;
mod dialogs;
mod file_icon;
mod folder;
mod format;
mod icons;
mod opening;
mod perf;
mod preview;
mod settings;
mod smoke;
mod sizes;
mod sort;
mod state;
mod term;
mod theme;
mod thumbs;
mod timings;
mod stream;
mod ui;
mod video;
mod views;
mod workspace;

use futures::StreamExt;
use gpui::{point, prelude::*, px, size, App, Bounds, TitlebarOptions, WindowBounds, WindowOptions};
use settings::Settings;
use state::AppState;
use theme::Theme;

fn main() {
    if let Some(p) = std::env::var("CX_GPUI_VIDEO_SELFTEST").ok() {
        std::process::exit(if video_selftest(&p) { 0 } else { 1 });
    }
    perf::process_started();
    let (backend, mut events) = match backend::Backend::start() {
        Ok(b) => b,
        Err(e) => {
            eprintln!("Cross Explore couldn't start its engine: {e:#}");
            std::process::exit(1);
        }
    };
    // Folders and files macOS asks us to open (Launch Services: `open`,
    // Finder's "Open With", another app). Before launch finishes they wait
    // here and open with the first window; later ones open as new tabs.
    let (open_tx, mut open_rx) = futures::channel::mpsc::unbounded::<Vec<String>>();
    perf::mark("engine started");
    let app = gpui_platform::application().with_assets(icons::Assets);
    app.on_open_urls(move |urls| {
        let _ = open_tx.unbounded_send(urls);
    });
    app.run(move |cx: &mut App| {
        perf::mark("app launched");
        cx.set_global(backend);
        // CX_ISOLATED keeps settings with the isolated engine data, apart from the real ones.
        let data_dir = match std::env::var_os("CX_ISOLATED") {
            Some(d) => std::path::PathBuf::from(d),
            None => dirs::data_dir().unwrap_or_else(std::env::temp_dir).join("cross-explore"),
        };
        let _ = std::fs::create_dir_all(&data_dir);
        Settings::init(data_dir.join("gpui-settings.json"), cx);
        {
            let s = Settings::get(cx);
            cx.set_global(Theme::for_appearance(&s.theme, cx.window_appearance(), s.compact));
        }
        opening::Openings::init(cx);
        // Scan installed apps now, so the first "Open With" menu is instant.
        // Same for the "Open in" apps the item menu checks for.
        std::thread::spawn(|| {
            drop(apps::find_apps("txt".into()));
            devapps::is_installed("");
        });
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

        let start = std::env::args().skip(1).find(|a| !a.starts_with('-'));
        let mut pending = Vec::new();
        while let Ok(urls) = open_rx.try_recv() {
            pending.extend(urls);
        }
        st.workspace.update(cx, |w, cx| w.init(start, cx));
        if !pending.is_empty() {
            open_urls(pending, cx);
        }
        cx.spawn(async move |cx| {
            while let Some(urls) = open_rx.next().await {
                cx.update(|cx| open_urls(urls, cx));
            }
        })
        .detach();
        st.devices.update(cx, |d, cx| d.init(cx));

        perf::mark("state ready");
        let bounds = Bounds::centered(None, size(px(1240.), px(780.)), cx);
        let win = cx.open_window(
            WindowOptions {
            focus: !automated(),
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions { title: Some("Cross Explore".into()), appears_transparent: true, traffic_light_position: Some(point(px(14.), px(14.))) }),
                window_min_size: Some(size(px(640.), px(420.))),
                app_id: Some("cross-explore".into()),
                window_background: if cfg!(target_os = "macos") { gpui::WindowBackgroundAppearance::Blurred } else { gpui::WindowBackgroundAppearance::Opaque },
                ..Default::default()
            },
            |window, cx| {
                perf::mark("window created");
                cx.new(|cx| views::root::Root::new(window, cx))
            },
        );
        cx.spawn(async move |cx| match win.await {
            Err(e) => eprintln!("Cross Explore couldn't open its window: {e:#}"),
            Ok(w) => {
                let h: gpui::AnyWindowHandle = w.into();
                if std::env::var("CX_GPUI_SMOKE").is_ok() {
                    cx.update(|cx| smoke::run(h, cx));
                } else if bench::enabled() {
                    cx.update(|cx| bench::run(h, cx));
                }
                if let Ok(script) = std::env::var("CX_GPUI_PREVIEW_BENCH") {
                    cx.update(|cx| timings::bench(w.into(), script, cx));
                }
            }
        })
        .detach();
        // Automated runs (smoke test, bench) stay in the background so they
        // never take the keyboard or mouse from whoever is using the Mac.
        if !automated() {
            cx.activate(true);
        }
    });
}

/// A smoke test or benchmark run: keep it from taking focus.
fn automated() -> bool {
    std::env::var_os("CX_GPUI_SMOKE").is_some() || bench::enabled() || std::env::var_os("CX_GPUI_PREVIEW_BENCH").is_some()
}

/// Open what the system handed over, each in a tab, and come to the front.
fn open_urls(urls: Vec<String>, cx: &mut App) {
    let ws = AppState::get(cx).workspace.clone();
    for url in urls {
        let opened = workspace::local_path_of(&url).and_then(|p| ws.update(cx, |w, cx| w.open_local_path(&p, cx)));
        if opened.is_none() {
            state::toast_error(cx, format!("Couldn't open {}", format::uri_name(&url)));
        }
    }
    cx.activate(true);
    if let Some(win) = cx.windows().first() {
        let _ = win.update(cx, |_, window, _| window.activate_window());
    }
}

/// `CX_GPUI_VIDEO_SELFTEST=<path or URI>`: a local path plays directly; a URI
/// (sftp://…, peer://…, or file://… to test the server) plays through the
/// stream server, which is first checked against a plain range request.
fn video_selftest(arg: &str) -> bool {
    if !arg.contains("://") {
        return video::selftest(video::Source::Path(arg.into()));
    }
    let Ok((backend, _events)) = backend::Backend::start() else {
        eprintln!("video selftest: the engine didn't start");
        return false;
    };
    let name = arg.rsplit('/').next().unwrap_or("file").to_string();
    let size = backend.rt.block_on(backend.engine.stat(arg)).map(|e| e.size).unwrap_or(0);
    let Some(url) = stream::url_for(&backend.engine, &backend.rt, arg, &name, 0) else {
        eprintln!("video selftest: no stream server");
        return false;
    };
    eprintln!("video selftest: {size} bytes, streaming as {url}");
    if !stream::check_range(&url, size) {
        return false;
    }
    let ok = video::selftest(video::Source::Url(url));
    // CX_GPUI_STREAM_HOLD=<secs>: keep serving a while (to measure with curl).
    if let Some(secs) = std::env::var("CX_GPUI_STREAM_HOLD").ok().and_then(|s| s.parse().ok()) {
        std::thread::sleep(std::time::Duration::from_secs(secs));
    }
    ok
}
