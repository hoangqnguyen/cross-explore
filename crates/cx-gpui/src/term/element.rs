//! The terminal grid: a custom element that sizes the PTY to its bounds and
//! paints the visible screen (cell backgrounds, text in runs with ANSI
//! colors and attributes, selection, cursor, IME preedit).

use super::colors;
use super::session::GridSize;
use crate::theme::{mono_font, Theme};
use crate::views::terminal::{Geometry, TerminalPanel};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::vte::ansi::CursorShape;
use gpui::{
    fill, outline, point, px, relative, size, App, BorderStyle, Bounds, ContentMask, Element, ElementId, ElementInputHandler, Entity, FontStyle, FontWeight,
    GlobalElementId, Hsla, LayoutId, PaintQuad, Pixels, ShapedLine, SharedString, StrikethroughStyle, Style, TextAlign, TextRun, UnderlineStyle,
    Window,
};

/// The web panel's xterm used 12.5 px.
pub const FONT_SIZE: f32 = 12.5;
const LINE_HEIGHT: f32 = 1.2;

/// Cell size for the terminal font.
pub fn cell_size(window: &mut Window) -> gpui::Size<Pixels> {
    let font_size = px(FONT_SIZE);
    let ts = window.text_system();
    let id = ts.resolve_font(&gpui::font(mono_font()));
    let w = ts.advance(id, font_size, 'm').map(|s| s.width).unwrap_or(font_size * 0.6);
    let w = if w > px(0.) { w } else { font_size * 0.6 };
    size(w, (font_size * LINE_HEIGHT).round())
}

pub struct TermGrid {
    pub panel: Entity<TerminalPanel>,
}

pub struct Painted {
    under: Vec<PaintQuad>,
    lines: Vec<(gpui::Point<Pixels>, ShapedLine)>,
    over: Vec<PaintQuad>,
    /// Input-method preedit: backdrop and text, painted last.
    ime: Option<(PaintQuad, gpui::Point<Pixels>, ShapedLine)>,
    line_height: Pixels,
}

#[derive(Clone, PartialEq)]
struct Style0 {
    color: Hsla,
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
}

/// A run of adjacent cells shaped together (forced to the cell width).
struct Segment {
    row: usize,
    col: usize,
    cells: usize,
    /// A double-width character: always alone in its segment.
    wide: bool,
    text: String,
    runs: Vec<(usize, Style0)>,
}

impl Element for TermGrid {
    type RequestLayoutState = ();
    type PrepaintState = Painted;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&gpui::InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Painted {
        let t = *Theme::get(cx);
        let cell = cell_size(window);
        let (cw, ch) = (cell.width, cell.height);
        let cols = ((bounds.size.width / cw).floor() as i64).clamp(2, 1000) as u16;
        let rows = ((bounds.size.height / ch).floor() as i64).clamp(1, 500) as u16;
        let grid = GridSize { cols, rows };
        let origin = bounds.origin;
        let focus = self.panel.read(cx).focus.clone();
        let focused = focus.is_focused(window);
        let (shared, marked) = self.panel.update(cx, |p, cx| (p.fit(grid, cx), p.marked.clone()));
        let mut out = Painted { under: vec![], lines: vec![], over: vec![], ime: None, line_height: ch };
        let Some(shared) = shared else {
            self.panel.update(cx, |p, _| p.geometry = Some(Geometry { origin, cell, size: grid, cursor: None }));
            return out;
        };

        let font = gpui::font(mono_font());
        let mut segments: Vec<Segment> = vec![];
        let mut cursor_bounds = None;
        {
            let screen = shared.screen();
            let term = &screen.term;
            let content = term.renderable_content();
            let overrides = content.colors;
            let default_bg = colors::background(overrides, &t);
            let offset = content.display_offset as i32;
            let selection = content.selection;
            let cursor = content.cursor;
            let cursor_row = cursor.point.line.0 + offset;
            let cursor_color = colors::resolve(alacritty_terminal::vte::ansi::Color::Named(alacritty_terminal::vte::ansi::NamedColor::Cursor), false, overrides, &t);
            let show_cursor = cursor.shape != CursorShape::Hidden && cursor_row >= 0 && (cursor_row as u16) < rows;

            // Background quads, merged along each row.
            let mut bg_run: Option<(usize, usize, usize, Hsla)> = None; // row, col, cells, color
            let flush_bg = |run: &mut Option<(usize, usize, usize, Hsla)>, under: &mut Vec<PaintQuad>| {
                if let Some((row, col, n, color)) = run.take() {
                    under.push(fill(Bounds::new(point(origin.x + cw * col as f32, origin.y + ch * row as f32), size(cw * n as f32, ch)), color));
                }
            };

            for indexed in content.display_iter {
                let row = indexed.point.line.0 + offset;
                if row < 0 || row as u16 >= rows {
                    continue;
                }
                let (row, col) = (row as usize, indexed.point.column.0);
                if col >= cols as usize {
                    continue;
                }
                let c = &indexed.cell;
                if c.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                    continue;
                }
                let width = if c.flags.contains(Flags::WIDE_CHAR) { 2 } else { 1 };
                let (mut fg, mut bg, mut plain_bg) = colors::cell_colors(c.fg, c.bg, c.flags, overrides, &t);
                if selection.is_some_and(|s| s.contains(indexed.point)) {
                    bg = blend(default_bg, t.sel);
                    plain_bg = false;
                }
                let is_cursor = show_cursor && row as i32 == cursor_row && col == cursor.point.column.0;
                if is_cursor {
                    let b = Bounds::new(point(origin.x + cw * col as f32, origin.y + ch * row as f32), size(cw * width as f32, ch));
                    cursor_bounds = Some(b);
                    match (focused, cursor.shape) {
                        (true, CursorShape::Block) => {
                            bg = cursor_color;
                            fg = default_bg;
                            plain_bg = false;
                        }
                        (true, CursorShape::Beam) => out.over.push(fill(Bounds::new(b.origin, size(px(2.), ch)), cursor_color)),
                        (true, CursorShape::Underline) => out.over.push(fill(Bounds::new(point(b.origin.x, b.bottom() - px(2.)), size(b.size.width, px(2.))), cursor_color)),
                        _ => out.over.push(outline(b, cursor_color, BorderStyle::Solid)),
                    }
                }

                // Background.
                if plain_bg {
                    flush_bg(&mut bg_run, &mut out.under);
                } else {
                    match &mut bg_run {
                        Some((r, c0, n, color)) if *r == row && *c0 + *n == col && *color == bg => *n += width,
                        _ => {
                            flush_bg(&mut bg_run, &mut out.under);
                            bg_run = Some((row, col, width, bg));
                        }
                    }
                }

                // Text.
                let style = Style0 {
                    color: fg,
                    bold: c.flags.contains(Flags::BOLD),
                    italic: c.flags.contains(Flags::ITALIC),
                    underline: c.flags.intersects(Flags::ALL_UNDERLINES),
                    strike: c.flags.contains(Flags::STRIKEOUT),
                };
                let blank = (c.c == ' ' || c.c == '\t' || c.c == '\0') && !style.underline && !style.strike;
                if blank || c.flags.contains(Flags::HIDDEN) {
                    continue;
                }
                let mut text = String::new();
                text.push(if c.c == '\t' || c.c == '\0' { ' ' } else { c.c });
                if let Some(zw) = c.zerowidth() {
                    text.extend(zw.iter());
                }
                let joins = width == 1 && segments.last().is_some_and(|s| !s.wide && s.row == row && s.col + s.cells == col);
                if joins {
                    let seg = segments.last_mut().unwrap();
                    seg.text.push_str(&text);
                    seg.cells += 1;
                    match seg.runs.last_mut() {
                        Some((len, s)) if *s == style => *len += text.len(),
                        _ => seg.runs.push((text.len(), style)),
                    }
                } else {
                    // Wide characters stand alone so the next cell's x stays exact.
                    segments.push(Segment { row, col, cells: width, wide: width == 2, runs: vec![(text.len(), style)], text });
                }
            }
            flush_bg(&mut bg_run, &mut out.under);
        }

        let font_size = px(FONT_SIZE);
        for seg in segments {
            let runs: Vec<TextRun> = seg
                .runs
                .iter()
                .map(|(len, s)| {
                    let mut f = font.clone();
                    if s.bold {
                        f.weight = FontWeight::BOLD;
                    }
                    if s.italic {
                        f.style = FontStyle::Italic;
                    }
                    TextRun {
                        len: *len,
                        font: f,
                        color: s.color,
                        background_color: None,
                        underline: s.underline.then(|| UnderlineStyle { thickness: px(1.), color: Some(s.color), wavy: false }),
                        strikethrough: s.strike.then(|| StrikethroughStyle { thickness: px(1.), color: Some(s.color) }),
                    }
                })
                .collect();
            let line = window.text_system().shape_line(SharedString::from(seg.text), font_size, &runs, Some(cw));
            out.lines.push((point(origin.x + cw * seg.col as f32, origin.y + ch * seg.row as f32), line));
        }

        // Text being composed in an input method, drawn over the cursor.
        if let (Some(text), Some(b)) = (marked.filter(|m| !m.is_empty()), cursor_bounds) {
            let run = TextRun {
                len: text.len(),
                font: font.clone(),
                color: t.text,
                background_color: None,
                underline: Some(UnderlineStyle { thickness: px(1.), color: Some(t.text), wavy: false }),
                strikethrough: None,
            };
            let line = window.text_system().shape_line(SharedString::from(text), font_size, &[run], None);
            out.ime = Some((fill(Bounds::new(b.origin, size(line.width.max(cw), ch)), t.layer), b.origin, line));
        }

        self.panel.update(cx, |p, _| p.geometry = Some(Geometry { origin, cell, size: grid, cursor: cursor_bounds }));
        out
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        painted: &mut Painted,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus = self.panel.read(cx).focus.clone();
        window.handle_input(&focus, ElementInputHandler::new(bounds, self.panel.clone()), cx);
        let line_height = painted.line_height;
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            for q in painted.under.drain(..) {
                window.paint_quad(q);
            }
            for (origin, line) in painted.lines.drain(..) {
                let _ = line.paint(origin, line_height, TextAlign::Left, None, window, cx);
            }
            for q in painted.over.drain(..) {
                window.paint_quad(q);
            }
            if let Some((backdrop, origin, line)) = painted.ime.take() {
                window.paint_quad(backdrop);
                let _ = line.paint(origin, line_height, TextAlign::Left, None, window, cx);
            }
        });
    }
}

/// `top` (possibly translucent) over `base`, as one opaque color.
fn blend(base: Hsla, top: Hsla) -> Hsla {
    let a = top.a;
    let b = gpui::Rgba::from(base);
    let t = gpui::Rgba::from(top);
    gpui::Rgba { r: b.r * (1. - a) + t.r * a, g: b.g * (1. - a) + t.g * a, b: b.b * (1. - a) + t.b * a, a: 1. }.into()
}
