//! Opt-in timing logs for previews and thumbnails: run with
//! `CX_GPUI_TIMINGS=1` and each preview prints how long it took from the
//! cursor landing on the item to the picture being painted, stage by stage
//! (the settle delay, the engine call, decoding, painting), and thumbnails
//! print a summary every so often. Off, it costs one relaxed load per call.

use std::sync::LazyLock;
use std::time::{Duration, Instant};

static ENABLED: LazyLock<bool> = LazyLock::new(|| std::env::var_os("CX_GPUI_TIMINGS").is_some_and(|v| !v.is_empty() && v != "0"));
static START: LazyLock<Instant> = LazyLock::new(Instant::now);

pub fn enabled() -> bool {
    *ENABLED
}

/// `CX_GPUI_PREFETCH=0` turns off loading previews ahead and the preview
/// cache (to measure the uncached path).
pub fn no_cache() -> bool {
    static OFF: LazyLock<bool> = LazyLock::new(|| std::env::var_os("CX_GPUI_PREFETCH").is_some_and(|v| v == "0"));
    *OFF
}

/// Milliseconds, with a decimal.
pub fn ms(d: Duration) -> String {
    format!("{:.1}", d.as_secs_f64() * 1000.)
}

/// Print one line, stamped with the time since the first log.
pub fn log(line: impl AsRef<str>) {
    if enabled() {
        eprintln!("[timings {:>9}ms] {}", ms(START.elapsed()), line.as_ref());
    }
}

/// The stages of one preview, from the cursor change to the first paint.
pub struct Trace {
    pub what: String,
    pub start: Instant,
    stages: Vec<(&'static str, Duration)>,
    last: Instant,
    pub painted: bool,
    interim: bool,
}

impl Trace {
    pub fn new(what: String) -> Trace {
        let now = Instant::now();
        Trace { what, start: now, stages: vec![], last: now, painted: false, interim: false }
    }

    /// Close a stage that ended now.
    pub fn stage(&mut self, name: &'static str) {
        let now = Instant::now();
        self.stages.push((name, now - self.last));
        self.last = now;
    }

    /// Record a stage measured elsewhere (e.g. on a worker thread), without moving the clock.
    pub fn note(&mut self, name: &'static str, d: Duration) {
        self.stages.push((name, d));
    }

    /// Something shown before the real thing (logged once).
    pub fn interim(&mut self, what: &str) {
        if !self.interim {
            self.interim = true;
            log(format!("preview {}: {what} at {}ms", self.what, ms(self.start.elapsed())));
        }
    }

    pub fn finish(&mut self, outcome: &str) {
        if self.painted {
            return;
        }
        self.painted = true;
        let parts: Vec<String> = self.stages.iter().map(|(n, d)| format!("{n}={}", ms(*d))).collect();
        log(format!("preview {} [{outcome}] total={}ms  {}", self.what, ms(self.start.elapsed()), parts.join(" ")));
    }
}

/// `CX_GPUI_PREVIEW_BENCH="<steps>"`: drive the window without input events (which
/// need it focused) for repeatable timings. The window must stay on screen:
/// one that is hidden or set aside doesn't paint, so its previews never
/// log as painted. Steps, space-separated: a
/// command id (`view.icons`, `file.quicklook`…), `down`/`up` (move the
/// cursor), `pgdn`/`pgup` (ten rows), `wait:<ms>`, `quit`. Each step is
/// followed by `CX_GPUI_PREVIEW_BENCH_STEP_MS` (default 1000) of quiet.
pub fn bench(window: gpui::AnyWindowHandle, script: String, cx: &mut gpui::App) {
    let gap = std::env::var("CX_GPUI_PREVIEW_BENCH_STEP_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(1000u64);
    cx.spawn(async move |cx: &mut gpui::AsyncApp| {
        cx.background_executor().timer(Duration::from_millis(2500)).await;
        for step in script.split_whitespace() {
            if let Some(ms) = step.strip_prefix("wait:") {
                cx.background_executor().timer(Duration::from_millis(ms.parse().unwrap_or(0))).await;
                continue;
            }
            if step == "quit" {
                cx.update(|cx| cx.quit());
                return;
            }
            let delta = match step {
                "down" => Some(1),
                "up" => Some(-1),
                "pgdn" => Some(10),
                "pgup" => Some(-10),
                _ => None,
            };
            let _ = window.update(cx, |_, window, cx| match delta {
                Some(d) => crate::workspace::ws(cx).update(cx, |w, cx| {
                    w.active_tab_mut(cx).move_cursor(d, false, cx);
                    cx.notify();
                }),
                None => crate::commands::run(step, window, cx),
            });
            cx.background_executor().timer(Duration::from_millis(gap)).await;
        }
    })
    .detach();
}
