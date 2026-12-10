//! Minimal Markdown for previews, a port of markdown.ts: headings, lists
//! (nested, numbered, tasks), fenced code, quotes, rules, tables and
//! paragraphs, with `code`, **bold**, *italic* and [links](https://…) inline.
//! Parsing runs off the UI thread; drawing maps the blocks to elements.

use super::code::{self, CodeLine};
use crate::theme::{mono_font, ui_font, Theme};
use gpui::{div, font, prelude::*, px, AnyElement, App, FontStyle, FontWeight, Hsla, ListAlignment, ListState, SharedString, StyledText, TextRun, UnderlineStyle};
use std::ops::Range;
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Span {
    Code,
    Bold,
    Italic,
    Link,
}

#[derive(Debug, Clone, Default)]
pub struct Inline {
    pub text: String,
    pub spans: Vec<(Range<usize>, Span)>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Align {
    Left,
    Center,
    Right,
}

pub struct ListItem {
    pub level: usize,
    /// "•" or "3."
    pub marker: String,
    pub task: Option<bool>,
    pub text: Inline,
}

pub enum Block {
    Heading(u8, Inline),
    Para(Inline),
    Code(Vec<CodeLine>),
    List(Vec<ListItem>),
    Quote(Inline),
    Rule,
    Table { head: Vec<Inline>, align: Vec<Align>, rows: Vec<Vec<Inline>> },
}

pub struct MdDoc {
    pub blocks: Vec<Block>,
}

impl MdDoc {
    /// Rough memory held, for the preview cache.
    pub fn cost(&self) -> usize {
        let il = |i: &Inline| i.text.len() + i.spans.len() * 24 + 48;
        self.blocks
            .iter()
            .map(|b| match b {
                Block::Heading(_, i) | Block::Para(i) | Block::Quote(i) => il(i),
                Block::Code(lines) => lines.iter().map(|l| l.text.len() + l.toks.len() * 24 + 48).sum(),
                Block::List(items) => items.iter().map(|it| il(&it.text) + 64).sum(),
                Block::Rule => 16,
                Block::Table { head, rows, .. } => head.iter().chain(rows.iter().flatten()).map(il).sum(),
            })
            .sum()
    }
}

/// Find `pat` in `s` at or after byte `from`.
fn find_from(s: &str, from: usize, pat: &str) -> Option<usize> {
    s.get(from..)?.find(pat).map(|k| from + k)
}

/// Inline formatting: `code`, **bold**, *italic*, [text](http…).
pub fn inline(s: &str) -> Inline {
    let mut out = Inline::default();
    let b = s.as_bytes();
    let mut i = 0;
    while i < s.len() {
        let c = b[i];
        if c == b'`' {
            if let Some(e) = find_from(s, i + 1, "`") {
                if e > i + 1 {
                    let st = out.text.len();
                    out.text.push_str(&s[i + 1..e]);
                    out.spans.push((st..out.text.len(), Span::Code));
                    i = e + 1;
                    continue;
                }
            }
        }
        if s[i..].starts_with("**") {
            if let Some(e) = find_from(s, i + 2, "**") {
                let inner = &s[i + 2..e];
                if !inner.is_empty() && !inner.contains('*') {
                    let st = out.text.len();
                    out.text.push_str(inner);
                    out.spans.push((st..out.text.len(), Span::Bold));
                    i = e + 2;
                    continue;
                }
            }
        }
        if c == b'*' && (i == 0 || b[i - 1] != b'*') {
            if let Some(e) = find_from(s, i + 1, "*") {
                let inner = &s[i + 1..e];
                if !inner.is_empty() && !inner.contains('*') {
                    let st = out.text.len();
                    out.text.push_str(inner);
                    out.spans.push((st..out.text.len(), Span::Italic));
                    i = e + 1;
                    continue;
                }
            }
        }
        if c == b'[' {
            if let Some(m) = find_from(s, i + 1, "](") {
                let label = &s[i + 1..m];
                if !label.is_empty() && !label.contains(']') {
                    if let Some(e) = find_from(s, m + 2, ")") {
                        let url = &s[m + 2..e];
                        if (url.starts_with("http:") || url.starts_with("https:")) && !url.contains(char::is_whitespace) {
                            let st = out.text.len();
                            out.text.push_str(label);
                            out.spans.push((st..out.text.len(), Span::Link));
                            i = e + 1;
                            continue;
                        }
                    }
                }
            }
        }
        let l = s[i..].chars().next().map(char::len_utf8).unwrap_or(1);
        out.text.push_str(&s[i..i + l]);
        i += l;
    }
    out
}

fn heading(line: &str) -> Option<(u8, &str)> {
    let n = line.bytes().take_while(|&c| c == b'#').count();
    if (1..=6).contains(&n) {
        let rest = &line[n..];
        if rest.starts_with(|c: char| c.is_whitespace()) && !rest.trim().is_empty() {
            return Some((n as u8, rest.trim()));
        }
    }
    None
}

/// `(indent, marker, text)` of a list item line.
fn list_item(line: &str) -> Option<(usize, String, &str)> {
    let trimmed = line.trim_start();
    let lead = &line[..line.len() - trimmed.len()];
    let indent = lead.chars().map(|c| if c == '\t' { 4 } else { 1 }).sum();
    let b = trimmed.as_bytes();
    let (marker, rest) = if matches!(b.first(), Some(b'-' | b'*' | b'+')) {
        (trimmed[..1].to_string(), &trimmed[1..])
    } else {
        let d = b.iter().take_while(|c| c.is_ascii_digit()).count();
        if d == 0 || !matches!(b.get(d), Some(b'.' | b')')) {
            return None;
        }
        (trimmed[..d + 1].to_string(), &trimmed[d + 1..])
    };
    if !rest.starts_with(|c: char| c == ' ' || c == '\t') {
        return None;
    }
    let text = rest.trim_start();
    if text.is_empty() {
        return None;
    }
    Some((indent, marker, text))
}

fn is_rule(line: &str) -> bool {
    let t = line.trim();
    t.len() >= 3 && (t.chars().all(|c| c == '-') || t.chars().all(|c| c == '*') || t.chars().all(|c| c == '_'))
}

fn is_quote(line: &str) -> bool {
    line.trim_start().starts_with('>')
}

/// A GFM table row's cells: outer pipes dropped, `\|` kept as a literal pipe.
fn cells(row: &str) -> Vec<String> {
    let s = row.trim();
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut chars = s.chars().peekable();
    let mut k = 0;
    while let Some(c) = chars.next() {
        if c == '\\' && chars.peek() == Some(&'|') {
            cur.push('|');
            chars.next();
        } else if c == '|' {
            if k > 0 {
                out.push(cur.trim().to_string());
            }
            cur.clear();
        } else {
            cur.push(c);
        }
        k += 1;
    }
    if !cur.trim().is_empty() || !s.ends_with('|') {
        out.push(cur.trim().to_string());
    }
    out
}

fn is_delim(line: &str) -> bool {
    let c = cells(line);
    !c.is_empty()
        && line.contains('-')
        && c.iter().all(|x| {
            let x = x.trim_matches(':');
            !x.is_empty() && x.chars().all(|c| c == '-')
        })
}

fn is_table(lines: &[&str], i: usize) -> bool {
    i + 1 < lines.len() && lines[i].contains('|') && is_delim(lines[i + 1]) && cells(lines[i]).len() == cells(lines[i + 1]).len()
}

fn starts_block(lines: &[&str], i: usize) -> bool {
    let l = lines[i];
    heading(l).is_some() || l.starts_with("```") || is_quote(l) || list_item(l).is_some() || is_rule(l) || is_table(lines, i)
}

fn indent_of(s: &str) -> usize {
    s.chars().take_while(|c| c.is_whitespace()).map(|c| if c == '\t' { 4 } else { 1 }).sum()
}

pub fn parse(src: &str) -> MdDoc {
    let src = src.replace("\r\n", "\n");
    let lines: Vec<&str> = src.split('\n').collect();
    let mut blocks = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        if let Some(rest) = line.strip_prefix("```") {
            let lang: String = rest.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
            let mut body = Vec::new();
            i += 1;
            while i < lines.len() && !lines[i].starts_with("```") {
                body.push(lines[i]);
                i += 1;
            }
            i += 1;
            let doc = code::build(&body.join("\n"), &lang);
            blocks.push(Block::Code(doc.lines));
            continue;
        }
        if let Some((n, text)) = heading(line) {
            blocks.push(Block::Heading(n, inline(text)));
            i += 1;
            continue;
        }
        if is_table(&lines, i) {
            let head: Vec<Inline> = cells(line).iter().map(|c| inline(c)).collect();
            let align = cells(lines[i + 1])
                .iter()
                .map(|d| match (d.starts_with(':'), d.ends_with(':')) {
                    (true, true) => Align::Center,
                    (false, true) => Align::Right,
                    _ => Align::Left,
                })
                .collect();
            let mut rows = Vec::new();
            i += 2;
            while i < lines.len() && !lines[i].trim().is_empty() && lines[i].contains('|') && !(heading(lines[i]).is_some() || lines[i].starts_with("```") || is_quote(lines[i])) {
                let c = cells(lines[i]);
                rows.push((0..head.len()).map(|k| inline(c.get(k).map(String::as_str).unwrap_or(""))).collect());
                i += 1;
            }
            blocks.push(Block::Table { head, align, rows });
            continue;
        }
        if list_item(line).is_some() {
            struct Raw {
                indent: usize,
                ordered: bool,
                start: u32,
                text: String,
            }
            let mut items: Vec<Raw> = Vec::new();
            while i < lines.len() {
                if let Some((indent, marker, text)) = list_item(lines[i]) {
                    let ordered = marker.starts_with(|c: char| c.is_ascii_digit());
                    if let Some(first) = items.first() {
                        if indent <= first.indent && ordered != first.ordered {
                            break;
                        }
                    }
                    let start = marker.trim_end_matches(['.', ')']).parse().unwrap_or(1);
                    items.push(Raw { indent, ordered, start, text: text.to_string() });
                    i += 1;
                } else if !lines[i].trim().is_empty() && !starts_block(&lines, i) {
                    if let Some(last) = items.last_mut() {
                        last.text.push(' ');
                        last.text.push_str(lines[i].trim());
                    }
                    i += 1;
                } else if lines[i].trim().is_empty() {
                    let mut j = i;
                    while j < lines.len() && lines[j].trim().is_empty() {
                        j += 1;
                    }
                    if j < lines.len() && (list_item(lines[j]).is_some() || (indent_of(lines[j]) >= 2 && !starts_block(&lines, j))) {
                        i = j;
                    } else {
                        break;
                    }
                } else {
                    break;
                }
            }
            // Nesting by indent, with a counter per open list.
            let mut open: Vec<(usize, u32)> = Vec::new();
            let mut out = Vec::new();
            for it in items {
                while open.len() > 1 && it.indent < open.last().unwrap().0 && it.indent <= open[open.len() - 2].0 {
                    open.pop();
                }
                let fresh = open.last().is_none_or(|top| it.indent > top.0);
                if fresh {
                    open.push((it.indent, it.start));
                } else if let Some(top) = open.last_mut() {
                    top.1 += 1;
                }
                let n = open.last().map(|o| o.1).unwrap_or(1);
                let marker = if it.ordered { format!("{n}.") } else { "•".into() };
                let (task, text) = {
                    let t = it.text.as_str();
                    let lower = t.get(..3).map(|p| p.to_ascii_lowercase());
                    match lower.as_deref() {
                        Some("[ ]") => (Some(false), t[3..].trim_start()),
                        Some("[x]") => (Some(true), t[3..].trim_start()),
                        _ => (None, t),
                    }
                };
                out.push(ListItem { level: open.len() - 1, marker, task, text: inline(text) });
            }
            blocks.push(Block::List(out));
            continue;
        }
        if is_quote(line) {
            let mut q = Vec::new();
            while i < lines.len() && is_quote(lines[i]) {
                let t = lines[i].trim_start().trim_start_matches('>');
                q.push(t.strip_prefix(' ').unwrap_or(t).to_string());
                i += 1;
            }
            blocks.push(Block::Quote(inline(&q.join(" "))));
            continue;
        }
        if is_rule(line) {
            blocks.push(Block::Rule);
            i += 1;
            continue;
        }
        if line.trim().is_empty() {
            i += 1;
            continue;
        }
        // Always take this line: it matched no block above.
        let mut para = vec![lines[i]];
        i += 1;
        while i < lines.len() && !lines[i].trim().is_empty() && !starts_block(&lines, i) {
            para.push(lines[i]);
            i += 1;
        }
        blocks.push(Block::Para(inline(&para.join(" "))));
    }
    MdDoc { blocks }
}

// ---- drawing ----

fn runs(il: &Inline, base_weight: FontWeight, color: Hsla, t: &Theme) -> Vec<TextRun> {
    let mk = |len: usize, span: Option<Span>| {
        let mut f = font(if span == Some(Span::Code) { mono_font() } else { ui_font() });
        f.weight = if span == Some(Span::Bold) { FontWeight::BOLD } else { base_weight };
        if span == Some(Span::Italic) {
            f.style = FontStyle::Italic;
        }
        TextRun {
            len,
            font: f,
            color: if span == Some(Span::Link) { t.accent } else { color },
            background_color: (span == Some(Span::Code)).then_some(t.hover),
            underline: (span == Some(Span::Link)).then_some(UnderlineStyle { thickness: px(1.), color: Some(t.accent), wavy: false }),
            strikethrough: None,
        }
    };
    let mut out = Vec::new();
    let mut at = 0;
    for (r, s) in &il.spans {
        if r.start > at {
            out.push(mk(r.start - at, None));
        }
        if r.end > r.start {
            out.push(mk(r.end - r.start, Some(*s)));
        }
        at = r.end;
    }
    if at < il.text.len() || out.is_empty() {
        out.push(mk(il.text.len() - at, None));
    }
    out
}

fn text(il: &Inline, weight: FontWeight, color: Hsla, t: &Theme) -> StyledText {
    if il.text.is_empty() {
        return StyledText::new(" ");
    }
    StyledText::new(SharedString::from(il.text.clone())).with_runs(runs(il, weight, color, t))
}

fn code_block(lines: &[CodeLine], t: &Theme) -> AnyElement {
    div()
        .w_full()
        .p(px(10.))
        .rounded(px(4.))
        .bg(t.hover)
        .font_family(mono_font())
        .text_size(px(12.))
        .line_height(px(18.))
        .overflow_hidden()
        .children(lines.iter().map(|l| {
            let s = if l.text.is_empty() { SharedString::from(" ") } else { l.text.clone() };
            div().whitespace_nowrap().text_color(t.text).child(code::styled(s, &l.toks, t.dark))
        }))
        .into_any_element()
}

/// A list state for `doc`: the view lays out only the blocks in sight (a
/// long file has thousands), and keeps their measured heights across frames.
pub fn list_state(doc: &MdDoc) -> ListState {
    ListState::new(doc.blocks.len(), ListAlignment::Top, px(600.))
}

/// The rendered document in its scrolling box.
pub fn view(doc: Arc<MdDoc>, state: &ListState, cx: &App) -> AnyElement {
    let t = *Theme::get(cx);
    let n = doc.blocks.len();
    let body = gpui::list(state.clone(), move |i, _, _| {
        // Blocks are spaced 8 apart; the box's padding goes on the first and last.
        div()
            .px(px(14.))
            .pt(px(if i == 0 { 12. } else { 0. }))
            .pb(px(if i + 1 == n { 12. } else { 8. }))
            .child(block(&doc.blocks[i], &t))
            .into_any_element()
    })
    .size_full();
    div()
        .size_full()
        .min_h_0()
        .bg(t.layer2)
        .rounded(px(6.))
        .border_1()
        .border_color(t.stroke)
        .overflow_hidden()
        .text_size(px(13.))
        .line_height(gpui::relative(1.6))
        .child(body)
        .into_any_element()
}

fn block(b: &Block, t: &Theme) -> AnyElement {
    let t = *t;
    {
        match b {
            Block::Heading(n, il) => {
                let size = match n {
                    1 => 26.,
                    2 => 19.5,
                    3 => 15.2,
                    4 => 13.,
                    5 => 11.,
                    _ => 9.,
                };
                div()
                    .mt(px(if *n <= 3 { size * 0.3 } else { 0. }))
                    .text_size(px(size))
                    .line_height(gpui::relative(1.25))
                    .child(text(il, FontWeight::BOLD, t.text, &t))
                    .into_any_element()
            }
            Block::Para(il) => div().child(text(il, FontWeight::NORMAL, t.text, &t)).into_any_element(),
            Block::Code(lines) => code_block(lines, &t),
            Block::Quote(il) => div()
                .pl(px(12.))
                .border_l(px(3.))
                .border_color(t.stroke_strong)
                .child(text(il, FontWeight::NORMAL, t.text2, &t))
                .into_any_element(),
            Block::Rule => div().h(px(1.)).w_full().bg(t.stroke_strong).into_any_element(),
            Block::List(items) => div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .children(items.iter().map(|it| {
                    let marker: AnyElement = match it.task {
                        Some(done) => div()
                            .mt(px(4.))
                            .size(px(12.))
                            .rounded(px(3.))
                            .border_1()
                            .border_color(t.stroke_strong)
                            .when(done, |d| d.bg(t.accent).border_color(t.accent))
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(done, |d| d.child(crate::icons::icon(crate::icons::Icon::Check, px(10.), t.accent_text)))
                            .into_any_element(),
                        None => div().text_color(if it.marker == "•" { t.text2 } else { t.text }).child(it.marker.clone()).into_any_element(),
                    };
                    div()
                        .flex()
                        .gap(px(6.))
                        .pl(px(18. * it.level as f32 + 4.))
                        .child(div().flex_none().min_w(px(14.)).flex().justify_end().child(marker))
                        .child(div().flex_1().min_w_0().child(text(&it.text, FontWeight::NORMAL, t.text, &t)))
                }))
                .into_any_element(),
            Block::Table { head, align, rows } => {
                let cell = |il: &Inline, k: usize, th: bool| {
                    let a = align.get(k).copied().unwrap_or(Align::Left);
                    div()
                        .flex_1()
                        .flex_basis(px(0.))
                        .min_w(px(60.))
                        .px(px(10.))
                        .py(px(5.))
                        .border_1()
                        .border_color(t.stroke_strong)
                        .when(th, |d| d.bg(t.hover))
                        .when(a == Align::Center, |d| d.text_center())
                        .when(a == Align::Right, |d| d.text_right())
                        .child(text(il, if th { FontWeight::SEMIBOLD } else { FontWeight::NORMAL }, t.text, &t))
                };
                div()
                    .my(px(4.))
                    .flex()
                    .flex_col()
                    .text_size(px(12.5))
                    .line_height(gpui::relative(1.45))
                    .child(div().flex().children(head.iter().enumerate().map(|(k, h)| cell(h, k, true))))
                    .children(rows.iter().enumerate().map(|(r, row)| {
                        div()
                            .flex()
                            .when(r % 2 == 1, |d| d.bg(t.zebra))
                            .children(row.iter().enumerate().map(|(k, c)| cell(c, k, false)))
                    }))
                    .into_any_element()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inline_spans() {
        let il = inline("a `b` **c** *d* [e](https://x.test)");
        assert_eq!(il.text, "a b c d e");
        let kinds: Vec<Span> = il.spans.iter().map(|s| s.1).collect();
        assert_eq!(kinds, vec![Span::Code, Span::Bold, Span::Italic, Span::Link]);
    }

    #[test]
    fn blocks() {
        let d = parse("# Title\n\nSome *text*\nwrapped.\n\n- one\n  - two\n- three\n\n1. a\n1. b\n\n```rs\nfn x() {}\n```\n\n| A | B |\n|---|:-:|\n| 1 | 2 |\n\n> quote\n\n---\n");
        let kinds: Vec<&str> = d
            .blocks
            .iter()
            .map(|b| match b {
                Block::Heading(..) => "h",
                Block::Para(_) => "p",
                Block::Code(_) => "code",
                Block::List(_) => "list",
                Block::Quote(_) => "quote",
                Block::Rule => "hr",
                Block::Table { .. } => "table",
            })
            .collect();
        assert_eq!(kinds, vec!["h", "p", "list", "list", "code", "table", "quote", "hr"]);
        if let Block::List(items) = &d.blocks[2] {
            assert_eq!(items.iter().map(|i| i.level).collect::<Vec<_>>(), vec![0, 1, 0]);
        }
        if let Block::List(items) = &d.blocks[3] {
            assert_eq!(items[1].marker, "2.");
        }
        if let Block::Para(p) = &d.blocks[1] {
            assert_eq!(p.text, "Some text wrapped.");
        }
    }

    #[test]
    fn hashtag_is_a_paragraph() {
        let d = parse("#tag\n");
        assert!(matches!(d.blocks[0], Block::Para(_)));
    }
}
