//! Every user action, defined once. Menus, the command palette and the
//! keyboard all run commands from this registry, so a shortcut shown in a
//! menu is always the one that works. A port of commands.svelte.ts: the
//! same ids, labels and per-keymap shortcuts, bound as GPUI key bindings.

use crate::folder::{search_uri, SourceKind, HOME_URI, SHARING_URI};
use crate::format::uri_name;
use crate::icons::Icon;
use crate::settings::{Keymap, Settings, ViewMode};
use crate::state::{self, toast, toast_error, AppState};
use crate::workspace::{is_archive, ws};
use gpui::{Action, App, KeyBinding, SharedString, Window};
use std::sync::LazyLock;

/// Run a command by id (what every key binding dispatches).
#[derive(Clone, PartialEq, Debug, Action)]
#[action(namespace = cx, no_json)]
pub struct RunCommand(pub &'static str);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Group {
    Navigate,
    File,
    Edit,
    View,
    Tabs,
    Panes,
    Go,
    Tools,
    Network,
    App,
}

impl Group {
    pub fn label(self) -> &'static str {
        match self {
            Group::Navigate => "Navigate",
            Group::File => "File",
            Group::Edit => "Edit",
            Group::View => "View",
            Group::Tabs => "Tabs",
            Group::Panes => "Panes",
            Group::Go => "Go",
            Group::Tools => "Tools",
            Group::Network => "Network",
            Group::App => "App",
        }
    }
}

#[derive(Default, Clone, Copy)]
pub struct Keys {
    pub all: &'static [&'static str],
    pub finder: &'static [&'static str],
    pub explorer: &'static [&'static str],
    pub commander: &'static [&'static str],
}

pub struct Command {
    pub id: &'static str,
    pub label: &'static str,
    pub group: Group,
    pub icon: Option<Icon>,
    pub keys: Keys,
    /// Only when a file list has focus (so typing in fields isn't hijacked).
    pub list: bool,
    pub when: fn(&App) -> bool,
    /// Left out of menus, toolbars and the palette (its keys still work).
    pub hidden: fn(&App) -> bool,
    pub run: fn(&mut Window, &mut App),
}

fn yes(_: &App) -> bool {
    true
}
fn no(_: &App) -> bool {
    false
}

// ---- conditions ----

fn tab_targets(cap: usize, cx: &App) -> usize {
    let w = ws(cx);
    let w = w.read(cx);
    w.active_tab(cx).target_count(cap, cx)
}
fn has_targets(cx: &App) -> bool {
    tab_targets(1, cx) > 0
}
fn one_target(cx: &App) -> bool {
    tab_targets(2, cx) == 1
}
fn writable(cx: &App) -> bool {
    let w = ws(cx);
    let w = w.read(cx);
    w.active_tab(cx).writable(cx)
}
fn kind(cx: &App) -> SourceKind {
    let w = ws(cx);
    let w = w.read(cx);
    w.active_tab(cx).source(cx).kind
}
fn is_folder(cx: &App) -> bool {
    kind(cx) == SourceKind::Folder
}
fn local_folder(cx: &App) -> bool {
    let w = ws(cx);
    let w = w.read(cx);
    let s = w.active_tab(cx).source(cx);
    s.kind == SourceKind::Folder && s.info.as_ref().is_some_and(|i| i.local)
}
fn dual(cx: &App) -> bool {
    Settings::get(cx).dual
}
fn can_back(cx: &App) -> bool {
    let w = ws(cx);
    let w = w.read(cx);
    w.active_tab(cx).can_back()
}
fn can_forward(cx: &App) -> bool {
    let w = ws(cx);
    let w = w.read(cx);
    w.active_tab(cx).can_forward()
}
fn has_parent(cx: &App) -> bool {
    let w = ws(cx);
    let w = w.read(cx);
    w.active_tab(cx).source(cx).info.as_ref().is_some_and(|i| i.parent.is_some())
}

/// The local folder "Share…" applies to: the one selected folder, else the folder shown.
pub fn share_target(cx: &App) -> Option<String> {
    let w = ws(cx);
    let w = w.read(cx);
    let t = w.active_tab(cx);
    let s = t.source(cx);
    if s.kind != SourceKind::Folder || !s.info.as_ref().is_some_and(|i| i.local) {
        return None;
    }
    let sel = t.targets(cx);
    if sel.len() == 1 && sel[0].entry.is_dir {
        return Some(t.uri_of(&sel[0], cx));
    }
    let dir = t.dir_uri(cx);
    (sel.is_empty() && dir.starts_with("file://")).then_some(dir)
}

// ---- helpers ----

fn with_ws(cx: &mut App, f: impl FnOnce(&mut crate::workspace::Workspace, &mut gpui::Context<crate::workspace::Workspace>)) {
    let w = ws(cx);
    w.update(cx, f);
}

fn active_id(cx: &App) -> u64 {
    ws(cx).read(cx).active_id(cx)
}

fn set_view(v: ViewMode, cx: &mut App) {
    with_ws(cx, |w, cx| w.set_view(v, cx));
}

pub fn focus_list(cx: &mut App) {
    state::update_ui(cx, |u| u.focus_list_request = true);
}

const TRASH_LABEL: &str = if cfg!(windows) { "Move to Recycle Bin" } else { "Move to Trash" };
const REVEAL_LABEL: &str = if cfg!(target_os = "macos") {
    "Show in Finder"
} else if cfg!(windows) {
    "Show in Explorer"
} else {
    "Show in file manager"
};

const RESTORE_BROWSER_LABEL: &str = if cfg!(target_os = "macos") {
    "Restore Finder as the default file browser"
} else if cfg!(windows) {
    "Restore File Explorer as the default file browser"
} else {
    "Restore the previous default file manager"
};

macro_rules! k {
    () => { Keys::default() };
    ($($field:ident: [$($k:literal),*]),* $(,)?) => {{
        #[allow(unused_mut)]
        let mut keys = Keys::default();
        $( keys.$field = &[$($k),*]; )*
        keys
    }};
}

macro_rules! cmd {
    ($id:literal, $label:expr, $group:ident, $icon:expr, $keys:expr, list: $list:expr, when: $when:expr, run: $run:expr $(, hidden: $hidden:expr)?) => {
        Command {
            id: $id,
            label: $label,
            group: Group::$group,
            icon: $icon,
            keys: $keys,
            list: $list,
            when: $when,
            hidden: { #[allow(unused_variables)] let h: fn(&App) -> bool = no; $( let h: fn(&App) -> bool = $hidden; )? h },
            run: $run,
        }
    };
}

pub static COMMANDS: LazyLock<Vec<Command>> = LazyLock::new(|| {
    let mut v = vec![
        // ---- navigate ----
        cmd!("nav.back", "Back", Navigate, Some(Icon::Back), k!(finder: ["Mod+[", "Mod+Left"], explorer: ["Alt+Left", "Backspace"], commander: ["Alt+Left"]), list: false, when: can_back,
            run: |_, cx| { let id = active_id(cx); with_ws(cx, |w, cx| w.back(id, cx)) }),
        cmd!("nav.forward", "Forward", Navigate, Some(Icon::Forward), k!(finder: ["Mod+]", "Mod+Right"], explorer: ["Alt+Right"]), list: false, when: can_forward,
            run: |_, cx| { let id = active_id(cx); with_ws(cx, |w, cx| w.forward(id, cx)) }),
        cmd!("nav.up", "Enclosing folder", Navigate, Some(Icon::Up), k!(finder: ["Mod+Up"], explorer: ["Alt+Up"], commander: ["Backspace", "Mod+PageUp"]), list: false, when: has_parent,
            run: |_, cx| { let id = active_id(cx); with_ws(cx, |w, cx| w.up(id, cx)) }),
        cmd!("nav.home", "Go to Home page", Go, Some(Icon::Home), k!(finder: ["Mod+Shift+H"], explorer: ["Alt+Home"]), list: false, when: yes,
            run: |_, cx| with_ws(cx, |w, cx| w.navigate_active(HOME_URI, cx))),
        cmd!("nav.userHome", "Go to your home folder", Go, Some(Icon::Home), k!(), list: false, when: yes,
            run: |_, cx| with_ws(cx, |w, cx| { if let Some(h) = w.places.as_ref().map(|p| p.home.uri.clone()) { w.navigate_active(&h, cx) } })),
        cmd!("nav.editPath", "Go to folder or path…", Go, Some(Icon::Forward), k!(all: ["Mod+L"], finder: ["Mod+Shift+G"], explorer: ["Alt+D"]), list: false, when: yes,
            run: |_, cx| { let p = ws(cx).read(cx).pane_index(cx); state::update_ui(cx, |u| u.edit_path_request = Some(p)) }),
        cmd!("nav.reload", "Refresh", Navigate, Some(Icon::Reload), k!(all: ["Mod+R"], explorer: ["F5"]), list: false, when: yes,
            run: |_, cx| { let id = active_id(cx); with_ws(cx, |w, cx| w.reload(id, cx)) }),

        // ---- tabs & panes ----
        cmd!("tab.new", "New tab", Tabs, Some(Icon::Plus), k!(all: ["Mod+T"]), list: false, when: yes,
            run: |_, cx| { with_ws(cx, |w, cx| { w.new_tab(None, true, cx); }) }),
        cmd!("tab.close", "Close tab", Tabs, Some(Icon::Close), k!(all: ["Mod+W"]), list: false, when: yes,
            run: |_, cx| with_ws(cx, |w, cx| w.close_tab(None, cx))),
        cmd!("tab.reopen", "Reopen closed tab", Tabs, None, k!(all: ["Mod+Shift+T"]), list: false, when: yes,
            run: |_, cx| with_ws(cx, |w, cx| w.reopen_closed(cx))),
        cmd!("tab.next", "Next tab", Tabs, None, k!(all: ["Ctrl+Tab", "Mod+Tab"], finder: ["Mod+Shift+]"], explorer: ["Mod+PageDown"]), list: false, when: yes,
            run: |_, cx| with_ws(cx, |w, cx| w.cycle_tab(1, cx))),
        cmd!("tab.prev", "Previous tab", Tabs, None, k!(all: ["Ctrl+Shift+Tab", "Mod+Shift+Tab"], finder: ["Mod+Shift+["], explorer: ["Mod+PageUp"]), list: false, when: yes,
            run: |_, cx| with_ws(cx, |w, cx| w.cycle_tab(-1, cx))),
        cmd!("pane.dual", "Toggle dual pane", Panes, Some(Icon::DualPane), k!(all: ["F9", "Mod+\\"]), list: false, when: yes,
            run: |_, cx| with_ws(cx, |w, cx| w.toggle_dual(cx))),
        cmd!("pane.switch", "Switch to other pane", Panes, None, k!(all: ["Mod+Alt+Right"], commander: ["Tab"]), list: true, when: dual,
            run: |_, cx| { with_ws(cx, |w, cx| { let p = 1 - w.active_pane; w.focus_pane(p, cx) }); focus_list(cx) }),
        cmd!("pane.swap", "Swap panes", Panes, None, k!(all: ["Mod+U"]), list: false, when: dual,
            run: |_, cx| with_ws(cx, |w, cx| w.swap_panes(cx))),
        cmd!("pane.mirror", "Show this folder in the other pane", Panes, None, k!(all: ["Mod+Shift+M"]), list: false, when: dual,
            run: |_, cx| with_ws(cx, |w, cx| w.mirror(cx))),

        // ---- file ----
        cmd!("file.open", "Open", File, Some(Icon::Open), k!(finder: ["Mod+O", "Mod+Down"], explorer: ["Enter"]), list: true, when: has_targets,
            run: |_, cx| open_targets(cx)),
        cmd!("file.openTab", "Open in new tab", File, Some(Icon::Plus), k!(finder: ["Mod+Alt+O"], explorer: ["Mod+Enter"]), list: true,
            when: |cx| { let w = ws(cx); let w = w.read(cx); w.active_tab(cx).targets(cx).iter().any(|e| e.entry.is_dir || is_archive(&e.entry.name)) },
            run: |_, cx| { let id = active_id(cx); with_ws(cx, |w, cx| { for e in w.active_tab(cx).targets(cx) { w.open_item(id, &e, true, cx) } }) }),
        cmd!("file.quicklook", "Quick Look", File, Some(Icon::Eye), k!(all: ["Space"], commander: ["F3"]), list: true, when: has_targets,
            run: |_, cx| state::update_ui(cx, |u| u.quicklook = !u.quicklook)),
        cmd!("file.rename", "Rename", File, Some(Icon::Rename), k!(finder: ["Enter"], explorer: ["F2"], commander: ["Shift+F6"]), list: true,
            when: |cx| one_target(cx) && kind(cx) != SourceKind::Home,
            run: |_, cx| with_ws(cx, |w, cx| { let t = w.active_tab_mut(cx); if let Some(e) = t.targets(cx).first() { t.renaming = Some(e.key().to_string()) } cx.notify() })),
        cmd!("file.newFolder", "New folder", File, Some(Icon::NewFolder), k!(all: ["Mod+Shift+N"], commander: ["F7"]), list: false, when: writable,
            run: |_, cx| with_ws(cx, |w, cx| w.new_folder(cx))),
        cmd!("file.trash", TRASH_LABEL, File, Some(Icon::Trash), k!(finder: ["Mod+Backspace"], explorer: ["Delete"], commander: ["F8"]), list: true, when: has_targets,
            run: |_, cx| with_ws(cx, |w, cx| w.trash_selection(cx)),
            hidden: |cx| { let w = ws(cx); let w = w.read(cx); !w.active_tab(cx).can_trash(cx) }),
        cmd!("file.delete", "Delete permanently…", File, Some(Icon::Trash), k!(finder: ["Mod+Alt+Backspace"], explorer: ["Shift+Delete"], commander: ["Shift+F8"]), list: true, when: has_targets,
            run: |_, cx| with_ws(cx, |w, cx| w.delete_permanently(false, cx))),
        cmd!("edit.copy", "Copy", Edit, Some(Icon::Copy), k!(all: ["Mod+C"]), list: true, when: has_targets,
            run: |_, cx| with_ws(cx, |w, cx| w.copy(false, cx))),
        cmd!("edit.cut", "Cut", Edit, Some(Icon::Cut), k!(all: ["Mod+X"]), list: true, when: has_targets,
            run: |_, cx| with_ws(cx, |w, cx| w.copy(true, cx))),
        cmd!("edit.paste", "Paste", Edit, Some(Icon::Paste), k!(all: ["Mod+V"]), list: true, when: writable,
            run: |_, cx| with_ws(cx, |w, cx| w.paste(None, cx))),
        cmd!("edit.duplicate", "Duplicate", Edit, Some(Icon::Copy), k!(finder: ["Mod+D"], explorer: ["Mod+Shift+D"]), list: true, when: |cx| has_targets(cx) && writable(cx),
            run: |_, cx| with_ws(cx, |w, cx| w.duplicate(cx))),
        cmd!("edit.undo", "Undo", Edit, Some(Icon::Undo), k!(all: ["Mod+Z"]), list: true, when: |cx| !AppState::get(cx).transfers.read(cx).undo_stack.is_empty(),
            run: |_, cx| { let t = AppState::get(cx).transfers.clone(); t.update(cx, |t, cx| t.undo(cx)) }),
        cmd!("file.copyTo", "Copy to…", File, Some(Icon::Copy), k!(all: ["Shift+F5"]), list: true, when: has_targets,
            run: |w, cx| { let uris = targets(cx); crate::dialogs::destination::show(uris, false, w, cx) }),
        cmd!("file.moveTo", "Move to…", File, Some(Icon::Move), k!(all: ["Shift+F6"]), list: true, when: |cx| has_targets(cx) && writable(cx),
            run: |w, cx| { let uris = targets(cx); crate::dialogs::destination::show(uris, true, w, cx) }),
        cmd!("file.copyOther", "Copy to other pane", Panes, Some(Icon::Copy), k!(commander: ["F5"]), list: true, when: |cx| dual(cx) && has_targets(cx),
            run: |_, cx| with_ws(cx, |w, cx| w.to_other_pane(false, cx))),
        cmd!("file.moveOther", "Move to other pane", Panes, Some(Icon::Move), k!(commander: ["F6"]), list: true, when: |cx| dual(cx) && has_targets(cx),
            run: |_, cx| with_ws(cx, |w, cx| w.to_other_pane(true, cx))),
        cmd!("file.copyPath", "Copy path", File, Some(Icon::Link), k!(finder: ["Mod+Alt+C"], explorer: ["Mod+Shift+C"]), list: false, when: yes,
            run: |_, cx| with_ws(cx, |w, cx| w.copy_path(cx))),
        cmd!("file.reveal", REVEAL_LABEL, File, Some(Icon::Open), k!(finder: ["Mod+Shift+R"], explorer: ["Mod+Shift+E"]), list: false,
            when: |cx| local_folder(cx) || { let w = ws(cx); let w = w.read(cx); let s = w.active_tab(cx).source(cx); s.info.as_ref().is_some_and(|i| i.local) && s.kind != SourceKind::Home },
            run: |_, cx| { let uri = targets(cx).into_iter().next().unwrap_or_else(|| { let w = ws(cx); let w = w.read(cx); w.active_tab(cx).dir_uri(cx) });
                if let Err(e) = cx_engine::system::reveal_entry(&uri) { toast_error(cx, crate::backend::error_text(&e)) } }),
        cmd!("view.terminal", "Toggle terminal panel", View, Some(Icon::Terminal), k!(finder: ["Ctrl+`"], explorer: ["Mod+`", "Ctrl+`"]), list: false, when: yes,
            run: |_, cx| state::update_ui(cx, |u| u.terminal_open = !u.terminal_open)),
        cmd!("view.terminalDock", "Move terminal panel right / bottom", View, Some(Icon::SidebarRight), k!(), list: false, when: yes,
            run: |_, cx| { Settings::update(cx, |d| d.terminal_dock = if d.terminal_dock == "right" { "bottom".into() } else { "right".into() }); state::update_ui(cx, |u| u.terminal_open = true) }),
        cmd!("file.terminal", "Open in Terminal app", Tools, Some(Icon::Terminal), k!(finder: ["Mod+Alt+T"], explorer: ["Mod+Shift+`", "Ctrl+Shift+`"]), list: false, when: is_folder,
            run: |_, cx| { let w = ws(cx); let dir = w.read(cx).active_tab(cx).dir_uri(cx);
                if let Err(e) = cx_engine::system::open_terminal(&dir) { toast_error(cx, crate::backend::error_text(&e)) } }),
        cmd!("file.calcSize", "Calculate folder sizes", Tools, Some(Icon::Sigma), k!(all: ["Alt+Shift+Enter"], commander: ["Space"]), list: true,
            when: |cx| { let w = ws(cx); let w = w.read(cx); let t = w.active_tab(cx); t.targets(cx).iter().any(|e| e.entry.is_dir) || t.visible(cx).iter().any(|e| e.entry.is_dir) },
            run: |_, cx| calc_sizes(cx)),
        cmd!("file.compress", "Compress to ZIP", Tools, Some(Icon::Archive), k!(), list: false, when: |cx| has_targets(cx) && writable(cx),
            run: |_, cx| compress(cx)),
        cmd!("file.extract", "Extract here", Tools, Some(Icon::Archive), k!(), list: false,
            when: |cx| writable(cx) && { let w = ws(cx); let w = w.read(cx); w.active_tab(cx).targets(cx).iter().any(|e| is_archive(&e.entry.name)) },
            run: |_, cx| extract(cx)),
        cmd!("file.multiRename", "Rename multiple…", Tools, Some(Icon::Rename), k!(finder: ["Mod+Shift+Enter"], explorer: ["Mod+M", "Ctrl+M"]), list: true, when: has_targets,
            run: |w, cx| crate::dialogs::multi_rename::show(w, cx)),
        cmd!("file.tags", "Tags…", File, Some(Icon::Tag), k!(all: ["Mod+Alt+G"]), list: true, when: has_targets,
            run: |w, cx| { let uris = targets(cx); crate::dialogs::tags::show(uris, w, cx) }),
        cmd!("file.share", "Share with my devices…", Network, Some(Icon::Share), k!(), list: false, when: |cx| share_target(cx).is_some(),
            run: |w, cx| { if let Some(t) = share_target(cx) { crate::dialogs::share::show(t, w, cx) } }),
        cmd!("go.sharing", "Sharing — shared folders and devices", Go, Some(Icon::Share), k!(), list: false, when: yes,
            run: |_, cx| with_ws(cx, |w, cx| w.navigate_active(SHARING_URI, cx))),
        cmd!("file.sendTo", "Send to device…", Network, Some(Icon::Send), k!(), list: false, when: |cx| has_targets(cx) && local_folder(cx),
            run: |w, cx| { let uris = targets(cx); crate::dialogs::send_to::show(uris, w, cx) }),
        cmd!("file.diff", "Compare files", Tools, Some(Icon::Diff), k!(), list: false,
            when: |cx| { let w = ws(cx); let w = w.read(cx); let t = w.active_tab(cx); t.selected_entries(cx).iter().filter(|e| !e.entry.is_dir).count() == 2 || (t.targets(cx).len() == 1 && w.other_tab(cx).is_some_and(|o| o.cursor_entry(cx).is_some())) },
            run: |w, cx| diff_files(w, cx)),
        cmd!("file.compareDirs", "Compare & sync folders", Tools, Some(Icon::Sync), k!(all: ["Mod+Shift+K"]), list: false, when: dual,
            run: |_, cx| { let w = ws(cx); let (l, r) = { let w = w.read(cx); (w.panes[0].active_tab().dir_uri(cx), w.panes[1].active_tab().dir_uri(cx)) };
                with_ws(cx, |w, cx| w.navigate_active(&crate::folder::compare_uri(&l, &r), cx)) }),

        // ---- selection ----
        cmd!("sel.all", "Select all", Edit, None, k!(all: ["Mod+A"]), list: true, when: yes,
            run: |_, cx| with_ws(cx, |w, cx| { let t = w.active_tab_mut(cx); t.select_all(cx); cx.notify() })),
        cmd!("sel.none", "Select none", Edit, None, k!(finder: ["Mod+Alt+A"], explorer: ["Mod+Shift+A"]), list: true, when: yes,
            run: |_, cx| with_ws(cx, |w, cx| { w.active_tab_mut(cx).select_only(None); cx.notify() })),
        cmd!("sel.invert", "Invert selection", Edit, None, k!(explorer: ["Mod+I"], commander: ["Num*"]), list: true, when: yes,
            run: |_, cx| with_ws(cx, |w, cx| { let t = w.active_tab_mut(cx); t.invert_selection(cx); cx.notify() })),
        cmd!("sel.pattern", "Select by pattern…", Edit, None, k!(all: ["Mod+Num+"], commander: ["Num+"]), list: true, when: yes,
            run: |_, cx| select_pattern(true, cx)),
        cmd!("sel.unpattern", "Deselect by pattern…", Edit, None, k!(all: ["Mod+Num-"], commander: ["Num-"]), list: true, when: yes,
            run: |_, cx| select_pattern(false, cx)),

        // ---- view ----
        cmd!("view.details", "Details view", View, Some(Icon::Rows), k!(finder: ["Mod+2"], explorer: ["Mod+Shift+6"]), list: false, when: yes,
            run: |_, cx| set_view(ViewMode::Details, cx)),
        cmd!("view.icons", "Icons view", View, Some(Icon::Grid), k!(finder: ["Mod+1"], explorer: ["Mod+Shift+2"]), list: false, when: yes,
            run: |_, cx| set_view(ViewMode::Icons, cx)),
        cmd!("view.columns", "Columns view", View, Some(Icon::Columns), k!(finder: ["Mod+3"], explorer: ["Mod+Shift+5", "Ctrl+Shift+5"]), list: false, when: yes,
            run: |_, cx| set_view(ViewMode::Columns, cx)),
        cmd!("view.gallery", "Gallery view", View, Some(Icon::Gallery), k!(finder: ["Mod+4"], explorer: ["Mod+Shift+8"]), list: false, when: yes,
            run: |_, cx| set_view(ViewMode::Gallery, cx)),
        cmd!("view.preview", "Toggle preview pane", View, Some(Icon::SidebarRight), k!(finder: ["Mod+Shift+P"], explorer: ["Alt+P"]), list: false, when: yes,
            run: |_, cx| Settings::update(cx, |d| d.preview_pane = !d.preview_pane)),
        cmd!("file.info", "Get Info", File, Some(Icon::Info), k!(finder: ["Mod+I"], explorer: ["Alt+Enter"]), list: false, when: yes,
            run: |_, cx| Settings::update(cx, |d| d.preview_pane = true)),
        cmd!("view.hidden", "Toggle hidden items", View, Some(Icon::Eye), k!(finder: ["Mod+Shift+."], explorer: ["Mod+H", "Mod+Shift+."]), list: false, when: yes,
            run: |_, cx| Settings::update(cx, |d| d.show_hidden = !d.show_hidden)),
        cmd!("view.compact", "Toggle compact spacing", View, None, k!(), list: false, when: yes,
            run: |_, cx| Settings::update(cx, |d| d.compact = !d.compact)),
        cmd!("view.stripes", "Toggle alternating row colors", View, None, k!(), list: false, when: yes,
            run: |_, cx| Settings::update(cx, |d| d.stripes = !d.stripes)),
        cmd!("view.pathBar", "Toggle path bar", View, None, k!(finder: ["Mod+Alt+P"]), list: false, when: yes,
            run: |_, cx| Settings::update(cx, |d| d.path_bar = !d.path_bar)),
        cmd!("view.collapseAll", "Collapse all folders", View, None, k!(all: ["Mod+Alt+Left"]), list: false,
            when: |cx| { let w = ws(cx); let w = w.read(cx); !w.active_tab(cx).expanded.is_empty() },
            run: |_, cx| { let id = active_id(cx); with_ws(cx, |w, cx| w.collapse_all(id, cx)) }),
        cmd!("view.find", "Filter this folder", View, Some(Icon::Search), k!(all: ["Mod+F"], explorer: ["Mod+E"]), list: false, when: yes,
            run: |_, cx| { let p = ws(cx).read(cx).pane_index(cx); state::update_ui(cx, |u| u.focus_filter_request = Some(p)) }),
        cmd!("view.search", "Search in subfolders…", Tools, Some(Icon::Search), k!(finder: ["Mod+Alt+F"], explorer: ["Mod+Shift+F"], commander: ["Alt+F7"]), list: false, when: is_folder,
            run: |_, cx| deep_search(false, cx)),
        cmd!("view.searchContent", "Find text in files…", Tools, Some(Icon::Search), k!(), list: false, when: is_folder,
            run: |_, cx| deep_search(true, cx)),

        // ---- bookmarks, network, app ----
        cmd!("bookmark.toggle", "Add to / remove from Favorites", Go, Some(Icon::Star), k!(finder: ["Mod+Ctrl+T"], explorer: ["Mod+B"], commander: ["Mod+D"]), list: false, when: is_folder,
            run: |_, cx| toggle_bookmark(cx)),
        cmd!("net.connect", "Connect to server…", Network, Some(Icon::Server), k!(all: ["Mod+K"]), list: false, when: yes,
            run: |w, cx| crate::dialogs::connect::show(None, w, cx)),
        cmd!("net.cloud", "Add cloud account (Google Drive, Dropbox, OneDrive)…", Network, Some(Icon::Cloud), k!(), list: false, when: yes,
            run: |w, cx| crate::dialogs::cloud::show(w, cx)),
        cmd!("net.pair", "Pair a device…", Network, Some(Icon::Link), k!(), list: false, when: yes,
            run: |w, cx| crate::dialogs::pair::show(None, w, cx)),
        cmd!("net.scan", "Scan for nearby devices", Network, Some(Icon::Radar), k!(), list: false, when: yes,
            run: |_, cx| { let d = AppState::get(cx).devices.clone(); d.update(cx, |d, cx| d.scan(cx)) }),
        cmd!("net.signInAs", "Sign in as another user…", Network, Some(Icon::User), k!(), list: false,
            when: |cx| { let w = ws(cx); let w = w.read(cx); let s = w.active_tab(cx).source(cx); s.kind == SourceKind::Folder && !s.info.as_ref().is_some_and(|i| i.local) },
            run: |w, cx| { let uri = ws(cx).read(cx).active_tab(cx).dir_uri(cx); crate::dialogs::sign_in::show(uri, None, w, cx) }),
        cmd!("transfers.show", "Show transfers", App, Some(Icon::Transfer), k!(finder: ["Mod+Alt+L"], explorer: ["Mod+J"]), list: false, when: yes,
            run: |_, cx| { let t = AppState::get(cx).transfers.clone(); t.update(cx, |t, cx| { t.flyout_open = !t.flyout_open; cx.notify() }) }),
        cmd!("app.palette", "Command palette…", App, Some(Icon::Command), k!(all: ["Mod+P"], explorer: ["Mod+Shift+P"]), list: false, when: yes,
            run: |w, cx| crate::views::palette::toggle(w, cx)),
        cmd!("app.settings", "Settings…", App, Some(Icon::Settings), k!(all: ["Mod+,"]), list: false, when: yes,
            run: |w, cx| crate::dialogs::settings::show(None, w, cx)),
        cmd!("app.shortcuts", "Customize keyboard shortcuts…", App, Some(Icon::Command), k!(), list: false, when: yes,
            run: |w, cx| crate::dialogs::settings::show(Some("shortcuts"), w, cx)),
        cmd!("app.keymap", "Switch keyboard style (Finder / Explorer / Commander)", App, None, k!(), list: false, when: yes,
            run: |_, cx| { Settings::update(cx, |d| d.keymap = match d.keymap { Keymap::Finder => Keymap::Explorer, Keymap::Explorer => Keymap::Commander, Keymap::Commander => Keymap::Finder });
                let l = Settings::get(cx).keymap.label(); toast(cx, format!("{l} keys")) }),
        cmd!("app.makeDefaultBrowser", "Make Cross Explore the default file browser", App, Some(Icon::Folder), k!(), list: false, when: yes,
            run: |_, cx| match crate::default_app::make_default() {
                Ok(m) => toast(cx, m),
                Err(e) => toast_error(cx, e),
            }),
        cmd!("app.restoreDefaultBrowser", RESTORE_BROWSER_LABEL, App, None, k!(), list: false, when: yes,
            run: |_, cx| match crate::default_app::restore_system() {
                Ok(m) => toast(cx, m),
                Err(e) => toast_error(cx, e),
            }),
        cmd!("app.saveWorkspace", "Save workspace…", App, None, k!(), list: false, when: yes,
            run: |_, cx| save_workspace(cx)),
        cmd!("app.newWindow", "New window", App, None, k!(all: ["Mod+N"]), list: false, when: yes,
            run: |_, cx| toast(cx, "Cross Explore keeps one window; open a new tab instead (⌘T)")),
    ];
    // "Open in …" for installed editors and terminals.
    for app in crate::devapps::KNOWN {
        v.push(Command {
            id: app.command_id,
            label: app.label,
            group: Group::Tools,
            icon: Some(if app.terminal { Icon::Terminal } else { Icon::External }),
            keys: Keys::default(),
            list: false,
            when: app.when,
            hidden: no,
            run: app.run,
        });
    }
    v
});

pub fn by_id(id: &str) -> Option<&'static Command> {
    COMMANDS.iter().find(|c| c.id == id)
}

pub fn enabled(id: &str, cx: &App) -> bool {
    by_id(id).is_some_and(|c| (c.when)(cx))
}

/// Run a command (skipped when it doesn't apply right now).
pub fn run(id: &str, window: &mut Window, cx: &mut App) {
    if state::ui(cx).recording_keys {
        return;
    }
    let Some(c) = by_id(id) else { return };
    if !(c.when)(cx) {
        return;
    }
    note_used(c, cx);
    (c.run)(window, cx);
}

// ---- recently used (the command bar's strip) ----

const NOT_RECENT: &[&str] = &[
    "file.newFolder", "edit.cut", "edit.copy", "edit.paste", "file.rename", "file.sendTo", "file.trash", "file.open", "file.quicklook", "view.preview",
    "view.details", "view.icons", "view.columns", "view.gallery", "sel.all", "sel.none", "app.palette", "app.settings",
];

fn note_used(c: &Command, cx: &mut App) {
    if NOT_RECENT.contains(&c.id) || matches!(c.group, Group::Navigate | Group::Tabs) {
        return;
    }
    if Settings::get(cx).recent_commands.first().map(|s| s.as_str()) == Some(c.id) {
        return;
    }
    let id = c.id.to_string();
    Settings::update(cx, |d| {
        d.recent_commands.retain(|x| x != &id);
        d.recent_commands.insert(0, id);
        d.recent_commands.truncate(12);
    });
}

// ---- keys ----

/// Combos macOS takes before the app sees them.
const MAC_RESERVED: &[&str] = &["Mod+`", "Mod+Shift+`", "Mod+Tab", "Mod+Shift+Tab", "Mod+H", "Mod+Alt+H", "Mod+M", "Mod+Q", "Mod+Shift+3", "Mod+Shift+4", "Mod+Shift+5", "Mod+Space"];

pub fn reachable(combo: &str) -> bool {
    !cfg!(target_os = "macos") || !MAC_RESERVED.contains(&combo)
}

/// Keys that run `c` now, most specific first (own keymap, shared, inherited).
pub fn ranked(c: &Command, cx: &App) -> Vec<(String, i32)> {
    let s = Settings::get(cx);
    if let Some(custom) = s.key_bindings.get(c.id) {
        return custom.iter().map(|k| (k.clone(), -1)).collect();
    }
    let claimed: std::collections::HashSet<&String> = s.key_bindings.values().flatten().collect();
    let k = c.keys;
    let own = match s.keymap {
        Keymap::Finder => k.finder,
        Keymap::Explorer => k.explorer,
        Keymap::Commander => k.commander,
    };
    let inherited: &[&str] = if s.keymap == Keymap::Commander { k.explorer } else { &[] };
    own.iter()
        .map(|x| (x.to_string(), 0))
        .chain(k.all.iter().map(|x| (x.to_string(), 1)))
        .chain(inherited.iter().map(|x| (x.to_string(), 2)))
        .filter(|(key, _)| !claimed.contains(key))
        .collect()
}

pub fn keys_for(c: &Command, cx: &App) -> Vec<String> {
    ranked(c, cx).into_iter().map(|(k, _)| k).filter(|k| reachable(k)).collect()
}

/// Shortcut label for a command (first binding).
pub fn shortcut(id: &str, cx: &App) -> Option<SharedString> {
    let c = by_id(id)?;
    keys_for(c, cx).first().map(|k| format_combo(k).into())
}

/// Human label: "⌘⇧N" on macOS, "Ctrl+Shift+N" elsewhere.
pub fn format_combo(combo: &str) -> String {
    let parts: Vec<&str> = split_combo(combo);
    if cfg!(target_os = "macos") {
        parts
            .iter()
            .map(|p| match *p {
                "Mod" => "⌘",
                "Ctrl" => "⌃",
                "Alt" => "⌥",
                "Shift" => "⇧",
                "Up" => "↑",
                "Down" => "↓",
                "Left" => "←",
                "Right" => "→",
                "Enter" => "↩",
                "Backspace" => "⌫",
                "Delete" => "⌦",
                "Escape" => "⎋",
                "Tab" => "⇥",
                x => x,
            })
            .collect()
    } else {
        parts
            .iter()
            .map(|p| match *p {
                "Mod" => "Ctrl",
                "Up" => "↑",
                "Down" => "↓",
                "Left" => "←",
                "Right" => "→",
                x => x,
            })
            .collect::<Vec<_>>()
            .join("+")
    }
}

fn split_combo(combo: &str) -> Vec<&str> {
    // "Mod+Num+" ends in a "+" key.
    if let Some(stripped) = combo.strip_suffix("++") {
        let mut v: Vec<&str> = stripped.split('+').collect();
        v.push("+");
        return v;
    }
    if combo.ends_with("Num+") {
        let mut v: Vec<&str> = combo[..combo.len() - 1].split('+').filter(|s| !s.is_empty()).collect();
        if let Some(last) = v.last_mut() {
            *last = "Num+";
        }
        return v;
    }
    combo.split('+').collect()
}

/// "Mod+Shift+N" → GPUI's "cmd-shift-n" (or "ctrl-shift-n" off a Mac).
/// None for keys GPUI can't bind (numpad-specific, mouse buttons).
pub fn to_gpui(combo: &str) -> Option<String> {
    let parts = split_combo(combo);
    let (key, mods) = parts.split_last()?;
    let mut out = vec![];
    for m in mods {
        out.push(match *m {
            "Mod" => {
                if cfg!(target_os = "macos") {
                    "cmd"
                } else {
                    "ctrl"
                }
            }
            "Ctrl" => "ctrl",
            "Alt" => "alt",
            "Shift" => "shift",
            _ => return None,
        });
    }
    let key = match *key {
        "Left" => "left".to_string(),
        "Right" => "right".into(),
        "Up" => "up".into(),
        "Down" => "down".into(),
        "Enter" => "enter".into(),
        "Backspace" => "backspace".into(),
        "Delete" => "delete".into(),
        "Space" => "space".into(),
        "Tab" => "tab".into(),
        "Escape" => "escape".into(),
        "Home" => "home".into(),
        "End" => "end".into(),
        "PageUp" => "pageup".into(),
        "PageDown" => "pagedown".into(),
        "Num+" | "Num-" | "Num*" | "BrowserBack" | "BrowserForward" => return None,
        k if k.starts_with('F') && k.len() > 1 && k[1..].chars().all(|c| c.is_ascii_digit()) => k.to_lowercase(),
        k => k.to_lowercase(),
    };
    out.push(&key);
    let mut s = out[..out.len() - 1].join("-");
    if !s.is_empty() {
        s.push('-');
    }
    s.push_str(&key);
    Some(s)
}

/// GPUI wants `&'static str` keystrokes: intern the few distinct ones we make.
pub fn intern(s: String) -> &'static str {
    use std::cell::RefCell;
    use std::collections::HashSet;
    thread_local!(static SET: RefCell<HashSet<&'static str>> = RefCell::new(HashSet::new()));
    SET.with(|set| {
        let mut set = set.borrow_mut();
        if let Some(x) = set.get(s.as_str()) {
            return *x;
        }
        let x: &'static str = Box::leak(s.into_boxed_str());
        set.insert(x);
        x
    })
}

/// Is a combo "plain" (no Mod/Ctrl/Alt, not an F-key)? Those don't apply in text fields.
fn plain(combo: &str) -> bool {
    let parts = split_combo(combo);
    let key = parts.last().copied().unwrap_or("");
    let has_mod = parts.iter().any(|p| matches!(*p, "Mod" | "Ctrl" | "Alt"));
    let fkey = key.starts_with('F') && key.len() > 1 && key[1..].chars().all(|c| c.is_ascii_digit());
    !has_mod && !fkey
}

/// (Re)build every key binding: the base bindings for lists, text fields and
/// dialogs, then the commands' keys for the active keymap.
pub fn bind_all(cx: &mut App) {
    cx.clear_key_bindings();
    crate::ui::text_input::bind_keys(cx);
    crate::views::file_list::bind_keys(cx);
    crate::ui::modal::bind_keys(cx);
    crate::views::quicklook::bind_keys(cx);
    crate::term::bind_keys(cx);
    let mut bindings = vec![];
    for c in COMMANDS.iter() {
        // Lower precedence first: GPUI lets later bindings win at equal depth.
        let mut r = ranked(c, cx);
        r.sort_by_key(|(_, rank)| -rank);
        for (combo, _) in r {
            let Some(k) = to_gpui(&combo) else { continue };
            let ctx = if c.list {
                if plain(&combo) {
                    "FileList && !TextInput"
                } else {
                    "FileList"
                }
            } else if plain(&combo) {
                "Workspace && !TextInput && !Modal && !QuickLook && !Terminal"
            } else if c.id == "view.terminal" || k.contains("cmd-") {
                // A focused terminal takes every key but Cmd shortcuts (macOS)
                // and the one that toggles it.
                "Workspace && !Modal"
            } else {
                "Workspace && !Modal && !Terminal"
            };
            bindings.push(KeyBinding::new(intern(k), RunCommand(c.id), Some(ctx)));
        }
    }
    cx.bind_keys(bindings);
}

// ---- command implementations that need a bit more ----

fn targets(cx: &App) -> Vec<String> {
    let w = ws(cx);
    let w = w.read(cx);
    w.active_tab(cx).target_uris(cx)
}

fn open_targets(cx: &mut App) {
    let id = active_id(cx);
    with_ws(cx, |w, cx| {
        let sel = w.active_tab(cx).targets(cx);
        let dirs = sel.iter().filter(|e| e.entry.is_dir || is_archive(&e.entry.name)).count();
        if dirs == 1 && sel.len() == 1 {
            w.open_item(id, &sel[0], false, cx);
            return;
        }
        // Several folders open in tabs; files open in their apps.
        for e in sel {
            let tab = e.entry.is_dir || is_archive(&e.entry.name);
            w.open_item(id, &e, tab, cx);
        }
    });
}

fn select_pattern(select: bool, cx: &mut App) {
    crate::dialogs::prompt(
        cx,
        if select { "Select by pattern" } else { "Deselect by pattern" }.into(),
        "Names matching (wildcards like *.jpg; separate several with ;)".into(),
        "*".into(),
        if select { "Select" } else { "Deselect" }.into(),
        move |p, _, cx| {
            with_ws(cx, |w, cx| {
                let t = w.active_tab_mut(cx);
                t.select_pattern(&p, select, cx);
                cx.notify();
            })
        },
    );
}

fn calc_sizes(cx: &mut App) {
    let (uris, cursor_key) = {
        let w = ws(cx);
        let w = w.read(cx);
        let t = w.active_tab(cx);
        let sel = t.selected_entries(cx);
        let list = if sel.is_empty() { t.visible(cx).to_vec() } else { sel };
        (list.iter().filter(|e| e.entry.is_dir).map(|e| t.uri_of(e, cx)).collect::<Vec<_>>(), t.cursor_entry(cx).map(|e| e.key().to_string()))
    };
    for u in uris {
        crate::sizes::compute(u, cx);
    }
    if Settings::get(cx).keymap == Keymap::Commander {
        if let Some(k) = cursor_key {
            with_ws(cx, |w, cx| {
                w.active_tab_mut(cx).toggle(&k);
                cx.notify()
            });
        }
    }
}

fn compress(cx: &mut App) {
    let uris = targets(cx);
    let dir = ws(cx).read(cx).active_tab(cx).dir_uri(cx);
    let base = if uris.len() == 1 {
        let n = uri_name(&uris[0]);
        match n.rfind('.') {
            Some(i) if i > 0 => n[..i].to_string(),
            _ => n,
        }
    } else {
        "Archive".into()
    };
    crate::dialogs::prompt(cx, "Compress to ZIP".into(), "Archive name".into(), format!("{base}.zip"), "Compress".into(), move |name, _, cx| {
        let dest = crate::format::child_uri(&dir, &name);
        state::submit(cx, "compress", uris.clone(), Some(dest), Some(cx_transfer::ConflictPolicy::KeepBoth));
    });
}

fn extract(cx: &mut App) {
    let (uris, dir) = {
        let w = ws(cx);
        let w = w.read(cx);
        let t = w.active_tab(cx);
        (t.targets(cx).iter().filter(|e| is_archive(&e.entry.name)).map(|e| t.uri_of(e, cx)).collect::<Vec<_>>(), t.dir_uri(cx))
    };
    state::submit(cx, "extract", uris, Some(dir), Some(cx_transfer::ConflictPolicy::KeepBoth));
}

fn deep_search(content: bool, cx: &mut App) {
    let (title, filter, dir) = {
        let w = ws(cx);
        let w = w.read(cx);
        let t = w.active_tab(cx);
        (t.title(cx), t.filter.clone(), t.dir_uri(cx))
    };
    crate::dialogs::prompt(
        cx,
        if content { "Find text in files" } else { "Search in subfolders" }.into(),
        if content { format!("Text to find in “{title}” and below") } else { format!("Name contains (wildcards like *.pdf work) — in “{title}” and below") },
        filter,
        "Search".into(),
        move |q, _, cx| {
            let uri = search_uri(&dir, &q, content);
            with_ws(cx, |w, cx| w.navigate_active(&uri, cx));
        },
    );
}

fn toggle_bookmark(cx: &mut App) {
    let (title, dir) = {
        let w = ws(cx);
        let w = w.read(cx);
        let t = w.active_tab(cx);
        (t.title(cx), t.dir_uri(cx))
    };
    let added = Settings::toggle_bookmark(cx, &title, &dir);
    toast(cx, if added { format!("Added “{title}” to Favorites") } else { format!("Removed “{title}” from Favorites") });
}

fn diff_files(window: &mut Window, cx: &mut App) {
    let pair = {
        let w = ws(cx);
        let w = w.read(cx);
        let t = w.active_tab(cx);
        let files: Vec<_> = t.selected_entries(cx).into_iter().filter(|e| !e.entry.is_dir).collect();
        if files.len() == 2 {
            Some((t.uri_of(&files[0], cx), t.uri_of(&files[1], cx)))
        } else {
            let a = t.targets(cx).first().map(|e| t.uri_of(e, cx));
            let b = w.other_tab(cx).and_then(|o| o.cursor_entry(cx).map(|e| o.uri_of(&e, cx)));
            a.zip(b)
        }
    };
    if let Some((a, b)) = pair {
        crate::dialogs::diff::show(a, b, window, cx);
    }
}

fn save_workspace(cx: &mut App) {
    crate::dialogs::prompt(cx, "Save workspace".into(), "Name".into(), "My workspace".into(), "Save".into(), move |name, _, cx| {
        let snap = ws(cx).read(cx).snapshot(&name, cx);
        Settings::update(cx, |d| {
            d.workspaces.retain(|w| w.name != name);
            d.workspaces.push(snap);
        });
        toast(cx, format!("Saved workspace “{name}”"));
    });
}

/// A menu entry that runs command `id` (label, icon and shortcut from the registry).
pub fn item(id: &'static str, cx: &App) -> crate::state::MenuItem {
    let c = by_id(id).unwrap_or_else(|| panic!("unknown command {id}"));
    let mut m = crate::state::MenuItem::new(c.label, move |w, cx| run(id, w, cx)).shortcut(shortcut(id, cx)).enabled((c.when)(cx));
    if let Some(i) = c.icon {
        m = m.icon(i);
    }
    m
}

/// Like `item`, with another label.
pub fn item_as(id: &'static str, label: &str, cx: &App) -> crate::state::MenuItem {
    let mut m = item(id, cx);
    if let crate::state::MenuItem::Action { label: l, .. } = &mut m {
        *l = label.to_string().into();
    }
    m
}

/// Is command `id` hidden from menus right now?
pub fn hidden(id: &str, cx: &App) -> bool {
    by_id(id).is_some_and(|c| (c.hidden)(cx))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combos_convert_to_gpui() {
        let m = if cfg!(target_os = "macos") { "cmd" } else { "ctrl" };
        assert_eq!(to_gpui("Mod+Shift+N").as_deref(), Some(format!("{m}-shift-n").as_str()));
        assert_eq!(to_gpui("F5").as_deref(), Some("f5"));
        assert_eq!(to_gpui("Alt+Left").as_deref(), Some("alt-left"));
        assert_eq!(to_gpui("Mod+[").as_deref(), Some(format!("{m}-[").as_str()));
        assert_eq!(to_gpui("Space").as_deref(), Some("space"));
        assert_eq!(to_gpui("Mod+Num+"), None);
        assert_eq!(to_gpui("Num*"), None);
    }

    #[test]
    fn plain_keys() {
        assert!(plain("Space"));
        assert!(plain("Shift+Delete"));
        assert!(!plain("F2"));
        assert!(!plain("Mod+C"));
    }

    #[test]
    fn every_command_has_a_unique_id_and_bindable_keys() {
        let mut seen = std::collections::HashSet::new();
        for c in COMMANDS.iter() {
            assert!(seen.insert(c.id), "duplicate id {}", c.id);
            for k in c.keys.all.iter().chain(c.keys.finder).chain(c.keys.explorer).chain(c.keys.commander) {
                if let Some(g) = to_gpui(k) {
                    // Panics if GPUI can't parse it.
                    let _ = KeyBinding::new(intern(g), RunCommand(c.id), Some("FileList && !TextInput"));
                }
            }
        }
    }

    #[test]
    fn mac_labels() {
        if cfg!(target_os = "macos") {
            assert_eq!(format_combo("Mod+Shift+N"), "⌘⇧N");
            assert_eq!(format_combo("Alt+Left"), "⌥←");
        }
    }
}
