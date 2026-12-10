//! An overlay scrollbar for any `ScrollHandle`: a thin thumb that widens on
//! hover and can be dragged. Place it as the last child of a `relative()`
//! container that holds the scrolled element.

use crate::theme::{with_alpha, Theme};
use gpui::{canvas, div, prelude::*, px, App, Bounds, ElementId, MouseButton, MouseMoveEvent, MouseUpEvent, Pixels, ScrollHandle, Window};

#[derive(Default)]
struct DragState {
    /// Mouse y and scroll offset when the drag started.
    start: Option<(Pixels, Pixels)>,
    hovered: bool,
}

/// A vertical scrollbar for `handle`. `top` leaves room for a sticky header.
pub fn vertical(id: impl Into<ElementId>, handle: &ScrollHandle, top: Pixels, window: &mut Window, cx: &mut App) -> impl IntoElement {
    let id: ElementId = id.into();
    let t = *Theme::get(cx);
    let state = window.use_keyed_state(id.clone(), cx, |_, _| DragState::default());
    let bounds = handle.bounds();
    let max = handle.max_offset().y;
    let offset = -handle.offset().y;
    let view_h = bounds.size.height - top;
    if max <= px(1.) || view_h <= px(20.) {
        return div().into_any_element();
    }
    let content_h = view_h + max;
    let thumb_h = (view_h * (view_h / content_h)).max(px(28.));
    let track = view_h - thumb_h;
    let thumb_y = top + track * (offset / max).clamp(0., 1.);
    let dragging = state.read(cx).start.is_some();
    let wide = dragging || state.read(cx).hovered;
    let h = handle.clone();
    let h2 = handle.clone();
    let s1 = state.clone();
    let s2 = state.clone();
    let s3 = state.clone();
    div()
        .id(id)
        .absolute()
        .top_0()
        .right_0()
        .bottom_0()
        .w(px(12.))
        .on_hover(move |hov, _, cx| {
            s3.update(cx, |s, cx| {
                s.hovered = *hov;
                cx.notify()
            })
        })
        .child(
            div()
                .absolute()
                .right(px(2.))
                .top(thumb_y)
                .h(thumb_h)
                .w(px(if wide { 8. } else { 5. }))
                .rounded_full()
                .bg(with_alpha(t.text, if wide { 0.45 } else { 0.28 }))
                .on_mouse_down(MouseButton::Left, move |e, _, cx| {
                    cx.stop_propagation();
                    let off = -h.offset().y;
                    s1.update(cx, |s, cx| {
                        s.start = Some((e.position.y, off));
                        cx.notify()
                    });
                }),
        )
        .child(
            canvas(
                |_, _, _| (),
                move |_: Bounds<Pixels>, _, window, _| {
                    if !dragging {
                        return;
                    }
                    let s = s2.clone();
                    let h = h2.clone();
                    window.on_mouse_event(move |e: &MouseMoveEvent, _, window, cx| {
                        let Some((y0, off0)) = s.read(cx).start else { return };
                        let ratio = if track > px(0.) { max / track } else { 0. };
                        let next = (off0 + (e.position.y - y0) * ratio).clamp(px(0.), max);
                        h.set_offset(gpui::point(h.offset().x, -next));
                        window.refresh();
                    });
                    let s = s2.clone();
                    window.on_mouse_event(move |_: &MouseUpEvent, _, _, cx| {
                        s.update(cx, |s, cx| {
                            s.start = None;
                            cx.notify()
                        });
                    });
                },
            )
            .absolute()
            .size_0(),
        )
        .into_any_element()
}
