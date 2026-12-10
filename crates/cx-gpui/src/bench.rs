//! `CX_GPUI_BENCH=<folder>[,<folder>…]` (with `CX_GPUI_TIMINGS=1`): a
//! repeatable UI benchmark. Starting in argv[1], it scrolls the Details,
//! Icons and Columns views, moves the cursor with arrow keys, types in the
//! filter, selects everything, navigates between the given folders (first
//! visit and return visit), then prints a summary per phase and quits.
//!
//! Frame times are UI-thread CPU time per frame (see `perf`); "latency" is
//! from the input being applied to the end of the frame that shows it.

use crate::perf::{self, summary};
use crate::settings::ViewMode;
use crate::views::file_list::FileList;
use crate::workspace::ws;
use gpui::{point, px, Action, AnyWindowHandle, App, AsyncApp, Entity, Window};
use std::time::{Duration, Instant};

pub fn enabled() -> bool {
    std::env::var_os("CX_GPUI_BENCH").is_some()
}

fn folders() -> Vec<String> {
    std::env::var("CX_GPUI_BENCH")
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "1")
        .map(|s| if s.contains("://") { s.to_string() } else { url::Url::from_file_path(s).map(|u| u.to_string()).unwrap_or_else(|_| s.to_string()) })
        .collect()
}

fn list(window: &Window, cx: &App) -> Option<Entity<FileList>> {
    let root = window.root::<crate::views::root::Root>()??;
    Some(root.read(cx).list(0, cx))
}

/// Wait until the active tab's folder has finished listing.
async fn settle(window: AnyWindowHandle, cx: &mut AsyncApp) {
    for _ in 0..600 {
        cx.background_executor().timer(Duration::from_millis(50)).await;
        let ready = window
            .update(cx, |_, _, cx| {
                let w = ws(cx).read(cx);
                let s = w.active_tab(cx).source(cx);
                s.status != crate::folder::Status::Loading && !s.refreshing
            })
            .unwrap_or(true);
        if ready && !perf::nav_pending() {
            break;
        }
    }
    cx.background_executor().timer(Duration::from_millis(300)).await;
}

/// Start measuring a phase. The window is never brought forward (that would
/// take focus from whatever the user is doing); a fully covered window gets
/// no frames, which shows up as a phase with n=0.
async fn begin(window: AnyWindowHandle, cx: &mut AsyncApp, label: &str) {
    let _ = window.update(cx, |_, window, _| window.refresh());
    cx.background_executor().timer(Duration::from_millis(100)).await;
    perf::phase_begin(label);
}

/// Watches the UI thread: a task that wakes every millisecond and records
/// how late it ran (how long the thread was busy with something else).
struct StallProbe {
    stop: std::rc::Rc<std::cell::Cell<bool>>,
    stalls: std::rc::Rc<std::cell::RefCell<Vec<f64>>>,
}

impl StallProbe {
    fn stop(self) -> Vec<f64> {
        self.stop.set(true);
        std::mem::take(&mut *self.stalls.borrow_mut())
    }
}

fn stall_probe(cx: &mut AsyncApp) -> StallProbe {
    let stop = std::rc::Rc::new(std::cell::Cell::new(false));
    let stalls = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let (s, v) = (stop.clone(), stalls.clone());
    cx.spawn(async move |cx: &mut AsyncApp| {
        while !s.get() {
            let t = Instant::now();
            cx.background_executor().timer(Duration::from_millis(1)).await;
            let late = t.elapsed().as_secs_f64() * 1e3 - 1.;
            if late > 2. {
                v.borrow_mut().push(late);
            }
        }
    })
    .detach();
    StallProbe { stop, stalls }
}

async fn frame_gap(cx: &mut AsyncApp) {
    cx.background_executor().timer(Duration::from_millis(18)).await;
}

fn report(results: &mut Vec<String>, label: &str, handler: &[f64]) {
    let (_, frames) = perf::phase_end();
    let line = if handler.is_empty() {
        format!("{label:<22} frames: {}", summary(&frames))
    } else {
        format!("{label:<22} frames: {}\n{:<22} handler: {}", summary(&frames), "", summary(handler))
    };
    eprintln!("[bench] {line}");
    results.push(line);
}

/// Scroll the active list by `step` px per frame for `frames` frames.
async fn scroll(window: AnyWindowHandle, cx: &mut AsyncApp, frames: usize, step: f32) {
    for i in 0..frames {
        let _ = window.update(cx, |_, window, cx| {
            let Some(list) = list(window, cx) else { return };
            let handle = ws(cx).read(cx).active_tab(cx).list_scroll.0.borrow().base_handle.clone();
            let max = f32::from(handle.max_offset().y);
            // Down, then back up when the end is reached.
            let span = (max.max(1.)) * 2.;
            let pos = (i as f32 * step) % span;
            let y = if pos > max { span - pos } else { pos };
            handle.set_offset(point(px(0.), px(-y)));
            list.update(cx, |_, cx| cx.notify());
        });
        frame_gap(cx).await;
    }
}

fn set_view(v: ViewMode, cx: &mut App) {
    ws(cx).update(cx, |w, cx| w.set_view(v, cx));
}

pub fn run(window: AnyWindowHandle, cx: &mut App) {
    cx.spawn(async move |cx: &mut AsyncApp| {
        let mut results: Vec<String> = vec![];
        settle(window, cx).await;
        let start_uri = window.update(cx, |_, _, cx| ws(cx).read(cx).active_tab(cx).folder.read(cx).uri.clone()).unwrap_or_default();
        let rows = window.update(cx, |_, _, cx| ws(cx).read(cx).active_tab(cx).visible(cx).len()).unwrap_or(0);
        eprintln!("[bench] start folder: {start_uri} ({rows} rows)");

        // A full redraw with nothing changed: the floor every frame pays.
        begin(window, cx, "full redraw").await;
        for _ in 0..60 {
            let _ = window.update(cx, |_, window, _| window.refresh());
            frame_gap(cx).await;
        }
        report(&mut results, "full redraw (idle)", &[]);

        let _ = window.update(cx, |_, _, cx| set_view(ViewMode::Details, cx));
        settle(window, cx).await;
        begin(window, cx, "scroll details").await;
        scroll(window, cx, 240, 53.).await;
        report(&mut results, "scroll details", &[]);

        // Same, with a selection (rows then build a drag payload of it).
        let _ = window.update(cx, |_, _, cx| {
            ws(cx).update(cx, |w, cx| {
                let t = w.active_tab_mut(cx);
                let keys: Vec<String> = t.visible(cx).iter().take(3).map(|r| r.key().to_string()).collect();
                t.selection = keys.into_iter().collect();
                cx.notify();
            })
        });
        begin(window, cx, "scroll details + sel").await;
        scroll(window, cx, 240, 53.).await;
        report(&mut results, "scroll details+select", &[]);

        // Arrow keys.
        let _ = window.update(cx, |_, window, cx| {
            ws(cx).update(cx, |w, cx| {
                let t = w.active_tab_mut(cx);
                t.selection.clear();
                t.cursor = None;
                cx.notify();
            });
            if let Some(l) = list(window, cx) {
                let fh = l.read(cx).focus.clone();
                window.focus(&fh, cx);
            }
        });
        frame_gap(cx).await;
        begin(window, cx, "arrow down").await;
        let _ = window.update(cx, |_, window, cx| {
            if let Some(l) = list(window, cx) {
                let fh = l.read(cx).focus.clone();
                window.focus(&fh, cx);
            }
        });
        frame_gap(cx).await;
        for _ in 0..200 {
            let _ = window.update(cx, |_, window, cx| window.dispatch_action(crate::views::file_list::CursorDown.boxed_clone(), cx));
            frame_gap(cx).await;
        }
        report(&mut results, "arrow down", &[]);

        begin(window, cx, "shift-arrow").await;
        for _ in 0..100 {
            let _ = window.update(cx, |_, window, cx| window.dispatch_action(crate::views::file_list::ExtendDown.boxed_clone(), cx));
            frame_gap(cx).await;
        }
        report(&mut results, "shift-arrow (extend)", &[]);

        // Typing in the filter: what the filter box's Changed handler does.
        begin(window, cx, "filter typing").await;
        let text = "file_1";
        for round in 0..4 {
            for n in (0..=text.len()).chain((0..text.len()).rev()) {
                let q = text[..n].to_string();
                let _ = window.update(cx, |_, _, cx| {
                    ws(cx).update(cx, |w, cx| {
                        let id = w.panes[0].active;
                        if let Some(t) = w.tab_mut(id) {
                            t.filter = q;
                            cx.notify();
                        }
                    })
                });
                frame_gap(cx).await;
            }
            let _ = round;
        }
        report(&mut results, "filter typing", &[]);

        // Changing the sort order re-sorts the folder on the UI thread.
        let mut handler = vec![];
        begin(window, cx, "sort change").await;
        use crate::sort::{SortKey, SortSpec};
        for (key, desc) in [(SortKey::Name, true), (SortKey::Type, false), (SortKey::Size, false), (SortKey::Modified, false), (SortKey::Name, false)] {
            let _ = window.update(cx, |_, _, cx| {
                let t0 = Instant::now();
                ws(cx).update(cx, |w, cx| w.set_sort(SortSpec { key, desc }, cx));
                handler.push(t0.elapsed().as_secs_f64() * 1e3);
            });
            frame_gap(cx).await;
        }
        report(&mut results, "sort change", &handler);

        // Select all, then scroll with everything selected.
        let mut handler = vec![];
        begin(window, cx, "select all").await;
        for _ in 0..10 {
            let _ = window.update(cx, |_, window, cx| {
                let t0 = Instant::now();
                crate::commands::run("sel.all", window, cx);
                handler.push(t0.elapsed().as_secs_f64() * 1e3);
            });
            frame_gap(cx).await;
            let _ = window.update(cx, |_, window, cx| crate::commands::run("sel.none", window, cx));
            frame_gap(cx).await;
        }
        report(&mut results, "select all / none", &handler);
        let _ = window.update(cx, |_, window, cx| crate::commands::run("sel.all", window, cx));
        begin(window, cx, "scroll all selected").await;
        scroll(window, cx, 120, 53.).await;
        report(&mut results, "scroll, all selected", &[]);
        let _ = window.update(cx, |_, window, cx| crate::commands::run("sel.none", window, cx));

        // Other views.
        let _ = window.update(cx, |_, _, cx| set_view(ViewMode::Icons, cx));
        settle(window, cx).await;
        begin(window, cx, "scroll icons").await;
        scroll(window, cx, 240, 41.).await;
        report(&mut results, "scroll icons", &[]);

        let _ = window.update(cx, |_, _, cx| set_view(ViewMode::Columns, cx));
        settle(window, cx).await;
        begin(window, cx, "scroll columns").await;
        scroll(window, cx, 240, 53.).await;
        report(&mut results, "scroll columns", &[]);
        let _ = window.update(cx, |_, _, cx| set_view(ViewMode::Details, cx));
        settle(window, cx).await;

        // Navigation: each folder once (first visit), then all again (remembered).
        let mut targets = folders();
        targets.push(start_uri.clone());
        for pass in ["first visit", "return visit"] {
            let _ = perf::take_nav_log();
            for uri in &targets {
                let u = uri.clone();
                begin(window, cx, "nav").await;
                let probe = stall_probe(cx);
                let prev = window.update(cx, |_, _, cx| ws(cx).read(cx).active_tab(cx).folder.read(cx).uri.clone()).unwrap_or_default();
                let _ = window.update(cx, |_, _, cx| ws(cx).update(cx, |w, cx| w.navigate_active(&u, cx)));
                // Until the listing is complete (the folder's own stopwatch).
                let mut done_ms = f64::NAN;
                for _ in 0..5000 {
                    cx.background_executor().timer(Duration::from_millis(2)).await;
                    let total = window
                        .update(cx, |_, _, cx| {
                            let w = ws(cx).read(cx);
                            let t = w.active_tab(cx);
                            if t.folder.read(cx).uri == prev {
                                return None;
                            }
                            t.source(cx).timing.as_ref().map(|t| t.total_ms)
                        })
                        .ok()
                        .flatten();
                    if let Some(total) = total {
                        done_ms = total;
                        break;
                    }
                }
                settle(window, cx).await;
                let stalls = probe.stop();
                let (_, frames) = perf::phase_end();
                let rows = window.update(cx, |_, _, cx| ws(cx).read(cx).active_tab(cx).visible(cx).len()).unwrap_or(0);
                let max_frame = frames.iter().cloned().fold(0., f64::max);
                let max_stall = stalls.iter().cloned().fold(0., f64::max);
                let line = format!(
                    "load {:<16} {rows:>6} rows, complete in {done_ms:.1} ms; UI thread: longest stall {max_stall:.1} ms, {} stalls > 16 ms; longest frame {max_frame:.1} ms",
                    format!("({pass})"),
                    stalls.iter().filter(|s| **s > 16.).count()
                );
                eprintln!("[bench] {line}    [{u}]");
                results.push(line);
            }
            let line = format!("{:<22} {}", format!("nav ({pass})"), summary(&perf::take_nav_log()));
            eprintln!("[bench] {line}");
            results.push(line);
        }

        eprintln!("[bench] ---- summary ----");
        for r in &results {
            eprintln!("[bench] {r}");
        }
        cx.update(|cx| cx.quit());
    })
    .detach();
}
