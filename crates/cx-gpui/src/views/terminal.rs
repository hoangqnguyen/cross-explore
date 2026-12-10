//! The terminal panel (docked bottom or right), ported from
//! `TerminalPanel.svelte`.
//!
//! Commander One-style: the shell opens in the current tab's folder. Each
//! file tab keeps its own session for as long as the panel stays open:
//! switching tabs only shows another one, it never restarts the shell.
//! Closing the panel ends every session; closing a tab ends its own.

use crate::icons::{icon, Icon};
use crate::settings::Settings;
use crate::state::{self, MenuItem};
use crate::term::element::TermGrid;
use crate::term::keys;
use crate::term::session::{GridSize, Msg, Session, Target};
use crate::term::{TermCopy, TermPaste};
use crate::theme::Theme;
use crate::workspace::ws;
use alacritty_terminal::grid::Scroll;
use alacritty_terminal::index::{Column, Line, Point as GridPoint, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::TermMode;
use futures::channel::mpsc::{self, UnboundedSender};
use futures::StreamExt;
use gpui::{
    div, prelude::*, px, AnyElement, App, Bounds, ClipboardItem, Context, Entity, EntityInputHandler, FocusHandle, Global, KeyDownEvent, Modifiers,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollEvent, SharedString, Size, Task, UTF16Selection, Window,
};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::atomic::Ordering;

struct PanelGlobal(Entity<TerminalPanel>);
impl Global for PanelGlobal {}

/// The panel, when open.
pub fn render(window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    let open = state::ui(cx).terminal_open;
    let existing = cx.try_global::<PanelGlobal>().map(|g| g.0.clone());
    if !open {
        if let Some(panel) = existing {
            if panel.read(cx).open {
                // The panel unmounts on close (as in the web app): every shell ends.
                let had_focus = panel.read(cx).focus.contains_focused(window, cx);
                panel.update(cx, |p, cx| p.close_all(cx));
                if had_focus {
                    state::update_ui(cx, |u| u.focus_list_request = true);
                }
            }
        }
        return None;
    }
    let panel = existing.unwrap_or_else(|| {
        let p = cx.new(TerminalPanel::new);
        cx.set_global(PanelGlobal(p.clone()));
        p
    });
    if !panel.read(cx).open {
        panel.update(cx, |p, _| {
            p.open = true;
            p.focus_pending = true;
        });
    }
    Some(panel.into_any_element())
}

/// Where the grid was last painted (for mouse hit-testing and the IME).
#[derive(Clone, Copy)]
pub struct Geometry {
    pub origin: Point<Pixels>,
    pub cell: Size<Pixels>,
    pub size: GridSize,
    pub cursor: Option<Bounds<Pixels>>,
}

struct Empty;
impl Render for Empty {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

#[derive(Clone, Copy)]
struct TermResize;

pub struct TerminalPanel {
    pub focus: FocusHandle,
    /// Sessions by workspace tab id.
    sessions: HashMap<u64, Session>,
    active_tab: Option<u64>,
    next_seq: u64,
    tx: UnboundedSender<Msg>,
    _pump: Task<()>,
    open: bool,
    focus_pending: bool,
    /// Text being composed in an input method.
    pub marked: Option<String>,
    pub geometry: Option<Geometry>,
    last_size: GridSize,
    selecting: bool,
    /// Last cell a mouse motion was reported for.
    mouse_cell: Option<(usize, usize)>,
}

impl TerminalPanel {
    fn new(cx: &mut Context<Self>) -> TerminalPanel {
        let (tx, mut rx) = mpsc::unbounded::<Msg>();
        let pump = cx.spawn(async move |this, cx| {
            while let Some(msg) = rx.next().await {
                if this.update(cx, |p, cx| p.on_msg(msg, cx)).is_err() {
                    break;
                }
            }
        });
        TerminalPanel {
            focus: cx.focus_handle(),
            sessions: HashMap::new(),
            active_tab: None,
            next_seq: 1,
            tx,
            _pump: pump,
            open: false,
            focus_pending: false,
            marked: None,
            geometry: None,
            last_size: GridSize { cols: 80, rows: 12 },
            selecting: false,
            mouse_cell: None,
        }
    }

    fn on_msg(&mut self, msg: Msg, cx: &mut Context<Self>) {
        match msg {
            Msg::Dirty(seq) => {
                let active = self.active_seq();
                if let Some(s) = self.sessions.values().find(|s| s.seq == seq) {
                    s.shared.dirty.store(false, Ordering::SeqCst);
                    if active == Some(seq) {
                        cx.notify();
                    }
                }
            }
            Msg::Exit(seq, code) => {
                if let Some(s) = self.sessions.values_mut().find(|s| s.seq == seq) {
                    s.status = Some(match code {
                        Some(c) => format!("Process exited ({c})"),
                        None => "Process exited".into(),
                    });
                    cx.notify();
                }
            }
            Msg::Clipboard(text) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
        }
    }

    fn close_all(&mut self, cx: &mut Context<Self>) {
        for s in self.sessions.values() {
            s.dispose(cx);
        }
        self.sessions.clear();
        self.active_tab = None;
        self.open = false;
        self.marked = None;
        self.selecting = false;
    }

    fn active(&self) -> Option<&Session> {
        self.sessions.get(&self.active_tab?)
    }

    fn active_mut(&mut self) -> Option<&mut Session> {
        self.sessions.get_mut(&self.active_tab?)
    }

    fn active_seq(&self) -> Option<u64> {
        self.active().map(|s| s.seq)
    }

    /// Follow the workspace: a session for the active tab (started in its
    /// folder on first show), none for tabs that were closed.
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (live, tab_id, uri, title) = {
            let w = ws(cx).read(cx);
            let live: HashSet<u64> = w.all_tabs().map(|t| t.id).collect();
            let tab = w.active_tab(cx);
            let src = tab.source(cx);
            (live, tab.id, src.is_folder().then(|| src.dir_uri()), tab.title(cx))
        };
        let gone: Vec<u64> = self.sessions.keys().copied().filter(|id| !live.contains(id)).collect();
        for id in gone {
            if let Some(s) = self.sessions.remove(&id) {
                s.dispose(cx);
            }
        }
        if !self.sessions.contains_key(&tab_id) {
            let seq = self.next_seq;
            self.next_seq += 1;
            let session = match Target::for_uri(uri.as_deref(), title.clone()) {
                Ok(target) => {
                    let (session, started) = Session::start(seq, target, self.last_size, self.tx.clone(), cx);
                    cx.spawn(async move |this, cx| {
                        let result = started.await;
                        let _ = this.update(cx, |p, cx| {
                            match p.sessions.values_mut().find(|s| s.seq == seq) {
                                Some(s) => s.on_started(result, cx),
                                // Closed while starting.
                                None => {
                                    if let Ok(id) = result {
                                        crate::backend::engine(cx).terminals.close(id)
                                    }
                                }
                            }
                            cx.notify();
                        });
                    })
                    .detach();
                    session
                }
                Err(status) => Session::failed(seq, title, status, self.last_size),
            };
            self.sessions.insert(tab_id, session);
        }
        if self.active_tab != Some(tab_id) {
            // Switching tabs keeps the keyboard in the terminal if it was there.
            if self.active_tab.is_some() && self.focus.is_focused(window) {
                self.focus_pending = true;
            }
            self.active_tab = Some(tab_id);
            self.marked = None;
            self.selecting = false;
        }
    }

    /// Called by the grid element with the size that fits: resize the shown
    /// session (screen and PTY) and hand back its screen.
    pub fn fit(&mut self, size: GridSize, cx: &mut Context<Self>) -> Option<std::sync::Arc<crate::term::session::Shared>> {
        self.last_size = size;
        let s = self.active_mut()?;
        s.resize(size, cx);
        Some(s.shared.clone())
    }

    /// Type into the shell: back to the bottom, as terminals do.
    fn write_user(&mut self, bytes: &[u8], cx: &mut Context<Self>) {
        let Some(s) = self.active() else { return };
        if s.id().is_none() {
            return;
        }
        s.write(bytes, cx);
        let mut screen = s.shared.screen();
        if screen.term.grid().display_offset() != 0 {
            screen.term.scroll_display(Scroll::Bottom);
            drop(screen);
            cx.notify();
        }
    }

    fn mode(&self) -> TermMode {
        self.active().map(|s| s.shared.mode()).unwrap_or_default()
    }

    // ---- keyboard ----

    fn key_down(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let ks = &e.keystroke;
        let mode = self.mode();
        // Shift+PageUp/PageDown page through the scrollback.
        if ks.modifiers.shift && !ks.modifiers.control && !ks.modifiers.alt && !ks.modifiers.platform && !mode.contains(TermMode::ALT_SCREEN) {
            let scroll = match ks.key.as_str() {
                "pageup" => Some(Scroll::PageUp),
                "pagedown" => Some(Scroll::PageDown),
                _ => None,
            };
            if let Some(scroll) = scroll {
                if let Some(s) = self.active() {
                    s.shared.screen().term.scroll_display(scroll);
                }
                cx.stop_propagation();
                cx.notify();
                return;
            }
        }
        if let Some(bytes) = keys::to_bytes(ks, mode) {
            self.clear_selection();
            self.write_user(&bytes, cx);
            cx.stop_propagation();
        }
    }

    fn copy(&mut self, _: &TermCopy, _: &mut Window, cx: &mut Context<Self>) {
        let text = self.active().and_then(|s| s.shared.screen().term.selection_to_string());
        if let Some(text) = text.filter(|t| !t.is_empty()) {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn paste(&mut self, _: &TermPaste, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|i| i.text()) {
            let bytes = keys::paste_bytes(&text, self.mode());
            self.write_user(&bytes, cx);
        }
    }

    fn clear_selection(&mut self) {
        if let Some(s) = self.active() {
            let mut screen = s.shared.screen();
            if screen.term.selection.is_some() {
                screen.term.selection = None;
            }
        }
    }

    // ---- mouse ----

    /// The cell under `pos`: viewport (col, row), grid point and side.
    fn cell_at(&self, pos: Point<Pixels>) -> Option<(usize, usize, GridPoint, Side)> {
        let g = self.geometry?;
        let s = self.active()?;
        let x = (pos.x - g.origin.x) / g.cell.width;
        let y = (pos.y - g.origin.y) / g.cell.height;
        let col = (x.max(0.).floor() as usize).min(g.size.cols.saturating_sub(1) as usize);
        let row = (y.max(0.).floor() as usize).min(g.size.rows.saturating_sub(1) as usize);
        let side = if x - x.floor() < 0.5 { Side::Left } else { Side::Right };
        let offset = s.shared.screen().term.grid().display_offset() as i32;
        Some((col, row, GridPoint::new(Line(row as i32 - offset), Column(col)), side))
    }

    /// Report a mouse event to a program that asked for them (vim, htop, …).
    fn report_mouse(&self, button: u8, pressed: bool, col: usize, row: usize, mods: &Modifiers, cx: &App) {
        let Some(s) = self.active() else { return };
        let mode = s.shared.mode();
        let mut b = button;
        if mods.shift {
            b += 4;
        }
        if mods.alt {
            b += 8;
        }
        if mods.control {
            b += 16;
        }
        let bytes = if mode.contains(TermMode::SGR_MOUSE) {
            format!("\x1b[<{b};{};{}{}", col + 1, row + 1, if pressed { 'M' } else { 'm' }).into_bytes()
        } else {
            if col + 33 > 255 || row + 33 > 255 {
                return;
            }
            let b = if pressed { b } else { (b & !3) | 3 };
            vec![0x1b, b'[', b'M', 32 + b, (col + 33) as u8, (row + 33) as u8]
        };
        s.write(&bytes, cx);
    }

    fn mouse_mode(&self, mods: &Modifiers) -> bool {
        !mods.shift && self.mode().intersects(TermMode::MOUSE_MODE)
    }

    fn mouse_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        let Some((col, row, point, side)) = self.cell_at(e.position) else { return };
        let button = match e.button {
            MouseButton::Left => 0,
            MouseButton::Middle => 1,
            MouseButton::Right => 2,
            _ => return,
        };
        if self.mouse_mode(&e.modifiers) {
            self.report_mouse(button, true, col, row, &e.modifiers, cx);
            self.mouse_cell = Some((col, row));
            return;
        }
        match e.button {
            MouseButton::Left => {
                let ty = match e.click_count {
                    2 => SelectionType::Semantic,
                    n if n >= 3 => SelectionType::Lines,
                    _ => SelectionType::Simple,
                };
                if let Some(s) = self.active() {
                    s.shared.screen().term.selection = Some(Selection::new(ty, point, side));
                }
                self.selecting = true;
                cx.notify();
            }
            MouseButton::Right => self.context_menu(e.position, cx),
            _ => {}
        }
    }

    fn mouse_move(&mut self, e: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some((col, row, point, side)) = self.cell_at(e.position) else { return };
        if self.mouse_mode(&e.modifiers) {
            let mode = self.mode();
            let report = match e.pressed_button {
                Some(_) => mode.intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION),
                None => mode.contains(TermMode::MOUSE_MOTION),
            };
            if report && self.mouse_cell != Some((col, row)) {
                self.mouse_cell = Some((col, row));
                let button = match e.pressed_button {
                    Some(MouseButton::Left) => 0,
                    Some(MouseButton::Middle) => 1,
                    Some(MouseButton::Right) => 2,
                    _ => 3,
                };
                self.report_mouse(32 + button, true, col, row, &e.modifiers, cx);
            }
            return;
        }
        if !self.selecting {
            return;
        }
        if e.pressed_button != Some(MouseButton::Left) {
            self.selecting = false;
            return;
        }
        if let Some(s) = self.active() {
            if let Some(sel) = s.shared.screen().term.selection.as_mut() {
                sel.update(point, side);
            }
        }
        cx.notify();
    }

    fn mouse_up(&mut self, e: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.mouse_mode(&e.modifiers) {
            if let Some((col, row, ..)) = self.cell_at(e.position) {
                let button = match e.button {
                    MouseButton::Left => 0,
                    MouseButton::Middle => 1,
                    MouseButton::Right => 2,
                    _ => return,
                };
                self.report_mouse(button, false, col, row, &e.modifiers, cx);
            }
            return;
        }
        if self.selecting {
            self.selecting = false;
            if let Some(s) = self.active() {
                let mut screen = s.shared.screen();
                if screen.term.selection.as_ref().is_some_and(|sel| sel.is_empty()) {
                    screen.term.selection = None;
                }
            }
            cx.notify();
        }
    }

    fn scroll(&mut self, e: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(g) = self.geometry else { return };
        let mode = self.mode();
        let mouse = self.mouse_mode(&e.modifiers);
        let cell = self.cell_at(e.position);
        let Some(s) = self.active_mut() else { return };
        let dy = f32::from(e.delta.pixel_delta(g.cell.height).y) + s.scroll_rest;
        let lines = (dy / f32::from(g.cell.height)).trunc();
        s.scroll_rest = dy - lines * f32::from(g.cell.height);
        let lines = lines as i32;
        if lines == 0 {
            return;
        }
        cx.stop_propagation();
        if mouse {
            if let Some((col, row, ..)) = cell {
                for _ in 0..lines.unsigned_abs().min(20) {
                    self.report_mouse(if lines > 0 { 64 } else { 65 }, true, col, row, &e.modifiers, cx);
                }
            }
        } else if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) && !e.modifiers.shift {
            // Full-screen programs without mouse support (less, man) get arrows.
            let key: &[u8] = match (lines > 0, mode.contains(TermMode::APP_CURSOR)) {
                (true, true) => b"\x1bOA",
                (true, false) => b"\x1b[A",
                (false, true) => b"\x1bOB",
                (false, false) => b"\x1b[B",
            };
            let bytes = key.repeat(lines.unsigned_abs().min(50) as usize);
            s.write(&bytes, cx);
        } else {
            s.shared.screen().term.scroll_display(Scroll::Delta(lines));
            cx.notify();
        }
    }

    fn context_menu(&self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let has_sel = self.active().is_some_and(|s| s.shared.screen().term.selection.as_ref().is_some_and(|sel| !sel.is_empty()));
        let me = cx.entity();
        let me2 = me.clone();
        let mac = cfg!(target_os = "macos");
        state::open_menu(
            cx,
            vec![
                MenuItem::new("Copy", move |w, cx| me.update(cx, |p, cx| p.copy(&TermCopy, w, cx)))
                    .icon(Icon::Copy)
                    .shortcut(Some(if mac { "⌘C" } else { "Ctrl+Shift+C" }))
                    .enabled(has_sel),
                MenuItem::new("Paste", move |w, cx| me2.update(cx, |p, cx| p.paste(&TermPaste, w, cx)))
                    .icon(Icon::Paste)
                    .shortcut(Some(if mac { "⌘V" } else { "Ctrl+Shift+V" })),
            ],
            position,
        );
    }

    // ---- header actions ----

    /// "Go to current folder": cd the shell to the folder shown in the file pane.
    fn cd_here(&mut self, cx: &mut Context<Self>) {
        let dir = {
            let w = ws(cx).read(cx);
            let src = w.active_tab(cx).source(cx);
            let local = src.info.as_ref().is_some_and(|i| i.local);
            (local && src.is_folder()).then(|| src.dir_uri())
        };
        let Some(dir) = dir else { return };
        if self.active().is_none_or(|s| !s.local) {
            return;
        }
        let path = crate::format::uri_to_path(&dir);
        let cmd = format!(" cd '{}'\r", path.replace('\'', "'\\''"));
        self.write_user(cmd.as_bytes(), cx);
    }

    /// "Show shell's folder": navigate the file pane to the shell's folder.
    fn follow_shell(&mut self, cx: &mut Context<Self>) {
        let Some(uri) = self.active().and_then(|s| s.cwd_uri(cx)) else { return };
        ws(cx).update(cx, |w, cx| w.navigate_active(&uri, cx));
    }
}

fn header_button(id: &'static str, i: Icon, label: Option<&'static str>, tip: &'static str, cx: &App) -> gpui::Stateful<gpui::Div> {
    let t = *Theme::get(cx);
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(5.))
        .h(px(24.))
        .px(px(if label.is_some() { 8. } else { 6. }))
        .rounded(px(4.))
        .text_color(t.text2)
        .cursor_pointer()
        .hover(|s| s.bg(t.hover).text_color(t.text))
        .active(|s| s.bg(t.pressed))
        .child(icon(i, px(if matches!(i, Icon::Close) { 12. } else { 13. }), t.text2))
        .when_some(label, |d, l| d.child(l))
        .tooltip(crate::ui::tooltip(tip))
}

impl Render for TerminalPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync(window, cx);
        if self.focus_pending {
            self.focus_pending = false;
            window.focus(&self.focus, cx);
        }
        let t = *Theme::get(cx);
        let settings = Settings::get(cx);
        let right = settings.terminal_dock == "right";
        let (height, width) = (settings.terminal_height, settings.terminal_width);
        let (title, status) = match self.active() {
            Some(s) => (s.started_in.clone(), s.status.clone()),
            None => (String::new(), None),
        };

        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .h(px(30.))
            .pl(px(12.))
            .pr(px(8.))
            .text_size(px(12.))
            .text_color(t.text2)
            .border_b_1()
            .border_color(t.stroke)
            .child(icon(Icon::Terminal, px(14.), t.text2))
            .child(div().min_w_0().overflow_hidden().text_ellipsis().whitespace_nowrap().child(SharedString::from(format!("Terminal — {title}"))))
            .when_some(status, |d, s| d.child(div().flex_none().text_color(t.text3).whitespace_nowrap().child(s)))
            .child(div().flex_1())
            // Docked right the panel is narrow: the buttons keep their tooltips but drop their labels.
            .child(
                header_button(
                    "term-cd",
                    Icon::Forward,
                    (!right).then_some("Go to current folder"),
                    if right { "Go to current folder: cd to the folder shown in the file pane" } else { "cd to the folder shown above" },
                    cx,
                )
                .on_click(cx.listener(|p, _, _, cx| p.cd_here(cx))),
            )
            .child(
                header_button(
                    "term-follow",
                    Icon::Up,
                    (!right).then_some("Show shell's folder"),
                    if right { "Show shell's folder in the file pane" } else { "Show the shell's folder above" },
                    cx,
                )
                .on_click(cx.listener(|p, _, _, cx| p.follow_shell(cx))),
            )
            .child(
                header_button(
                    "term-dock",
                    if right { Icon::PanelBottom } else { Icon::SidebarRight },
                    None,
                    if right { "Move terminal to the bottom" } else { "Move terminal to the right" },
                    cx,
                )
                .on_click(|_, _, cx| Settings::update(cx, |d| d.terminal_dock = if d.terminal_dock == "right" { "bottom".into() } else { "right".into() })),
            )
            .child(header_button("term-close", Icon::Close, None, "Close terminal", cx).on_click(|_, _, cx| state::update_ui(cx, |u| u.terminal_open = false)));

        let body = div()
            .id("terminal-body")
            .key_context("Terminal")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::paste))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_down(MouseButton::Middle, cx.listener(Self::mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::mouse_down))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_up(MouseButton::Middle, cx.listener(Self::mouse_up))
            .on_mouse_up(MouseButton::Right, cx.listener(Self::mouse_up))
            .on_scroll(cx.listener(Self::scroll))
            .cursor(gpui::CursorStyle::IBeam)
            .flex_1()
            .min_h_0()
            .min_w_0()
            .pt(px(4.))
            .pl(px(10.))
            .font_family(crate::theme::mono_font())
            .child(TermGrid { panel: cx.entity() });

        let grip = div()
            .id("terminal-grip")
            .absolute()
            .when(right, |d| d.top_0().bottom_0().left(px(-3.)).w(px(6.)).cursor_col_resize())
            .when(!right, |d| d.left_0().right_0().top(px(-3.)).h(px(6.)).cursor_row_resize())
            .on_drag(TermResize, |_, _, _, cx| cx.new(|_| Empty))
            .on_drag_move(move |e: &gpui::DragMoveEvent<TermResize>, window, cx| {
                let view = window.viewport_size();
                let (vw, vh) = (f32::from(view.width), f32::from(view.height));
                let pos = e.event.position;
                if right {
                    let w = (vw - f32::from(pos.x)).min(vw * 0.7).max(280.).round();
                    if (Settings::get(cx).terminal_width - w).abs() >= 1. {
                        Settings::update(cx, |d| d.terminal_width = w);
                    }
                } else {
                    // 28: the status bar under the panel.
                    let h = (vh - f32::from(pos.y) - 28.).min(vh * 0.7).max(120.).round();
                    if (Settings::get(cx).terminal_height - h).abs() >= 1. {
                        Settings::update(cx, |d| d.terminal_height = h);
                    }
                }
            });

        div()
            .id("terminal-panel")
            .relative()
            .flex()
            .flex_col()
            .flex_none()
            .bg(t.layer)
            .when(right, |d| d.w(px(width)).h_full().min_w_0().border_l_1().border_color(t.stroke_strong))
            .when(!right, |d| d.h(px(height)).w_full().border_t_1().border_color(t.stroke_strong))
            .child(header)
            .child(body)
            .child(grip)
    }
}

// The shell gets typed text (and input-method commits) through here; keys
// with a meaning of their own (Enter, arrows, Ctrl+…) come via `key_down`.
impl EntityInputHandler for TerminalPanel {
    fn text_for_range(&mut self, _: Range<usize>, _: &mut Option<Range<usize>>, _: &mut Window, _: &mut Context<Self>) -> Option<String> {
        None
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        let n = self.marked.as_ref().map(|m| m.encode_utf16().count()).unwrap_or(0);
        Some(UTF16Selection { range: n..n, reversed: false })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.as_ref().filter(|m| !m.is_empty()).map(|m| 0..m.encode_utf16().count())
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        cx.notify();
    }

    fn replace_text_in_range(&mut self, _: Option<Range<usize>>, text: &str, _: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        if !text.is_empty() {
            self.clear_selection();
            self.write_user(text.as_bytes(), cx);
        }
        cx.notify();
    }

    fn replace_and_mark_text_in_range(&mut self, _: Option<Range<usize>>, text: &str, _: Option<Range<usize>>, _: &mut Window, cx: &mut Context<Self>) {
        self.marked = (!text.is_empty()).then(|| text.to_string());
        cx.notify();
    }

    fn bounds_for_range(&mut self, _: Range<usize>, _: Bounds<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        let g = self.geometry?;
        g.cursor.or(Some(Bounds::new(g.origin, g.cell)))
    }

    fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        None
    }

    fn paste(&mut self, item: ClipboardItem, window: &mut Window, cx: &mut Context<Self>) {
        let _ = window;
        if let Some(text) = item.text() {
            let bytes = keys::paste_bytes(&text, self.mode());
            self.write_user(&bytes, cx);
        }
    }
}
