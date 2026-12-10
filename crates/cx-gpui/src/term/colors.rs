//! Terminal colors: the 256-color palette (xterm.js's defaults, which the web
//! panel used) with foreground, background and cursor taken from the theme.

use crate::theme::Theme;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::color::Colors;
use alacritty_terminal::vte::ansi::{Color, NamedColor, Rgb};
use gpui::{rgb, Hsla};

/// xterm.js's default 16 ANSI colors (Tango).
const ANSI: [u32; 16] = [
    0x2e3436, 0xcc0000, 0x4e9a06, 0xc4a000, 0x3465a4, 0x75507b, 0x06989a, 0xd3d7cf, // normal
    0x555753, 0xef2929, 0x8ae234, 0xfce94f, 0x729fcf, 0xad7fa8, 0x34e2e2, 0xeeeeec, // bright
];

fn from_rgb(c: Rgb) -> Hsla {
    rgb(((c.r as u32) << 16) | ((c.g as u32) << 8) | c.b as u32).into()
}

/// One of the 256 indexed colors, unless a program redefined it (OSC 4).
pub fn indexed(i: usize, overrides: &Colors) -> Hsla {
    if let Some(c) = overrides[i] {
        return from_rgb(c);
    }
    let v = match i {
        0..=15 => ANSI[i],
        16..=231 => {
            let n = i - 16;
            let level = |x: usize| if x == 0 { 0 } else { 55 + x as u32 * 40 };
            (level(n / 36) << 16) | (level((n / 6) % 6) << 8) | level(n % 6)
        }
        _ => {
            let g = 8 + (i as u32 - 232) * 10;
            (g << 16) | (g << 8) | g
        }
    };
    rgb(v).into()
}

pub fn foreground(overrides: &Colors, t: &Theme) -> Hsla {
    overrides[NamedColor::Foreground].map(from_rgb).unwrap_or(t.text)
}

pub fn background(overrides: &Colors, t: &Theme) -> Hsla {
    overrides[NamedColor::Background].map(from_rgb).unwrap_or(t.layer)
}

/// A cell color. `bold` brightens the eight basic colors, as xterm.js does
/// by default.
pub fn resolve(c: Color, bold: bool, overrides: &Colors, t: &Theme) -> Hsla {
    match c {
        Color::Spec(rgb) => from_rgb(rgb),
        Color::Indexed(i) => {
            let i = i as usize;
            indexed(if bold && i < 8 { i + 8 } else { i }, overrides)
        }
        Color::Named(n) => {
            let i = n as usize;
            match n {
                NamedColor::Foreground | NamedColor::BrightForeground => foreground(overrides, t),
                NamedColor::Background => background(overrides, t),
                NamedColor::Cursor => overrides[NamedColor::Cursor].map(from_rgb).unwrap_or(t.accent),
                NamedColor::DimForeground => dim(foreground(overrides, t)),
                _ if i < 8 => indexed(if bold { i + 8 } else { i }, overrides),
                _ if i < 16 => indexed(i, overrides),
                // Dim black … dim white.
                _ => {
                    let base = (i as isize - NamedColor::DimBlack as isize).clamp(0, 7) as usize;
                    dim(indexed(base, overrides))
                }
            }
        }
    }
}

fn dim(mut c: Hsla) -> Hsla {
    c.a *= 0.5;
    c
}

/// Foreground and background of a cell after inverse / dim / hidden.
pub fn cell_colors(fg: Color, bg: Color, flags: Flags, overrides: &Colors, t: &Theme) -> (Hsla, Hsla, bool) {
    let bold = flags.contains(Flags::BOLD);
    let mut f = resolve(fg, bold, overrides, t);
    let default_bg = matches!(bg, Color::Named(NamedColor::Background));
    let mut b = resolve(bg, false, overrides, t);
    let mut plain_bg = default_bg;
    if flags.contains(Flags::INVERSE) {
        std::mem::swap(&mut f, &mut b);
        f.a = 1.;
        plain_bg = false;
    }
    if flags.contains(Flags::DIM) {
        f = dim(f);
    }
    if flags.contains(Flags::HIDDEN) {
        f = b;
    }
    (f, b, plain_bg)
}
