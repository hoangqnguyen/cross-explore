//! The icons view: a virtualized grid of tiles with thumbnails, a port of
//! IconsView.svelte. Rows of tiles are drawn only around the viewport, like
//! the Details view; selection, clicks, drag and drop, inline rename and
//! menus go through `FileList` so they behave the same everywhere.

use super::file_list::{drop_files, DragPreview, DraggedFiles, FileList, RowCtx};
use crate::folder::ItemRef;
use crate::settings::Settings;
use crate::theme::{with_alpha, Theme};
use crate::thumbs::{thumb, Fit};
use gpui::{canvas, div, prelude::*, px, uniform_list, AnyElement, Context, DispatchPhase, MouseButton, ScrollDelta, ScrollEvent, ScrollStrategy, Window};

/// What the grid measured on the last frame.
#[derive(Default)]
struct Measure {
    width: f32,
    height: f32,
    /// Ctrl/⌘-scroll not yet turned into a zoom step (trackpads send many small deltas).
    zoom_acc: f32,
}

/// Tile geometry for an icon size: (cell width, cell height), gaps included.
fn cell(icon: f32) -> (f32, f32) {
    // Icon + gap + two 16px lines of name + padding, with a little air.
    (icon + 36., icon + 62.)
}

pub fn render(list: &mut FileList, window: &mut Window, cx: &mut Context<FileList>) -> AnyElement {
    let icon = Settings::get(cx).icon_size.clamp(48., 256.);
    let (cell_w, cell_h) = cell(icon);
    let measure = window.use_keyed_state(("icons-measure", list.pane), cx, |_, _| Measure::default());
    let (rows, scroll) = list.with_tab(cx, |tab, _| (tab.visible(cx), tab.list_scroll.clone()));
    let (mut width, mut height) = {
        let m = measure.read(cx);
        (m.width, m.height)
    };
    if width <= 0. {
        let b = scroll.0.borrow().base_handle.bounds();
        width = f32::from(b.size.width).max(cell_w + 24.);
        height = f32::from(b.size.height);
    }
    let cols = (((width - 24.) / cell_w).floor() as usize).max(1);
    let n = rows.len();
    let row_count = n.div_ceil(cols);
    list.grid_cols = cols;
    list.grid_page = cols * ((height / cell_h).floor() as usize).max(1);

    // Keep the cursor's row in view after keyboard moves.
    let reveal = list.with_tab(cx, |tab, _| tab.reveal_cursor.replace(false).then(|| tab.cursor.as_ref().and_then(|k| tab.index_of(k, cx))).flatten());
    if let Some(i) = reveal {
        scroll.scroll_to_item(i / cols, ScrollStrategy::Nearest);
    }

    let grid = uniform_list(
        "icons",
        row_count,
        cx.processor(move |this: &mut FileList, range: std::ops::Range<usize>, window, cx| {
            let (rows, dir) = this.with_tab(cx, |tab, _| (tab.visible(cx), tab.dir_uri(cx)));
            if crate::perf::enabled() && !range.is_empty() {
                let uri = this.with_tab(cx, |tab, _| tab.source(cx).uri.clone());
                crate::perf::rows_shown(&uri, rows.len());
            }
            let ctx = this.row_ctx(window, cx);
            range
                .map(|r| {
                    let start = r * cols;
                    let end = (start + cols).min(rows.len());
                    let tiles: Vec<AnyElement> =
                        (start..end).filter_map(|i| rows.get(i).cloned().map(|row| tile(this, &ctx, &dir, i, row, icon, window, cx))).collect();
                    div().flex().h(px(cell_h)).pt(px(8.)).pl(px(12.)).gap(px(8.)).children(tiles).into_any_element()
                })
                .collect()
        }),
    )
    .track_scroll(&scroll)
    .flex_1()
    .pb(px(12.));

    let handle = scroll.0.borrow().base_handle.clone();
    let m2 = measure.clone();
    // Measures the grid's box (columns follow its width) and turns
    // Ctrl/⌘ + wheel into zoom, like Explorer and Finder.
    let probe = canvas(
        move |bounds, _, cx| {
            let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
            let m = m2.read(cx);
            if (m.width - w).abs() > 0.5 || (m.height - h).abs() > 0.5 {
                let m3 = m2.clone();
                cx.defer(move |cx| {
                    m3.update(cx, |m, cx| {
                        m.width = w;
                        m.height = h;
                        cx.notify();
                    })
                });
            }
            bounds
        },
        move |_, bounds, window, _| {
            let measure = measure.clone();
            window.on_mouse_event(move |e: &ScrollEvent, phase, _, cx| {
                let zoom = if cfg!(target_os = "macos") { e.modifiers.platform || e.modifiers.control } else { e.modifiers.control };
                if phase != DispatchPhase::Capture || !zoom || !bounds.contains(&e.position) {
                    return;
                }
                cx.stop_propagation();
                let dy = match e.delta {
                    ScrollDelta::Lines(d) => d.y * 40.,
                    ScrollDelta::Pixels(d) => f32::from(d.y),
                };
                let steps = measure.update(cx, |m, _| {
                    m.zoom_acc += dy;
                    let s = (m.zoom_acc / 40.).trunc();
                    m.zoom_acc -= s * 40.;
                    s as i32
                });
                if steps != 0 {
                    Settings::update(cx, |d| {
                        let mut size = d.icon_size;
                        for _ in 0..steps.abs() {
                            size *= if steps > 0 { 1.1 } else { 0.9 };
                        }
                        d.icon_size = size.round().clamp(48., 256.);
                    });
                }
            });
        },
    )
    .absolute()
    .size_full();

    div()
        .relative()
        .flex()
        .flex_col()
        .size_full()
        .child(probe)
        .child(grid)
        .child(crate::ui::scrollbar::vertical(("icons-sb", list.pane), &handle, px(0.), window, cx))
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn tile(list: &mut FileList, ctx: &RowCtx, dir: &str, i: usize, row: ItemRef, icon: f32, window: &mut Window, cx: &mut Context<FileList>) -> AnyElement {
    let t = *Theme::get(cx);
    let (cell_w, cell_h) = cell(icon);
    let (bg, border, opacity) = list.row_colors_in(ctx, &row, 0, cx);
    let e = &row.entry;
    let uri = row.uri.clone().unwrap_or_else(|| crate::format::child_uri(dir, &e.name));
    let rename = list.rename_input(row.key());
    let payload = list.drag_payload(&row);
    let viewer = cx.entity_id();
    let picture = thumb(&e.name, e.is_dir, e.executable, e.modified, &uri, icon, Fit::Contain, 0.78, viewer, window, cx);
    let (r1, r2) = (row.clone(), row.clone());
    let is_dir = e.is_dir;
    let drop_uri = uri.clone();
    let renaming = rename.is_some();
    let selected = bg != gpui::transparent_black() && bg != t.fresh && bg != t.zebra;
    let focused = bg == t.sel;
    // Finder-style: a soft backdrop behind the picture and a pill on the name,
    // rather than a box around the whole tile.
    let picture = div()
        .flex()
        .items_center()
        .justify_center()
        .p(px(5.))
        .rounded(px(8.))
        .when(selected, |d| d.bg(with_alpha(t.text, 0.10)))
        .when(border.is_some() && !selected, |d| d.border_1().border_color(border.unwrap()))
        .child(picture);
    div()
        .id(("tile", i))
        .flex()
        .flex_col()
        .flex_none()
        .items_center()
        .gap(px(6.))
        .w(px(cell_w - 8.))
        .h(px(cell_h - 8.))
        .pt(px(8.))
        .px(px(4.))
        .pb(px(4.))
        .rounded(px(8.))
        .when(!selected && bg != gpui::transparent_black(), |d| d.bg(bg))
        .opacity(if e.hidden { 0.55 } else { opacity })
        .text_color(t.text)
        .when(!selected, |d| d.hover(|s| s.bg(with_alpha(t.text, 0.04))))
        .on_mouse_down(MouseButton::Right, cx.listener(move |this, ev, w, cx| this.row_mouse_down(&r1, ev, w, cx)))
        .on_click(cx.listener(move |this, ev, w, cx| this.click_row(&r2, ev, w, cx)))
        .when(!renaming, |d| d.on_drag(payload, move |d, _, _, cx| cx.new(|_| DragPreview(d.clone()))).external_drag_payload(|d: &DraggedFiles, _, cx| crate::views::file_list::external_payload(d, cx)))
        .when(is_dir, |d| {
            d.drag_over::<DraggedFiles>(move |s, _, _, _| s.bg(t.accent_soft).border_color(t.accent))
                .on_drop(move |files: &DraggedFiles, w, cx| drop_files(files, drop_uri.clone(), w, cx))
        })
        .child(picture)
        .map(|d| match rename {
            Some(input) => d.child(
                div()
                    .w_full()
                    .px(px(4.))
                    .py(px(1.))
                    .rounded(px(4.))
                    .bg(t.layer2)
                    .border_1()
                    .border_color(t.stroke_strong)
                    .border_b_2()
                    .border_color(t.accent)
                    .text_size(px(12.))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(input),
            ),
            None => d.child(
                div().w_full().flex().justify_center().child(
                    div()
                        .max_w_full()
                        .flex_none()
                        .px(px(5.))
                        .rounded(px(5.))
                        .text_center()
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .line_clamp(2)
                        .overflow_hidden()
                        .when(selected, |d| d.bg(if focused { t.accent } else { with_alpha(t.text, 0.16) }))
                        .text_color(if selected && focused { t.accent_text } else { t.text })
                        .child(e.name.clone()),
                ),
            ),
        })
        .into_any_element()
}
