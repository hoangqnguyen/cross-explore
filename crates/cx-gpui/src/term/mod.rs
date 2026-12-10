//! The embedded terminal's engine side in the UI: sessions (a PTY from the
//! engine's `cx_term::Terminals` plus an `alacritty_terminal` screen), key
//! encoding, colors, and the grid element. The panel itself is
//! `views::terminal`.

pub mod colors;
pub mod element;
pub mod keys;
pub mod session;

use gpui::{actions, App, KeyBinding};

actions!(terminal, [TermCopy, TermPaste]);

/// The panel's own shortcuts. Everything else typed into a focused
/// terminal goes to the shell (the "Terminal" key context switches the
/// workspace's shortcuts off, except Cmd ones on macOS).
pub fn bind_keys(cx: &mut App) {
    let ctx = Some("Terminal");
    if cfg!(target_os = "macos") {
        cx.bind_keys([KeyBinding::new("cmd-c", TermCopy, ctx), KeyBinding::new("cmd-v", TermPaste, ctx)]);
    } else {
        cx.bind_keys([
            KeyBinding::new("ctrl-shift-c", TermCopy, ctx),
            KeyBinding::new("ctrl-shift-v", TermPaste, ctx),
            KeyBinding::new("shift-insert", TermPaste, ctx),
        ]);
    }
}
