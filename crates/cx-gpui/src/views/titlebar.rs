//! The title bar: window controls space, tabs (single pane), the command
//! search box, the transfers capsule and settings.

use crate::commands::{self, shortcut};
use crate::icons::{icon, Icon};
use crate::settings::Settings;
use crate::state::AppState;
use crate::theme::Theme;
use crate::ui::{icon_button, tooltip};
use crate::views::pane::tab_strip;
use gpui::{canvas, div, prelude::*, px, AnyElement, App, Hsla, MouseButton, PathBuilder, Window};

pub fn height() -> f32 {
    40.
}

pub fn render(window: &mut Window, cx: &mut App) -> AnyElement {
    let t = *Theme::get(cx);
    let dual = Settings::get(cx).dual;
    let mac = cfg!(target_os = "macos");
    let full = window.is_fullscreen();
    let transfers = AppState::get(cx).transfers.read(cx);
    let has_jobs = !transfers.jobs.is_empty();
    let active = transfers.active().count();
    let progress = transfers.progress();
    let speed = transfers.total_speed();
    let conflicts = transfers.conflicts().count();
    let drag_area = || {
        div().flex_1().h_full().on_mouse_down(MouseButton::Left, |e, window, _| {
            if e.click_count == 2 {
                window.titlebar_double_click();
            } else {
                window.start_window_move();
            }
        })
    };
    div()
        .flex()
        .flex_none()
        .items_end()
        .h(px(height()))
        .bg(t.chrome)
        .pl(px(if mac && !full { 80. } else { 8. }))
        .pr(px(8.))
        .gap(px(8.))
        .on_mouse_down(MouseButton::Left, |e, window, _| {
            if e.click_count == 2 {
                window.titlebar_double_click();
            } else {
                window.start_window_move();
            }
        })
        .child(if dual {
            drag_area().into_any_element()
        } else {
            div().flex().flex_1().min_w_0().h_full().pt(px(6.)).child(tab_strip(0, true, cx)).into_any_element()
        })
        .when(!dual, |d| d.child(div().w(px(24.)).flex_none().h_full()))
        .when(has_jobs, |d| d.child(transfer_capsule(active, conflicts, speed, progress, cx)))
        .child(
            div()
                .id("cmd-search")
                .flex()
                .flex_none()
                .self_center()
                .items_center()
                .gap(px(8.))
                .w(px(240.))
                .h(px(28.))
                .px(px(10.))
                .rounded(px(6.))
                .bg(t.layer2)
                .border_1()
                .border_color(t.stroke_strong)
                .text_size(px(12.5))
                .text_color(t.text3)
                .cursor_pointer()
                .hover(|s| s.border_color(t.text3))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(|_, w, cx| commands::run("app.palette", w, cx))
                .child(icon(Icon::Search, px(14.), t.text3))
                .child(div().flex_1().child("Search commands"))
                .child(div().text_size(px(11.)).child(shortcut("app.palette", cx).unwrap_or_default())),
        )
        .child(
            icon_button("settings", Icon::Settings, true, cx)
                .self_center()
                .tooltip(tooltip(format!("Settings ({})", shortcut("app.settings", cx).unwrap_or_default())))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(|_, w, cx| commands::run("app.settings", w, cx)),
        )
        .into_any_element()
}

/// The transfers capsule (TransferCapsule.svelte): a progress ring with the
/// job count and speed while busy, "Needs attention" when a job asks, and a
/// plain icon when everything is finished. Toggles the flyout.
fn transfer_capsule(active: usize, conflicts: usize, speed: f64, progress: f64, cx: &App) -> impl IntoElement {
    let t = *Theme::get(cx);
    let busy = active > 0;
    div()
        .id("transfer-capsule")
        .flex()
        .flex_none()
        .self_center()
        .items_center()
        .gap(px(6.))
        .h(px(28.))
        .px(px(10.))
        .rounded(px(14.))
        .text_size(px(12.))
        .text_color(if busy { t.text } else { t.text2 })
        .when(busy, |d| d.bg(t.accent_soft))
        .when(conflicts > 0, |d| d.bg(crate::theme::with_alpha(crate::theme::hex("#ff9500"), 0.22)))
        .when(!busy && conflicts == 0, |d| d.hover(|s| s.bg(t.hover)))
        .cursor_pointer()
        .tooltip(tooltip("Transfers"))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(|_, w, cx| commands::run("transfers.show", w, cx))
        .when(busy, |d| {
            let label = if conflicts > 0 { "Needs attention".to_string() } else { format!("{active} · {}/s", crate::format::format_size(speed as u64)) };
            d.child(ring(progress as f32, t.stroke_strong, t.accent)).child(label)
        })
        .when(!busy, |d| d.child(icon(Icon::Transfer, px(15.), t.text2)))
}

/// A 16 px progress ring: a full track and an arc from 12 o'clock.
fn ring(fraction: f32, track: Hsla, color: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let c = bounds.center();
            let r = f32::from(bounds.size.width.min(bounds.size.height)) * 0.4;
            let stroke = px(f32::from(bounds.size.width) * 0.12);
            let arc = |from: f32, to: f32, closed: bool| {
                let steps = ((to - from).abs() / (std::f32::consts::TAU / 48.)).ceil().max(1.) as usize;
                let mut p = PathBuilder::stroke(stroke);
                for i in 0..=steps {
                    let a = from + (to - from) * i as f32 / steps as f32;
                    let pt = gpui::point(c.x + px(r * a.cos()), c.y + px(r * a.sin()));
                    if i == 0 {
                        p.move_to(pt);
                    } else {
                        p.line_to(pt);
                    }
                }
                if closed {
                    p.close();
                }
                p.build().ok()
            };
            let start = -std::f32::consts::FRAC_PI_2;
            if let Some(path) = arc(start, start + std::f32::consts::TAU, true) {
                window.paint_path(path, track);
            }
            let f = fraction.clamp(0., 1.);
            if f > 0.005 {
                if let Some(path) = arc(start, start + std::f32::consts::TAU * f, false) {
                    window.paint_path(path, color);
                }
            }
        },
    )
    .size(px(16.))
    .flex_none()
}
