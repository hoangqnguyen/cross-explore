//! Finder-style gallery: a large picture of the focused item over a
//! filmstrip of everything in the folder. A port of GalleryView.svelte.

use super::file_list::{drop_files, DragPreview, DraggedFiles, FileList};
use crate::format::{format_date, format_size, now_ms, type_label};
use crate::theme::Theme;
use crate::thumbs::{thumb, Fit};
use gpui::{canvas, div, point, prelude::*, px, AnyElement, Context, FontWeight, MouseButton, Window};

/// Filmstrip cell pitch.
const CELL: f32 = 88.;

#[derive(Default)]
struct GalleryState {
    stage: (f32, f32),
    /// The cursor the strip last scrolled to.
    revealed: Option<String>,
}

pub fn render(list: &mut FileList, window: &mut Window, cx: &mut Context<FileList>) -> AnyElement {
    let t = *Theme::get(cx);
    let state = window.use_keyed_state(("gallery", list.pane), cx, |_, _| GalleryState::default());
    let (rows, cursor_row, cursor, ready, strip) = list.with_tab(cx, |tab, _| {
        (tab.visible(cx), tab.cursor_entry(cx), tab.cursor.clone(), tab.source(cx).status == crate::folder::Status::Ready, tab.grid_scroll.clone())
    });
    let n = rows.len();

    // Always have something focused so the big picture isn't empty.
    if cursor_row.is_none() && n > 0 && ready {
        let first = rows[0].key().to_string();
        cx.defer_in(window, move |this, _, cx| this.update_tab(cx, |t, _| t.select_only(Some(first))));
    }
    let current = cursor_row.or_else(|| rows.first().cloned());

    // Filmstrip: keep the cursor centred, draw only the frames near the view.
    let strip_w = f32::from(strip.bounds().size.width).max(1.);
    let track_w = n as f32 * CELL + 16.;
    let measured = strip_w > 1.;
    if measured && cursor.is_some() && state.read(cx).revealed != cursor {
        if let Some(i) = cursor.as_ref().and_then(|k| list.with_tab(cx, |tab, _| tab.index_of(k, cx))) {
            let max = (track_w - strip_w).max(0.);
            let left = (i as f32 * CELL - strip_w / 2. + CELL / 2.).clamp(0., max);
            strip.set_offset(point(px(-left), px(0.)));
        }
        let c = cursor.clone();
        state.update(cx, |s, _| s.revealed = c);
    }
    let scroll_left = -f32::from(strip.offset().x);
    let first = ((scroll_left / CELL).floor() as isize - 4).max(0) as usize;
    let last = (((scroll_left + strip_w) / CELL).ceil() as usize + 4).min(n);
    let viewer = cx.entity_id();
    let mut frames: Vec<AnyElement> = Vec::new();
    for i in first..last {
        let row = rows[i].clone();
        let (bg, _, opacity) = list.row_colors(&row, 0, window, cx);
        let is_cursor = cursor.as_deref() == Some(row.key());
        let e = &row.entry;
        let uri = list.with_tab(cx, |tab, _| tab.uri_of(&row, cx));
        let payload = list.drag_payload(&row);
        let picture = thumb(&e.name, e.is_dir, e.executable, e.modified, &uri, 64., Fit::Cover, 0.78, viewer, window, cx);
        let (r1, r2) = (row.clone(), row.clone());
        let is_dir = e.is_dir;
        frames.push(
            div()
                .id(("frame", i))
                .absolute()
                .top(px(8.))
                .left(px(8. + i as f32 * CELL))
                .size(px(76.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.))
                .bg(bg)
                .opacity(if e.hidden { 0.55 } else { opacity })
                .when(is_cursor, |d| d.border_2().border_color(t.accent))
                .when(bg == gpui::transparent_black(), |d| d.hover(|s| s.bg(t.hover)))
                .on_mouse_down(MouseButton::Right, cx.listener(move |this, ev, w, cx| this.row_mouse_down(&r1, ev, w, cx)))
                .on_click(cx.listener(move |this, ev, w, cx| this.click_row(&r2, ev, w, cx)))
                .on_drag(payload, move |d, _, _, cx| cx.new(|_| DragPreview(d.clone()))).external_drag_payload(|d: &DraggedFiles, _, cx| crate::views::file_list::external_payload(d, cx))
                .when(is_dir, |d| {
                    d.drag_over::<DraggedFiles>(move |s, _, _, _| s.bg(t.accent_soft))
                        .on_drop(move |files: &DraggedFiles, w, cx| drop_files(files, uri.clone(), w, cx))
                })
                .child(picture)
                .into_any_element(),
        );
    }

    // Stage: the focused item as big as the room allows.
    let (sw, sh) = state.read(cx).stage;
    let stage_inner = {
        let side = if sw > 0. { (sw - 48.).min(sh - 28.) } else { 256. };
        let side = side.clamp(48., 1024.);
        match &current {
            Some(row) => {
                let e = &row.entry;
                let uri = list.with_tab(cx, |tab, _| tab.uri_of(row, cx));
                let icon_scale = (128. / side).min(0.78);
                thumb(&e.name, e.is_dir, e.executable, e.modified, &uri, side, Fit::Contain, icon_scale, viewer, window, cx)
            }
            None => div().into_any_element(),
        }
    };
    let s2 = state.clone();
    let probe = canvas(
        move |bounds, _, cx| {
            let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
            let (ow, oh) = s2.read(cx).stage;
            if (ow - w).abs() > 0.5 || (oh - h).abs() > 0.5 {
                let s3 = s2.clone();
                cx.defer(move |cx| {
                    s3.update(cx, |s, cx| {
                        s.stage = (w, h);
                        cx.notify();
                    })
                });
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .size_full();
    let stage = div()
        .relative()
        .flex()
        .flex_1()
        .min_h_0()
        .items_center()
        .justify_center()
        .overflow_hidden()
        .pt(px(20.))
        .px(px(24.))
        .pb(px(8.))
        .child(probe)
        .child(stage_inner);

    let caption = current.as_ref().map(|row| {
        let e = &row.entry;
        let mut meta = type_label(e);
        if !e.is_dir {
            meta.push_str(&format!(" · {}", format_size(e.size)));
        }
        let date = format_date(e.modified, now_ms(), false);
        if !date.is_empty() {
            meta.push_str(&format!(" · {date}"));
        }
        div()
            .flex()
            .flex_col()
            .flex_none()
            .items_center()
            .gap(px(2.))
            .pt(px(4.))
            .px(px(16.))
            .pb(px(10.))
            .text_size(px(12.))
            .text_color(t.text2)
            .child(div().max_w_full().truncate().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).text_color(t.text).child(e.name.clone()))
            .child(div().max_w_full().truncate().child(meta))
    });

    let strip_el = div()
        .id(("gallery-strip", list.pane))
        .flex_none()
        .h(px(96.))
        .w_full()
        .border_t_1()
        .border_color(t.stroke)
        .overflow_x_scroll()
        .track_scroll(&strip)
        .child(div().relative().h_full().w(px(track_w)).children(frames));

    div().flex().flex_col().size_full().child(stage).children(caption).child(strip_el).into_any_element()
}
