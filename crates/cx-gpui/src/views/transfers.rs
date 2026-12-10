//! The transfers flyout (TransferFlyout.svelte): every job with live
//! progress, a speed sparkline, pause / resume / cancel and its errors.
//! `init` also watches the jobs to raise the conflict dialog.

use crate::format::{format_size, group_thousands, uri_name};
use crate::icons::{icon, Icon};
use crate::state::{job_title, AppState};
use crate::theme::Theme;
use crate::ui::tooltip;
use cx_engine::JobView;
use gpui::{canvas, div, prelude::*, px, AnyElement, App, FontWeight, Global, Hsla, MouseButton, PathBuilder, Window};
use std::collections::{HashMap, HashSet};

/// Speed history per running job (drives the sparkline) and which jobs
/// show their error list.
#[derive(Default)]
struct FlyoutState {
    history: HashMap<u64, Vec<f64>>,
    expanded: HashSet<u64>,
}

impl Global for FlyoutState {}

/// Watch the transfer jobs: record speeds and open the conflict dialog when
/// a job stops to ask. Call once at startup, after `AppState` is set (the
/// first `render` also calls it, so a missed call only delays it a frame).
pub fn init(cx: &mut App) {
    if cx.has_global::<FlyoutState>() {
        return;
    }
    cx.set_global(FlyoutState::default());
    let transfers = AppState::get(cx).transfers.clone();
    cx.observe(&transfers, |transfers, cx| {
        let jobs: Vec<(u64, bool, f64)> = transfers.read(cx).jobs.iter().map(|j| (j.id, j.state == "running", j.speed)).collect();
        let st = cx.global_mut::<FlyoutState>();
        for &(id, running, speed) in &jobs {
            if running {
                let h = st.history.entry(id).or_default();
                h.push(speed);
                if h.len() > 40 {
                    h.remove(0);
                }
            }
        }
        st.history.retain(|id, _| jobs.iter().any(|j| j.0 == *id));
        st.expanded.retain(|id| jobs.iter().any(|j| j.0 == *id));
        crate::dialogs::conflict::sync(cx);
    })
    .detach();
}

fn set_open(open: bool, cx: &mut App) {
    let t = AppState::get(cx).transfers.clone();
    t.update(cx, |t, cx| {
        t.flyout_open = open;
        cx.notify();
    });
}

fn eta(s: Option<f64>) -> String {
    match s {
        Some(s) if s.is_finite() => {
            if s < 60. {
                format!("{} s left", s.ceil())
            } else if s < 3600. {
                format!("{} min left", (s / 60.).ceil())
            } else {
                format!("{:.1} h left", s / 3600.)
            }
        }
        _ => String::new(),
    }
}

fn status(j: &JobView) -> String {
    match j.state.as_str() {
        "queued" => "Waiting…".into(),
        "scanning" => format!("Counting files… {}", group_thousands(j.files_total)),
        "running" => {
            let mut s = format!("{} of {} · {}/s", format_size(j.bytes_done), format_size(j.bytes_total), format_size(j.speed as u64));
            let e = eta(j.eta);
            if !e.is_empty() {
                s.push_str(" · ");
                s.push_str(&e);
            }
            s
        }
        "paused" => format!("Paused · {} of {}", format_size(j.bytes_done), format_size(j.bytes_total)),
        "waitingForConflict" => "Waiting for your decision".into(),
        "done" => {
            let mut s = format!("{} {}", group_thousands(j.files_done), if j.files_done == 1 { "item" } else { "items" });
            if j.bytes_total > 0 {
                s.push_str(&format!(" · {}", format_size(j.bytes_total)));
            }
            if !j.errors.is_empty() {
                s.push_str(&format!(" · {} failed", j.errors.len()));
            }
            s
        }
        "failed" => j.errors.first().map(|e| e.message.clone()).unwrap_or_else(|| "Failed".into()),
        "cancelled" => "Cancelled".into(),
        _ => String::new(),
    }
}

fn fraction(j: &JobView) -> f32 {
    if j.bytes_total > 0 {
        j.bytes_done as f32 / j.bytes_total as f32
    } else if j.files_total > 0 {
        j.files_done as f32 / j.files_total as f32
    } else {
        0.
    }
}

/// A small line chart of recent speeds (viewBox 100×20 in the web UI).
fn sparkline(history: Vec<f64>, color: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            if history.len() < 2 {
                return;
            }
            let max = history.iter().cloned().fold(1., f64::max);
            let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
            let n = (history.len() - 1) as f32;
            let mut p = PathBuilder::stroke(px(1.5));
            for (i, v) in history.iter().enumerate() {
                let x = bounds.origin.x + px(i as f32 / n * w);
                let y = bounds.origin.y + px((20. - (*v / max) as f32 * 18.) / 20. * h);
                if i == 0 {
                    p.move_to(gpui::point(x, y));
                } else {
                    p.line_to(gpui::point(x, y));
                }
            }
            if let Ok(path) = p.build() {
                window.paint_path(path, color);
            }
        },
    )
    .w(px(70.))
    .h(px(16.))
    .flex_none()
}

fn icon_btn(id: (&'static str, u64), i: Icon, size: f32, tip: &'static str, t: &Theme) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(26.))
        .rounded(px(4.))
        .cursor_pointer()
        .hover(|s| s.bg(t.hover))
        .tooltip(tooltip(tip))
        .child(icon(i, px(size), t.text2))
}

fn job_row(j: &JobView, first: bool, history: Option<Vec<f64>>, expanded: bool, cx: &App) -> AnyElement {
    let t = *Theme::get(cx);
    let id = j.id;
    let state = j.state.as_str();
    let finished = j.is_finished();
    let failed = state == "failed";

    let mut title = div().flex_1().min_w_0().flex().flex_col().child(
        div().truncate().font_weight(FontWeight::MEDIUM).when(failed, |d| d.text_color(t.danger)).child(job_title(j)),
    );
    if let Some(dest) = j.dest.clone() {
        let name = uri_name(&dest);
        let label = format!("to {}", if name.is_empty() { dest.clone() } else { name });
        title = title.child(
            div()
                .id(("job-dest", id))
                .max_w_full()
                .truncate()
                .text_size(px(11.5))
                .text_color(t.text3)
                .cursor_pointer()
                .hover(|s| s.text_color(t.accent))
                .on_click(move |_, _, cx| {
                    let ws = crate::workspace::ws(cx);
                    ws.update(cx, |w, cx| w.navigate_active(&dest, cx));
                })
                .child(label),
        );
    }

    let top = div()
        .flex()
        .items_center()
        .gap(px(4.))
        .child(title)
        .when(state == "running" || state == "scanning", |d| {
            d.child(icon_btn(("job-pause", id), Icon::Pause, 14., "Pause", &t).on_click(move |_, _, cx| {
                AppState::get(cx).transfers.read(cx).pause(id, cx);
            }))
        })
        .when(state == "paused", |d| {
            d.child(icon_btn(("job-resume", id), Icon::Play, 14., "Resume", &t).on_click(move |_, _, cx| {
                AppState::get(cx).transfers.read(cx).resume(id, cx);
            }))
        })
        .when(!finished, |d| {
            d.child(icon_btn(("job-cancel", id), Icon::Close, 13., "Cancel", &t).on_click(move |_, _, cx| {
                AppState::get(cx).transfers.read(cx).cancel(id, cx);
            }))
        });

    let bar = (state != "done" && state != "cancelled").then(|| {
        div()
            .mt(px(8.))
            .mb(px(6.))
            .h(px(4.))
            .w_full()
            .rounded(px(2.))
            .bg(t.stroke_strong)
            .overflow_hidden()
            .child(div().h_full().bg(if state == "paused" { t.text3 } else { t.accent }).w(gpui::relative(fraction(j).clamp(0., 1.))))
    });

    let status_text = status(j);
    let status_el = if state == "waitingForConflict" {
        // Bring the conflict card back if it was put away.
        div()
            .id(("job-status", id))
            .flex_1()
            .cursor_pointer()
            .hover(|s| s.text_color(t.accent))
            .on_click(move |_, _, cx| crate::dialogs::conflict::reopen(id, cx))
            .child(status_text)
            .into_any_element()
    } else {
        div().flex_1().min_w_0().child(status_text).into_any_element()
    };
    let meta = div()
        .flex()
        .items_center()
        .gap(px(8.))
        .when(bar.is_none(), |d| d.mt(px(2.)))
        .text_size(px(11.5))
        .text_color(t.text2)
        .child(status_el)
        .when(state == "running", |d| d.child(sparkline(history.unwrap_or_default(), t.accent)));

    let current = j.current.clone().filter(|_| state == "running").map(|c| div().mt(px(2.)).text_size(px(11.)).text_color(t.text3).truncate().child(c));

    let errors = (!j.errors.is_empty()).then(|| {
        let n = j.errors.len();
        let toggle = div()
            .id(("job-errors", id))
            .flex()
            .items_center()
            .gap(px(4.))
            .mt(px(4.))
            .text_size(px(11.5))
            .text_color(t.danger)
            .cursor_pointer()
            .hover(|s| s.opacity(0.8))
            .on_click(move |_, window, cx| {
                let st = cx.global_mut::<FlyoutState>();
                if !st.expanded.remove(&id) {
                    st.expanded.insert(id);
                }
                window.refresh();
            })
            .child(icon(if expanded { Icon::ChevronDown } else { Icon::ChevronRight }, px(12.), t.danger))
            .child(format!("{} {} couldn't be processed", n, if n == 1 { "item" } else { "items" }));
        div().flex().flex_col().child(toggle).when(expanded, |d| {
            d.child(
                div()
                    .id(("job-error-list", id))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .mt(px(4.))
                    .ml(px(16.))
                    .max_h(px(160.))
                    .overflow_y_scroll()
                    .children(j.errors.iter().enumerate().map(|(i, e)| {
                        let name = uri_name(&e.uri);
                        div()
                            .id(("job-error", id * 10_000 + i as u64))
                            .flex()
                            .flex_col()
                            .text_size(px(11.))
                            .tooltip(tooltip(e.uri.clone()))
                            .child(div().truncate().text_color(t.text2).child(if name.is_empty() { e.uri.clone() } else { name }))
                            .child(div().text_color(t.text3).child(e.message.clone()))
                    })),
            )
        })
    });

    div()
        .px(px(8.))
        .py(px(10.))
        .rounded(px(6.))
        .when(!first, |d| d.border_t_1().border_color(t.stroke))
        .child(top)
        .children(bar)
        .child(meta)
        .children(current)
        .children(errors)
        .into_any_element()
}

/// The flyout, when open.
pub fn render(window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    init(cx);
    let transfers = AppState::get(cx).transfers.read(cx);
    if !transfers.flyout_open {
        return None;
    }
    let t = *Theme::get(cx);
    let jobs = transfers.jobs.clone();
    let any_finished = jobs.iter().any(|j| j.is_finished());
    let st = cx.global::<FlyoutState>();
    let rows: Vec<AnyElement> = jobs
        .iter()
        .enumerate()
        .map(|(i, j)| job_row(j, i == 0, st.history.get(&j.id).cloned(), st.expanded.contains(&j.id), cx))
        .collect();
    let max_h = (f32::from(window.viewport_size().height) - 80.).clamp(160., 520.);

    let header = div()
        .flex()
        .flex_none()
        .items_center()
        .px(px(14.))
        .pt(px(12.))
        .pb(px(8.))
        .child(div().font_weight(FontWeight::BOLD).child("Transfers"))
        .child(div().flex_1())
        .when(any_finished, |d| {
            d.child(
                div()
                    .id("transfers-clear")
                    .text_size(px(12.))
                    .text_color(t.accent)
                    .cursor_pointer()
                    .hover(|s| s.opacity(0.8))
                    .on_click(|_, _, cx| {
                        let t = AppState::get(cx).transfers.clone();
                        t.update(cx, |t, cx| t.clear_finished(cx));
                    })
                    .child("Clear finished"),
            )
        });

    let list = div()
        .id("transfers-list")
        .flex()
        .flex_col()
        .min_h_0()
        .flex_shrink_1()
        .overflow_y_scroll()
        .px(px(8.))
        .pb(px(8.))
        .when(rows.is_empty(), |d| {
            d.child(
                div()
                    .px(px(12.))
                    .py(px(24.))
                    .text_center()
                    .text_size(px(12.))
                    .text_color(t.text3)
                    .child("No transfers yet. Copy, move or drop files to see them here."),
            )
        })
        .children(rows);

    Some(
        div()
            .absolute()
            .inset_0()
            .child(
                div()
                    .id("transfers-scrim")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| set_open(false, cx))
                    .on_mouse_down(MouseButton::Right, |_, _, cx| set_open(false, cx)),
            )
            .child(
                div()
                    .id("transfers-flyout")
                    .occlude()
                    .absolute()
                    .top(px(crate::views::titlebar::height() + 4.))
                    .right(px(12.))
                    .w(px(380.))
                    .max_h(px(max_h))
                    .flex()
                    .flex_col()
                    .rounded(px(10.))
                    .bg(t.flyout)
                    .border_1()
                    .border_color(t.stroke_strong)
                    .shadow_xl()
                    .text_size(px(13.))
                    .text_color(t.text)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(header)
                    .child(list),
            )
            .into_any_element(),
    )
}
