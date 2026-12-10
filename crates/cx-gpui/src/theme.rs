//! Design tokens: the same Fluent-inspired palette as the web UI's app.css,
//! light and dark, with the macOS system accent on a Mac.

use gpui::{px, rgb, rgba, App, Global, Hsla, Pixels, Rgba, WindowAppearance};

#[derive(Clone, Copy, Debug)]
pub struct Theme {
    pub dark: bool,
    pub accent: Hsla,
    pub accent_text: Hsla,
    pub accent_soft: Hsla,
    pub live: Hsla,
    pub window: Hsla,
    pub chrome: Hsla,
    pub layer: Hsla,
    pub layer2: Hsla,
    pub sidebar: Hsla,
    pub flyout: Hsla,
    pub text: Hsla,
    pub text2: Hsla,
    pub text3: Hsla,
    pub stroke: Hsla,
    pub stroke_strong: Hsla,
    pub hover: Hsla,
    pub pressed: Hsla,
    pub sel: Hsla,
    pub sel_stroke: Hsla,
    pub fresh: Hsla,
    pub zebra: Hsla,
    pub danger: Hsla,
    pub warning: Hsla,
    pub scrim: Hsla,
    /// File icon page colors (a light page reads on both themes).
    pub file_page: Hsla,
    pub file_fold: Hsla,
    pub file_edge: Hsla,
    pub row_h: Pixels,
    pub compact: bool,
    /// The window is see-through and blurred (macOS): the sidebar and the
    /// toolbar show the desktop softly behind them, the content stays solid.
    pub translucent: bool,
}

impl Global for Theme {}

fn c(v: u32) -> Hsla {
    rgb(v).into()
}
fn ca(v: u32) -> Hsla {
    rgba(v).into()
}

impl Theme {
    pub fn light() -> Theme {
        let mac = cfg!(target_os = "macos");
        let accent = if mac { 0x007affu32 } else { 0x0067c0 };
        Theme {
            dark: false,
            accent: c(accent),
            accent_text: c(0xffffff),
            accent_soft: with_alpha(c(accent), 0.10),
            live: c(0x10a35a),
            window: c(0xeef1f6),
            chrome: c(0xf3f3f3),
            layer: c(0xfbfbfb),
            layer2: c(0xffffff),
            sidebar: c(0xf3f3f3),
            flyout: c(0xfcfcfc),
            text: c(0x1b1b1b),
            text2: c(0x5c5c5c),
            text3: c(0x8e8e8e),
            stroke: ca(0x00000014),
            stroke_strong: ca(0x00000024),
            hover: ca(0x0000000b),
            pressed: ca(0x00000013),
            sel: c(0xd8eaf9),
            sel_stroke: with_alpha(c(accent), 0.22),
            fresh: ca(0x10a35a38),
            zebra: ca(0x00000006),
            danger: c(0xc42b1c),
            warning: c(0x9d5d00),
            scrim: ca(0x0000004d),
            file_page: c(0xffffff),
            file_fold: c(0xeef0f3),
            file_edge: ca(0x00000047),
            row_h: px(30.),
            compact: false,
            translucent: false,
        }
    }

    pub fn dark() -> Theme {
        let mac = cfg!(target_os = "macos");
        let (accent, accent_text) = if mac { (0x0a84ffu32, 0xffffffu32) } else { (0x4cc2ff, 0x00121f) };
        Theme {
            dark: true,
            accent: c(accent),
            accent_text: c(accent_text),
            accent_soft: with_alpha(c(accent), 0.14),
            live: c(0x3ddc84),
            window: c(0x1c1e22),
            chrome: c(0x202020),
            layer: c(0x1d1d1d),
            layer2: c(0x262626),
            sidebar: c(0x202020),
            flyout: c(0x2c2c2c),
            text: c(0xf3f3f3),
            text2: c(0xc5c5c5),
            text3: c(0x8b8b8b),
            stroke: ca(0xffffff13),
            stroke_strong: ca(0xffffff21),
            hover: ca(0xffffff0f),
            pressed: ca(0xffffff17),
            sel: with_alpha(c(accent), 0.17),
            sel_stroke: with_alpha(c(accent), 0.30),
            fresh: ca(0x3ddc8433),
            zebra: ca(0xffffff07),
            danger: c(0xff99a4),
            warning: c(0xfce100),
            scrim: ca(0x00000073),
            file_page: c(0xe9ecf1),
            file_fold: c(0xd5dae1),
            file_edge: ca(0x00000073),
            row_h: px(30.),
            compact: false,
            translucent: false,
        }
    }

    pub fn for_appearance(setting: &str, appearance: WindowAppearance, compact: bool) -> Theme {
        let dark = match setting {
            "light" => false,
            "dark" => true,
            _ => matches!(appearance, WindowAppearance::Dark | WindowAppearance::VibrantDark),
        };
        let mut t = if dark { Theme::dark() } else { Theme::light() };
        t.compact = compact;
        if cfg!(target_os = "macos") {
            t.translucent = true;
            // A tint over the blur, as in Finder; chrome and sidebar sit on it.
            t.window = if dark { ca(0x232326c4) } else { ca(0xebebedc8) };
            t.chrome = ca(0x00000000);
            t.sidebar = ca(0x00000000);
            t.layer = if dark { c(0x1e1e1e) } else { c(0xffffff) };
        }
        t.row_h = if compact { px(24.) } else { px(30.) };
        t
    }

    pub fn get(cx: &App) -> &Theme {
        cx.global::<Theme>()
    }
}

pub fn with_alpha(mut c: Hsla, a: f32) -> Hsla {
    c.a = a;
    c
}

/// Parse "#rrggbb" (file-type colors are kept as web hex strings).
pub fn hex(s: &str) -> Hsla {
    let v = u32::from_str_radix(s.trim_start_matches('#'), 16).unwrap_or(0x888888);
    Rgba::from(rgb(v)).into()
}

pub fn ui_font() -> &'static str {
    if cfg!(target_os = "macos") {
        ".SystemUIFont"
    } else if cfg!(windows) {
        "Segoe UI"
    } else {
        "Cantarell"
    }
}

pub fn mono_font() -> &'static str {
    if cfg!(target_os = "macos") {
        "Menlo"
    } else if cfg!(windows) {
        "Cascadia Mono"
    } else {
        "DejaVu Sans Mono"
    }
}
