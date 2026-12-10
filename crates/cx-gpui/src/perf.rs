//! `CX_GPUI_TIMINGS=1`: timing instrumentation, printed to stderr.
//!
//! - `startup`: process start → first frame painted, and → first rows painted.
//! - `nav`: a navigation started → its folder's rows painted.
//! - `frame`: slow frames (render + layout + prepaint + paint on the UI
//!   thread, measured from the root view's render to the end of its paint),
//!   plus a summary of every frame each few seconds.
//!
//! Everything here is a no-op unless the variable is set.

use gpui::{canvas, prelude::*, App, Window};
use std::cell::{Cell, RefCell};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

static ENABLED: OnceLock<bool> = OnceLock::new();
static PROCESS_START: OnceLock<Instant> = OnceLock::new();

/// Frames slower than this are printed one by one.
const SLOW_FRAME: Duration = Duration::from_millis(12);

pub fn enabled() -> bool {
    *ENABLED.get_or_init(|| std::env::var_os("CX_GPUI_TIMINGS").is_some())
}

/// Call first thing in `main`.
pub fn process_started() {
    PROCESS_START.get_or_init(Instant::now);
}

#[derive(Default)]
struct Frames {
    /// Durations of frames since the last summary, in ms.
    samples: Vec<f64>,
    since: Option<Instant>,
}

thread_local! {
    static FRAME_START: Cell<Option<Instant>> = const { Cell::new(None) };
    static FIRST_FRAME: Cell<bool> = const { Cell::new(false) };
    static FIRST_ROWS: Cell<bool> = const { Cell::new(false) };
    static NAV: RefCell<Option<(String, Instant)>> = const { RefCell::new(None) };
    static SHOWN: RefCell<Option<(String, usize)>> = const { RefCell::new(None) };
    static NAV_LOG: RefCell<Vec<f64>> = const { RefCell::new(Vec::new()) };
    static FRAMES: RefCell<Frames> = RefCell::new(Frames::default());
    /// A label for what the frames being measured are doing (set by the bench).
    static PHASE: RefCell<Option<String>> = const { RefCell::new(None) };
    /// Every frame of the current phase (bench), in ms.
    static PHASE_SAMPLES: RefCell<Vec<f64>> = const { RefCell::new(Vec::new()) };
}

fn since_start_ms() -> f64 {
    PROCESS_START.get().map(|t| t.elapsed().as_secs_f64() * 1e3).unwrap_or(0.)
}

/// The root view started rendering a frame.
pub fn frame_begin() {
    if enabled() {
        FRAME_START.with(|f| f.set(Some(Instant::now())));
    }
}

/// A startup milestone, printed with the time since the process started.
pub fn mark(what: &str) {
    if enabled() {
        eprintln!("[timings] startup: {what} at {:.1} ms", since_start_ms());
    }
}

/// A navigation to `uri` started; the next paint showing its rows ends it.
pub fn nav_begin(uri: &str) {
    if enabled() {
        NAV.with(|n| *n.borrow_mut() = Some((uri.to_string(), Instant::now())));
    }
}

/// A list laid out rows of `uri` (`rows` in all) in this frame; reported
/// when the frame has painted.
pub fn rows_shown(uri: &str, rows: usize) {
    if !enabled() {
        return;
    }
    let first = !FIRST_ROWS.with(|f| f.get());
    let nav = NAV.with(|n| n.borrow().as_ref().is_some_and(|(u, _)| u == uri));
    if first || nav {
        SHOWN.with(|s| *s.borrow_mut() = Some((uri.to_string(), rows)));
    }
}

fn report_rows() {
    let Some((uri, rows)) = SHOWN.with(|s| s.borrow_mut().take()) else { return };
    if !FIRST_ROWS.with(|f| f.replace(true)) {
        eprintln!("[timings] startup: first rows painted at {:.1} ms ({rows} rows)", since_start_ms());
    }
    NAV.with(|n| {
        let mut n = n.borrow_mut();
        if n.as_ref().is_some_and(|(u, _)| *u == uri) {
            let (u, t) = n.take().unwrap();
            let ms = t.elapsed().as_secs_f64() * 1e3;
            eprintln!("[timings] nav: {u} → {rows} rows painted in {ms:.1} ms");
            NAV_LOG.with(|l| l.borrow_mut().push(ms));
        }
    });
}

/// Navigation latencies recorded so far (ms), emptied (bench).
pub fn take_nav_log() -> Vec<f64> {
    NAV_LOG.with(|l| std::mem::take(&mut *l.borrow_mut()))
}

/// Whether a navigation is still waiting for its rows.
pub fn nav_pending() -> bool {
    NAV.with(|n| n.borrow().is_some())
}

/// Start collecting every frame under `label` (bench).
pub fn phase_begin(label: &str) {
    PHASE.with(|p| *p.borrow_mut() = Some(label.to_string()));
    PHASE_SAMPLES.with(|s| s.borrow_mut().clear());
}

/// Stop the phase and return its frame times (ms).
pub fn phase_end() -> (String, Vec<f64>) {
    let label = PHASE.with(|p| p.borrow_mut().take()).unwrap_or_default();
    (label, PHASE_SAMPLES.with(|s| std::mem::take(&mut *s.borrow_mut())))
}

/// "n=… avg=… p50=… p95=… max=…" of `v` (ms).
pub fn summary(v: &[f64]) -> String {
    if v.is_empty() {
        return "n=0".into();
    }
    let mut s = v.to_vec();
    s.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let pct = |p: f64| s[((s.len() as f64 - 1.) * p).round() as usize];
    let avg = s.iter().sum::<f64>() / s.len() as f64;
    format!("n={} avg={avg:.2} p50={:.2} p95={:.2} max={:.2} ms", s.len(), pct(0.5), pct(0.95), s[s.len() - 1])
}

fn frame_end() {
    let Some(start) = FRAME_START.with(|f| f.take()) else { return };
    let ms = start.elapsed().as_secs_f64() * 1e3;
    if !FIRST_FRAME.with(|f| f.replace(true)) {
        eprintln!("[timings] startup: first frame painted at {:.1} ms (this frame {ms:.1} ms)", since_start_ms());
    }
    report_rows();
    if PHASE.with(|p| p.borrow().is_some()) {
        PHASE_SAMPLES.with(|s| s.borrow_mut().push(ms));
    }
    if start.elapsed() > SLOW_FRAME {
        let phase = PHASE.with(|p| p.borrow().clone()).map(|p| format!(" [{p}]")).unwrap_or_default();
        eprintln!("[timings] slow frame: {ms:.1} ms{phase}");
    }
    FRAMES.with(|f| {
        let mut f = f.borrow_mut();
        f.samples.push(ms);
        let since = *f.since.get_or_insert_with(Instant::now);
        if since.elapsed() > Duration::from_secs(5) {
            eprintln!("[timings] frames (last 5 s): {}", summary(&f.samples));
            f.samples.clear();
            f.since = Some(Instant::now());
        }
    });
}

/// An element to add as the root's last child: its paint runs after the
/// rest of the window has painted, which closes the frame's measurement.
pub fn frame_end_marker() -> Option<impl IntoElement> {
    enabled().then(|| canvas(|_, _: &mut Window, _: &mut App| (), |_, _, _, _| frame_end()).absolute().size_0())
}
