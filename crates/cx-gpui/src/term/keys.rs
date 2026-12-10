//! Keystrokes → the bytes a terminal sends for them (xterm conventions, as
//! xterm.js produced in the web panel).
//!
//! Plain printable keys return `None`: their text arrives through the input
//! handler instead, so dead keys and input methods (Telex, Pinyin, …) work.

use alacritty_terminal::term::TermMode;
use gpui::Keystroke;

const MAC: bool = cfg!(target_os = "macos");

/// The bytes for `ks`, or `None` when the key isn't the terminal's (Cmd
/// shortcuts) or its text comes through the input handler.
pub fn to_bytes(ks: &Keystroke, mode: TermMode) -> Option<Vec<u8>> {
    let m = &ks.modifiers;
    if m.platform {
        return None;
    }
    let app_cursor = mode.contains(TermMode::APP_CURSOR);
    // xterm's modifier parameter: 1 + shift + 2·alt + 4·ctrl.
    let code = 1 + m.shift as u8 + 2 * m.alt as u8 + 4 * m.control as u8;
    let cursor = |f: char| -> String {
        if code > 1 {
            format!("\x1b[1;{code}{f}")
        } else if app_cursor {
            format!("\x1bO{f}")
        } else {
            format!("\x1b[{f}")
        }
    };
    let tilde = |n: u8| -> String {
        if code > 1 {
            format!("\x1b[{n};{code}~")
        } else {
            format!("\x1b[{n}~")
        }
    };
    let ss3 = |f: char| -> String {
        if code > 1 {
            format!("\x1b[1;{code}{f}")
        } else {
            format!("\x1bO{f}")
        }
    };
    let s: String = match ks.key.as_str() {
        "enter" => (if m.alt && !MAC { "\x1b\r" } else { "\r" }).into(),
        "backspace" => {
            if m.control {
                "\x08".into()
            } else if m.alt {
                "\x1b\x7f".into()
            } else {
                "\x7f".into()
            }
        }
        "tab" => (if m.shift { "\x1b[Z" } else { "\t" }).into(),
        "escape" => "\x1b".into(),
        // Option+←/→ jump words in shells, as in macOS Terminal.
        "left" if MAC && m.alt && !m.control && !m.shift => "\x1bb".into(),
        "right" if MAC && m.alt && !m.control && !m.shift => "\x1bf".into(),
        "up" => cursor('A'),
        "down" => cursor('B'),
        "right" => cursor('C'),
        "left" => cursor('D'),
        "home" => cursor('H'),
        "end" => cursor('F'),
        "insert" => tilde(2),
        "delete" => tilde(3),
        "pageup" => tilde(5),
        "pagedown" => tilde(6),
        "f1" => ss3('P'),
        "f2" => ss3('Q'),
        "f3" => ss3('R'),
        "f4" => ss3('S'),
        "f5" => tilde(15),
        "f6" => tilde(17),
        "f7" => tilde(18),
        "f8" => tilde(19),
        "f9" => tilde(20),
        "f10" => tilde(21),
        "f11" => tilde(23),
        "f12" => tilde(24),
        "space" if m.control => "\0".into(),
        "space" if m.alt && !MAC => "\x1b ".into(),
        key => {
            let mut chars = key.chars();
            let (Some(c), None) = (chars.next(), chars.next()) else {
                return None;
            };
            if m.control {
                let b = ctrl_byte(c)?;
                let mut out = if m.alt { vec![0x1b] } else { vec![] };
                out.push(b);
                return Some(out);
            }
            if m.alt && !MAC {
                // Meta: ESC + the key's text (Option on macOS types its
                // own characters instead, like xterm.js there).
                let text = ks.key_char.clone().unwrap_or_else(|| key.to_string());
                return Some([b"\x1b".as_slice(), text.as_bytes()].concat());
            }
            return None;
        }
    };
    Some(s.into_bytes())
}

/// Ctrl+key → a C0 control byte.
fn ctrl_byte(c: char) -> Option<u8> {
    let c = c.to_ascii_lowercase();
    Some(match c {
        'a'..='z' => c as u8 - b'a' + 1,
        '@' | '2' | ' ' => 0,
        '[' | '3' => 0x1b,
        '\\' | '4' => 0x1c,
        ']' | '5' => 0x1d,
        '^' | '6' => 0x1e,
        '_' | '-' | '7' | '/' => 0x1f,
        '8' | '?' => 0x7f,
        _ => return None,
    })
}

/// Text pasted (or dropped) into the terminal: line breaks become CR, and
/// programs that asked for it get bracketed paste.
pub fn paste_bytes(text: &str, mode: TermMode) -> Vec<u8> {
    let text = text.replace("\r\n", "\r").replace('\n', "\r");
    if mode.contains(TermMode::BRACKETED_PASTE) {
        // A pasted end marker must not end the bracket early.
        let text = text.replace("\x1b[201~", "");
        format!("\x1b[200~{text}\x1b[201~").into_bytes()
    } else {
        text.into_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ks(s: &'static str) -> Keystroke {
        Keystroke::parse(s).unwrap()
    }

    #[test]
    fn control_keys() {
        let m = TermMode::default();
        assert_eq!(to_bytes(&ks("ctrl-c"), m), Some(vec![3]));
        assert_eq!(to_bytes(&ks("enter"), m), Some(b"\r".to_vec()));
        assert_eq!(to_bytes(&ks("up"), m), Some(b"\x1b[A".to_vec()));
        assert_eq!(to_bytes(&ks("up"), TermMode::APP_CURSOR), Some(b"\x1bOA".to_vec()));
        assert_eq!(to_bytes(&ks("shift-up"), m), Some(b"\x1b[1;2A".to_vec()));
        assert_eq!(to_bytes(&ks("f5"), m), Some(b"\x1b[15~".to_vec()));
        assert_eq!(to_bytes(&ks("a"), m), None);
    }

    #[test]
    fn paste() {
        assert_eq!(paste_bytes("a\nb", TermMode::default()), b"a\rb".to_vec());
        assert_eq!(paste_bytes("x", TermMode::BRACKETED_PASTE), b"\x1b[200~x\x1b[201~".to_vec());
    }
}
