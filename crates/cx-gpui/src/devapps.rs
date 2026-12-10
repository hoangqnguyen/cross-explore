//! Editors and terminals installed on this machine, for "Open in …".

use crate::folder::SourceKind;
use crate::state::toast_error;
use crate::workspace::ws;
use gpui::{App, Window};
use std::path::PathBuf;
use std::process::Command;
use std::sync::LazyLock;

pub struct DevApp {
    pub id: &'static str,
    pub name: &'static str,
    pub terminal: bool,
    pub bundle: &'static str,
    pub cli: &'static str,
    pub command_id: &'static str,
    pub label: &'static str,
    pub when: fn(&App) -> bool,
    pub run: fn(&mut Window, &mut App),
}

fn installed(bundle: &str, cli: &str) -> bool {
    if cfg!(target_os = "macos") {
        let home = cx_core::location::home_dir().unwrap_or_default();
        [
            PathBuf::from("/Applications"),
            home.join("Applications"),
            PathBuf::from("/System/Applications"),
            PathBuf::from("/System/Applications/Utilities"),
            PathBuf::from("/Applications/Utilities"),
        ]
        .iter()
        .any(|d| d.join(format!("{bundle}.app")).exists())
    } else {
        if cli.is_empty() {
            return false;
        }
        let Some(path) = std::env::var_os("PATH") else { return false };
        std::env::split_paths(&path).any(|d| ["", ".exe", ".cmd"].iter().any(|ext| d.join(format!("{cli}{ext}")).is_file()))
    }
}

/// Which apps are installed (checked once).
static INSTALLED: LazyLock<Vec<&'static str>> =
    LazyLock::new(|| KNOWN.iter().filter(|a| installed(a.bundle, a.cli)).map(|a| a.id).collect());

pub fn is_installed(id: &str) -> bool {
    INSTALLED.contains(&id)
}

fn applies(cx: &App) -> bool {
    let w = ws(cx);
    let w = w.read(cx);
    let s = w.active_tab(cx).source(cx);
    s.kind == SourceKind::Folder && s.info.as_ref().is_some_and(|i| i.local)
}

/// Open the one selected item, else the folder, in app `id`.
pub fn open_in(id: &str, cx: &mut App) {
    let Some(app) = KNOWN.iter().find(|a| a.id == id) else { return };
    let uri = {
        let w = ws(cx);
        let w = w.read(cx);
        let t = w.active_tab(cx);
        let sel = t.targets(cx);
        if sel.len() == 1 {
            t.uri_of(&sel[0], cx)
        } else {
            t.dir_uri(cx)
        }
    };
    let Some(path) = cx_core::Location::parse(&uri).ok().and_then(|l| l.local_path().map(|p| p.to_path_buf())) else {
        toast_error(cx, "Opening remote items in another app isn't supported");
        return;
    };
    let target = if app.terminal && path.is_file() { path.parent().map(|p| p.to_path_buf()).unwrap_or(path) } else { path };
    let r = if cfg!(target_os = "macos") {
        Command::new("open").arg("-a").arg(app.bundle).arg(&target).spawn()
    } else {
        Command::new(app.cli).arg(&target).spawn()
    };
    if let Err(e) = r {
        toast_error(cx, format!("Couldn't open {}: {e}", app.name));
    }
}

macro_rules! apps {
    ($($id:literal, $name:literal, $term:expr, $bundle:literal, $cli:literal;)*) => {
        pub static KNOWN: &[DevApp] = &[
            $(DevApp {
                id: $id,
                name: $name,
                terminal: $term,
                bundle: $bundle,
                cli: $cli,
                command_id: concat!("file.openIn.", $id),
                label: concat!("Open in ", $name),
                when: |cx| is_installed($id) && applies(cx),
                run: |_, cx| open_in($id, cx),
            },)*
        ];
    };
}

apps! {
    "vscode", "VS Code", false, "Visual Studio Code", "code";
    "cursor", "Cursor", false, "Cursor", "cursor";
    "windsurf", "Windsurf", false, "Windsurf", "windsurf";
    "zed", "Zed", false, "Zed", "zed";
    "sublime", "Sublime Text", false, "Sublime Text", "subl";
    "nova", "Nova", false, "Nova", "";
    "bbedit", "BBEdit", false, "BBEdit", "bbedit";
    "textmate", "TextMate", false, "TextMate", "mate";
    "terminal", "Terminal", true, "Terminal", "";
    "iterm", "iTerm", true, "iTerm", "";
    "kitty", "kitty", true, "kitty", "";
    "warp", "Warp", true, "Warp", "";
    "ghostty", "Ghostty", true, "Ghostty", "";
}
