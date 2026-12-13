//! User preferences, persisted as JSON in the app's data folder (the web UI
//! kept the same fields in localStorage). Changes are saved shortly after
//! they happen, batching bursts like sidebar resizing.

use crate::sort::SortSpec;
use gpui::{App, AppContext, Context, Entity, Global, Task};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum ViewMode {
    #[default]
    Details,
    Icons,
    Columns,
    Gallery,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Keymap {
    Finder,
    Explorer,
    Commander,
}

impl Keymap {
    pub fn label(self) -> &'static str {
        match self {
            Keymap::Finder => "Finder",
            Keymap::Explorer => "Explorer",
            Keymap::Commander => "Commander",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bookmark {
    pub name: String,
    pub uri: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedServer {
    pub name: String,
    pub uri: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedSearch {
    pub name: String,
    pub root: String,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedTab {
    pub uri: String,
    pub view: ViewMode,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedPane {
    pub tabs: Vec<SavedTab>,
    pub active: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedWorkspace {
    pub name: String,
    pub dual: bool,
    pub panes: Vec<SavedPane>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct DetailsCols {
    /// The Name column's width; it gives way when the window is narrower.
    #[serde(default = "default_name_width")]
    pub name: f32,
    pub modified: f32,
    #[serde(rename = "type")]
    pub kind: f32,
    pub size: f32,
}

fn default_name_width() -> f32 {
    420.
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SettingsData {
    pub sort: SortSpec,
    pub show_hidden: bool,
    pub compact: bool,
    pub sidebar_width: f32,
    pub preview_width: f32,
    pub column_width: f32,
    pub details_cols: DetailsCols,
    pub default_view: ViewMode,
    pub icon_size: f32,
    pub keymap: Keymap,
    /// "system", "light" or "dark".
    pub theme: String,
    pub preview_pane: bool,
    pub dual: bool,
    pub confirm_trash: bool,
    pub confirm_permanent_delete: bool,
    pub onboarded: bool,
    pub bookmarks: Vec<Bookmark>,
    pub servers: Vec<SavedServer>,
    pub saved_searches: Vec<SavedSearch>,
    pub workspaces: Vec<SavedWorkspace>,
    pub recent: Vec<String>,
    pub session: Option<SavedWorkspace>,
    /// "none", "date" or "kind".
    pub group_by: String,
    pub recent_destinations: Vec<String>,
    pub stripes: bool,
    pub path_bar: bool,
    pub fda_dismissed: bool,
    /// "select" or "filter"; unset follows the keymap.
    pub type_action: Option<String>,
    /// Shortcuts the user set, by command id ([] = no shortcut).
    pub key_bindings: HashMap<String, Vec<String>>,
    pub recent_commands: Vec<String>,
    /// How to preview files by extension: "text", "image", "video", "audio", "pdf", "font", "html".
    pub preview_as: HashMap<String, String>,
    pub preview_autoplay: bool,
    pub preview_markdown: bool,
    /// "page" or "code".
    pub preview_html: String,
    pub preview_text_kb: u32,
    pub preview_delay_ms: u32,
    pub preview_folders: bool,
    /// "bottom" or "right".
    pub terminal_dock: String,
    pub terminal_height: f32,
    pub terminal_width: f32,
    /// Sidebar sections the user collapsed.
    pub collapsed_sections: Vec<String>,
}

impl Default for SettingsData {
    fn default() -> Self {
        SettingsData {
            sort: SortSpec::default(),
            show_hidden: false,
            compact: false,
            sidebar_width: 232.,
            preview_width: 300.,
            column_width: 240.,
            details_cols: DetailsCols { name: default_name_width(), modified: 190., kind: 150., size: 100. },
            default_view: ViewMode::Details,
            icon_size: 96.,
            keymap: if cfg!(target_os = "macos") { Keymap::Finder } else { Keymap::Explorer },
            theme: "system".into(),
            preview_pane: false,
            dual: false,
            confirm_trash: false,
            confirm_permanent_delete: true,
            onboarded: false,
            bookmarks: vec![],
            servers: vec![],
            saved_searches: vec![],
            workspaces: vec![],
            recent: vec![],
            session: None,
            group_by: "none".into(),
            recent_destinations: vec![],
            stripes: true,
            path_bar: false,
            fda_dismissed: false,
            type_action: None,
            key_bindings: HashMap::new(),
            recent_commands: vec![],
            preview_as: HashMap::new(),
            preview_autoplay: true,
            preview_markdown: true,
            preview_html: "page".into(),
            preview_text_kb: 64,
            preview_delay_ms: 120,
            preview_folders: true,
            terminal_dock: "bottom".into(),
            terminal_height: 260.,
            terminal_width: 520.,
            collapsed_sections: vec![],
        }
    }
}

impl SettingsData {
    /// What typing in a file list does.
    pub fn type_action(&self) -> &str {
        match self.type_action.as_deref() {
            Some(a) => a,
            None if self.keymap == Keymap::Commander => "filter",
            None => "select",
        }
    }
}

pub struct Settings {
    pub data: SettingsData,
    path: PathBuf,
    save_task: Option<Task<()>>,
}

/// Replace the settings file atomically (write a temporary, then rename).
fn write_file(path: &std::path::Path, json: &[u8]) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, json).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

#[derive(Clone)]
pub struct GlobalSettings(pub Entity<Settings>);
impl Global for GlobalSettings {}

impl Settings {
    pub fn init(path: PathBuf, cx: &mut App) -> Entity<Settings> {
        let data = std::fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice::<SettingsData>(&b).ok())
            .unwrap_or_default();
        let entity = cx.new(|_| Settings { data, path, save_task: None });
        cx.set_global(GlobalSettings(entity.clone()));
        entity
    }

    pub fn entity(cx: &App) -> Entity<Settings> {
        cx.global::<GlobalSettings>().0.clone()
    }

    pub fn get(cx: &App) -> &SettingsData {
        &cx.global::<GlobalSettings>().0.read(cx).data
    }

    /// Change settings; observers re-render and the file is saved soon.
    pub fn update(cx: &mut App, f: impl FnOnce(&mut SettingsData)) {
        let e = Settings::entity(cx);
        e.update(cx, |s, cx| {
            f(&mut s.data);
            s.schedule_save(cx);
            cx.notify();
        });
    }

    fn schedule_save(&mut self, cx: &mut Context<Self>) {
        let path = self.path.clone();
        self.save_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(250)).await;
            let Ok(json) = this.read_with(cx, |s, _| serde_json::to_vec_pretty(&s.data)) else { return };
            if let Ok(json) = json {
                // The disk write happens off the UI thread.
                cx.background_executor().spawn(async move { write_file(&path, &json) }).await;
            }
        }));
    }

    /// Write the file now (at quit).
    pub fn save_now(cx: &mut App) {
        let e = Settings::entity(cx);
        let s = e.read(cx);
        if let Ok(json) = serde_json::to_vec_pretty(&s.data) {
            write_file(&s.path, &json);
        }
    }

    pub fn add_recent(cx: &mut App, uri: &str) {
        if uri.starts_with("cx:") {
            return;
        }
        let uri = uri.to_string();
        Settings::update(cx, |d| {
            if d.recent.first() == Some(&uri) {
                return;
            }
            d.recent.retain(|u| u != &uri);
            d.recent.insert(0, uri);
            d.recent.truncate(30);
        });
    }

    /// Add or remove a Favorite; true when added.
    pub fn toggle_bookmark(cx: &mut App, name: &str, uri: &str) -> bool {
        let mut added = false;
        Settings::update(cx, |d| {
            if d.bookmarks.iter().any(|b| b.uri == uri) {
                d.bookmarks.retain(|b| b.uri != uri);
            } else {
                d.bookmarks.push(Bookmark { name: name.into(), uri: uri.into() });
                added = true;
            }
        });
        added
    }

    pub fn reset(cx: &mut App) {
        Settings::update(cx, |d| {
            *d = SettingsData { onboarded: true, ..SettingsData::default() };
        });
    }
}
