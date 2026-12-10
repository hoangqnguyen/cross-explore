//! Highlighted code with line numbers: a port of highlight.ts (a tiny
//! highlighter for comments, strings, numbers and keywords of common
//! languages) and CodeView.svelte (the gutter and scrolling).

use crate::theme::{hex, Theme};
use gpui::{div, prelude::*, px, AnyElement, App, FontWeight, HighlightStyle, Hsla, ListHorizontalSizingBehavior, SharedString, StyledText, UniformListScrollHandle};
use std::collections::HashSet;
use std::ops::Range;
use std::sync::{Arc, LazyLock};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tok {
    Comment,
    Str,
    Num,
    Key,
    Type,
}

pub struct CodeLine {
    pub text: SharedString,
    pub toks: Vec<(Range<usize>, Tok)>,
}

/// A file split into highlighted lines, ready to draw.
pub struct CodeDoc {
    pub lines: Vec<CodeLine>,
    /// Index of the longest line (sets the scroll width).
    pub longest: usize,
}

static KEYWORDS: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
    concat!(
        "as async await break case catch class const continue crate def default defer del do else elif enum export extends extern false fi fn for from func function go if impl import in interface is lambda let loop match mod module mut new nil none not null or package pass private protected pub public raise return self static struct super switch then this throw trait true try type typeof union unsafe use var void where while with yield ",
        "int long float double char bool boolean string str u8 u16 u32 u64 i8 i16 i32 i64 usize isize f32 f64 echo local export source"
    )
    .split(' ')
    .collect()
});

const HASH_COMMENTS: &[&str] = &["py", "sh", "bash", "zsh", "rb", "yaml", "yml", "toml", "conf", "ini", "r", "pl", "ps1", "dockerfile", "makefile", "env", "python", "ruby", "shell"];
const DASH_COMMENTS: &[&str] = &["sql", "lua", "hs"];

/// Languages shown as plain text.
pub fn is_plain(lang: &str) -> bool {
    matches!(lang, "" | "txt" | "text" | "log" | "csv" | "tsv")
}

fn is_word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// Byte length of the char starting at `i`.
fn char_len(s: &str, i: usize) -> usize {
    s[i..].chars().next().map(char::len_utf8).unwrap_or(1)
}

/// Token ranges over all of `code` for language `lang` (an extension or a name).
pub fn highlight(code: &str, lang: &str) -> Vec<(Range<usize>, Tok)> {
    let l = lang.to_lowercase();
    if is_plain(&l) {
        return vec![];
    }
    let hash = HASH_COMMENTS.contains(&l.as_str());
    let dash = DASH_COMMENTS.contains(&l.as_str());
    let b = code.as_bytes();
    let n = b.len();
    let mut out = Vec::new();
    let mut i = 0;
    let eol = |from: usize| code[from..].find('\n').map(|k| from + k).unwrap_or(n);
    while i < n {
        let c = b[i];
        // Comments.
        if c == b'/' && i + 1 < n && b[i + 1] == b'/' && !hash {
            let e = eol(i);
            out.push((i..e, Tok::Comment));
            i = e;
            continue;
        }
        if c == b'#' && hash && !(i + 1 < n && matches!(b[i + 1], b'{' | b'[')) {
            let e = eol(i);
            out.push((i..e, Tok::Comment));
            i = e;
            continue;
        }
        if c == b'-' && dash && i + 1 < n && b[i + 1] == b'-' {
            let e = eol(i);
            out.push((i..e, Tok::Comment));
            i = e;
            continue;
        }
        if c == b'/' && i + 1 < n && b[i + 1] == b'*' {
            let e = code[i + 2..].find("*/").map(|k| i + 2 + k + 2).unwrap_or(n);
            out.push((i..e, Tok::Comment));
            i = e;
            continue;
        }
        if code[i..].starts_with("<!--") {
            let e = code[i + 4..].find("-->").map(|k| i + 4 + k + 3).unwrap_or(n);
            out.push((i..e, Tok::Comment));
            i = e;
            continue;
        }
        // Strings: '…' and "…" end on their line; `…` may span lines.
        if c == b'"' || c == b'\'' || c == b'`' {
            let mut j = i + 1;
            let mut end = None;
            while j < n {
                let d = b[j];
                if d == b'\\' {
                    j += 2;
                    continue;
                }
                if d == c {
                    end = Some(j + 1);
                    break;
                }
                if d == b'\n' && c != b'`' {
                    break;
                }
                j += 1;
            }
            if let Some(e) = end {
                let e = e.min(n);
                out.push((i..e, Tok::Str));
                i = e;
                continue;
            }
            i += 1;
            continue;
        }
        let at_boundary = i == 0 || !is_word(b[i - 1]);
        // Numbers.
        if c.is_ascii_digit() && at_boundary {
            let mut j = i;
            if c == b'0' && i + 2 < n && (b[i + 1] | 0x20) == b'x' && b[i + 2].is_ascii_hexdigit() {
                j = i + 2;
                while j < n && b[j].is_ascii_hexdigit() {
                    j += 1;
                }
            } else {
                while j < n && b[j].is_ascii_digit() {
                    j += 1;
                }
                if j + 1 < n && b[j] == b'.' && b[j + 1].is_ascii_digit() {
                    j += 1;
                    while j < n && b[j].is_ascii_digit() {
                        j += 1;
                    }
                }
                if j < n && (b[j] | 0x20) == b'e' {
                    let mut k = j + 1;
                    if k < n && (b[k] == b'+' || b[k] == b'-') {
                        k += 1;
                    }
                    if k < n && b[k].is_ascii_digit() {
                        while k < n && b[k].is_ascii_digit() {
                            k += 1;
                        }
                        j = k;
                    }
                }
            }
            if j >= n || !is_word(b[j]) {
                out.push((i..j, Tok::Num));
            }
            i = j;
            while i < n && is_word(b[i]) {
                i += 1;
            }
            continue;
        }
        // Words.
        if (c.is_ascii_alphabetic() || c == b'_') && at_boundary {
            let mut j = i + 1;
            while j < n && is_word(b[j]) {
                j += 1;
            }
            let w = &code[i..j];
            if KEYWORDS.contains(w) {
                out.push((i..j, Tok::Key));
            } else if w.len() >= 2 && b[i].is_ascii_uppercase() && b[i + 1].is_ascii_lowercase() {
                out.push((i..j, Tok::Type));
            }
            i = j;
            continue;
        }
        i += char_len(code, i);
    }
    out
}

/// Longest line kept for display (minified files can be one huge line).
const MAX_LINE: usize = 4000;

/// Split `code` into highlighted lines. Tabs become four spaces.
pub fn build(code: &str, lang: &str) -> CodeDoc {
    let code = code.replace("\r\n", "\n").replace('\t', "    ");
    let toks = highlight(&code, lang);
    let mut lines = Vec::new();
    let mut ti = 0;
    let mut start = 0;
    let mut longest = (0, 0);
    let mut parts: Vec<&str> = code.split('\n').collect();
    // A final newline ends the last line; it doesn't start an empty one.
    if parts.len() > 1 && parts.last() == Some(&"") {
        parts.pop();
    }
    for part in parts {
        let end = start + part.len();
        let mut keep = part.len();
        if keep > MAX_LINE {
            keep = MAX_LINE;
            while !part.is_char_boundary(keep) {
                keep -= 1;
            }
        }
        let shown_end = start + keep;
        while ti < toks.len() && toks[ti].0.end <= start {
            ti += 1;
        }
        let mut lt = Vec::new();
        let mut k = ti;
        while k < toks.len() && toks[k].0.start < shown_end {
            let (r, t) = (&toks[k].0, toks[k].1);
            let s = r.start.max(start) - start;
            let e = r.end.min(shown_end) - start;
            if e > s {
                lt.push((s..e, t));
            }
            k += 1;
        }
        if keep > longest.1 {
            longest = (lines.len(), keep);
        }
        lines.push(CodeLine { text: SharedString::from(part[..keep].to_string()), toks: lt });
        start = end + 1;
    }
    if lines.is_empty() {
        lines.push(CodeLine { text: SharedString::default(), toks: vec![] });
    }
    CodeDoc { lines, longest: longest.0 }
}

pub fn tok_color(tok: Tok, dark: bool) -> Hsla {
    let h = match (tok, dark) {
        (Tok::Comment, _) => "#6a9955",
        (Tok::Str, false) => "#c2410c",
        (Tok::Str, true) => "#f0a577",
        (Tok::Num, false) => "#0e7490",
        (Tok::Num, true) => "#7dd3fc",
        (Tok::Key, false) => "#7c3aed",
        (Tok::Key, true) => "#c4a5ff",
        (Tok::Type, false) => "#0369a1",
        (Tok::Type, true) => "#67c1f5",
    };
    hex(h)
}

pub fn styled(text: SharedString, toks: &[(Range<usize>, Tok)], dark: bool) -> StyledText {
    let hl: Vec<(Range<usize>, HighlightStyle)> = toks
        .iter()
        .map(|(r, t)| {
            let mut s = HighlightStyle { color: Some(tok_color(*t, dark)), ..Default::default() };
            if *t == Tok::Key {
                s.font_weight = Some(FontWeight::MEDIUM);
            }
            (r.clone(), s)
        })
        .collect();
    StyledText::new(text).with_highlights(hl)
}

/// The code view: a scrolling list of numbered lines.
pub fn view(id: impl Into<gpui::ElementId>, doc: Arc<CodeDoc>, scroll: &UniformListScrollHandle, large: bool, cx: &App) -> AnyElement {
    let t = *Theme::get(cx);
    let digits = doc.lines.len().to_string().len();
    let font_size = if large { 13. } else { 11.5 };
    let line_h = (font_size * 1.55_f32).round();
    let gutter = (digits as f32 + 1.2) * font_size * 0.6;
    let count = doc.lines.len();
    let longest = doc.longest;
    let dark = t.dark;
    let d = doc.clone();
    div()
        .relative()
        .size_full()
        .min_h_0()
        .flex()
        .flex_col()
        .bg(t.layer2)
        .rounded(px(6.))
        .border_1()
        .border_color(t.stroke)
        .overflow_hidden()
        .font_family(crate::theme::mono_font())
        .text_size(px(font_size))
        .line_height(px(line_h))
        .child(
            gpui::uniform_list(id, count, move |range, _, _| {
                range
                    .map(|i| {
                        let l = &d.lines[i];
                        let text = if l.text.is_empty() { SharedString::from(" ") } else { l.text.clone() };
                        div()
                            .flex()
                            .flex_none()
                            .whitespace_nowrap()
                            .h(px(line_h))
                            .child(
                                div()
                                    .flex_none()
                                    .w(px(gutter))
                                    .pr(px(font_size * 0.4))
                                    .text_right()
                                    .text_color(t.text3)
                                    .opacity(0.7)
                                    .child(SharedString::from((i + 1).to_string())),
                            )
                            .child(div().flex_none().w(px(16.)))
                            .child(div().flex_none().pr(px(14.)).text_color(t.text).child(styled(text, &l.toks, dark)))
                    })
                    .collect()
            })
            .with_width_from_item(Some(longest))
            .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
            .track_scroll(scroll)
            .flex_1()
            .min_h_0()
            .py(px(10.)),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens() {
        let src = "fn main() {\n    // hi\n    let s = \"x\"; 42\n}\n";
        let d = build(src, "rs");
        assert_eq!(d.lines.len(), 4);
        assert_eq!(d.lines[0].toks[0], (0..2, Tok::Key));
        assert_eq!(d.lines[1].toks[0].1, Tok::Comment);
        let kinds: Vec<Tok> = d.lines[2].toks.iter().map(|t| t.1).collect();
        assert_eq!(kinds, vec![Tok::Key, Tok::Str, Tok::Num]);
    }

    #[test]
    fn block_comment_spans_lines() {
        let d = build("a /* one\ntwo */ b", "c");
        assert_eq!(d.lines[0].toks, vec![(2..8, Tok::Comment)]);
        assert_eq!(d.lines[1].toks, vec![(0..6, Tok::Comment)]);
    }

    #[test]
    fn plain_text_has_no_tokens() {
        assert!(highlight("if x // y", "txt").is_empty());
    }
}
