//! Thumbnails: a port of Thumb.svelte and the `cxthumb://` scheme behind it.
//! Pictures come from the engine's thumbnailer (its own disk cache, OS
//! thumbnails where there are some) and are kept here in memory, a few
//! hundred at most. Views ask with `thumb(...)`; a missing one is fetched in
//! the background and the asking view is redrawn when it arrives. Until then
//! (and when there is none) the file's type icon shows, and when a file
//! changes the previous picture stays up until the new one is ready.

use crate::backend;
use crate::file_icon::file_icon;
use crate::format::{category_of, ext_of, Category};
use gpui::{div, img, prelude::*, px, AnyElement, App, EntityId, Global, ImageSource, ObjectFit, RenderImage, Window};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Thumbnails come in a few fixed sizes, scaled down to fit: zooming the
/// icons in 10% steps then reuses cached pictures instead of making every
/// visible one again at each step.
const SIZES: [u32; 11] = [32, 48, 64, 96, 128, 192, 256, 384, 512, 768, 1024];
/// Pictures kept in memory.
const MAX_READY: usize = 600;
/// Requests waiting for a slot; older ones are dropped (the view asks again
/// if it still shows them).
const MAX_QUEUED: usize = 256;
/// As many as the engine generates at once (one per core, at most 8).
const MAX_IN_FLIGHT: usize = 8;
/// A queued request not asked for again within this long is for something
/// scrolled out of view (views ask on every redraw), and is skipped.
const STALE: Duration = Duration::from_millis(700);

pub fn bucket(px: f32) -> u32 {
    let px = px.max(1.).round() as u32;
    SIZES.iter().copied().find(|s| *s >= px).unwrap_or(px)
}

/// Whether a picture is worth asking for (media, documents, fonts, and
/// programs that have an OS icon).
pub fn wanted(name: &str, is_dir: bool, uri: &str) -> bool {
    if !is_dir {
        let cat = category_of(name, false);
        if matches!(cat, Category::Image | Category::Video | Category::Pdf | Category::Doc | Category::Slides | Category::Sheet | Category::Font) {
            return true;
        }
    }
    // Thumb.svelte's hasOsIcon: app bundles on a Mac, programs on Windows.
    if !uri.starts_with("file:") {
        return false;
    }
    let ext = ext_of(name);
    if is_dir {
        cfg!(target_os = "macos") && ext == "app"
    } else {
        cfg!(target_os = "windows") && matches!(ext.as_str(), "exe" | "lnk" | "msi" | "url" | "ico" | "appref-ms" | "cpl" | "scr")
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct Key {
    uri: String,
    size: u32,
    version: i64,
}

#[derive(Clone)]
pub struct Pic {
    pub image: Arc<RenderImage>,
    pub width: u32,
    pub height: u32,
}

enum State {
    /// Waiting for a slot; when it was last asked for.
    Queued(Instant),
    Loading,
    Ready(Pic, u64),
    Failed,
}

#[derive(Default)]
struct Thumbs {
    map: HashMap<Key, State>,
    /// The last picture that arrived for each URI (any size or version).
    latest: HashMap<String, Key>,
    queue: Vec<Key>,
    waiters: HashMap<Key, HashSet<EntityId>>,
    in_flight: usize,
    ready: usize,
    tick: u64,
    to_notify: HashSet<EntityId>,
    flush_scheduled: bool,
    /// CX_GPUI_TIMINGS: when each request was made, and running totals.
    asked: HashMap<Key, Instant>,
    stats: Stats,
    skipped: u32,
}

#[derive(Default)]
struct Stats {
    n: u32,
    failed: u32,
    wait: Duration,
    engine: Duration,
    decode: Duration,
    total: Duration,
    max_total: Duration,
}

impl Global for Thumbs {}

/// The picture for `uri` at `size_px` (device pixels), or the closest one
/// already here while it is fetched. `viewer` is redrawn when it arrives.
pub fn get(uri: &str, version: Option<i64>, size_px: u32, viewer: EntityId, cx: &mut App) -> Option<Pic> {
    let key = Key { uri: uri.to_string(), size: size_px, version: version.unwrap_or(0) };
    let th = cx.default_global::<Thumbs>();
    th.tick += 1;
    let tick = th.tick;
    match th.map.get_mut(&key) {
        Some(State::Ready(pic, used)) => {
            *used = tick;
            return Some(pic.clone());
        }
        Some(State::Failed) => return None,
        Some(State::Queued(asked)) => {
            *asked = Instant::now();
            th.waiters.entry(key.clone()).or_default().insert(viewer);
        }
        Some(State::Loading) => {
            th.waiters.entry(key.clone()).or_default().insert(viewer);
        }
        None => {
            th.map.insert(key.clone(), State::Queued(Instant::now()));
            if crate::timings::enabled() {
                th.asked.insert(key.clone(), Instant::now());
            }
            th.waiters.entry(key.clone()).or_default().insert(viewer);
            th.queue.push(key.clone());
            if th.queue.len() > MAX_QUEUED {
                let old = th.queue.remove(0);
                th.map.remove(&old);
                th.waiters.remove(&old);
                th.asked.remove(&old);
            }
            pump(cx);
        }
    }
    // Meanwhile: whatever we have for this file (double-buffered).
    let th = cx.default_global::<Thumbs>();
    let prev = th.latest.get(uri)?.clone();
    match th.map.get_mut(&prev) {
        Some(State::Ready(pic, used)) => {
            *used = tick;
            Some(pic.clone())
        }
        _ => None,
    }
}

fn pump(cx: &mut App) {
    loop {
        let th = cx.default_global::<Thumbs>();
        if th.in_flight >= MAX_IN_FLIGHT {
            return;
        }
        // Newest first: what was just scrolled into view matters most.
        let Some(key) = th.queue.pop() else { return };
        // Not asked for since a while: scrolled away. Skip it; its viewers
        // redraw and ask again if they still show it.
        if matches!(th.map.get(&key), Some(State::Queued(asked)) if asked.elapsed() > STALE) {
            th.map.remove(&key);
            th.asked.remove(&key);
            if let Some(w) = th.waiters.remove(&key) {
                th.to_notify.extend(w);
            }
            th.skipped += 1;
            schedule_flush(cx);
            continue;
        }
        th.map.insert(key.clone(), State::Loading);
        th.in_flight += 1;
        let (uri, size) = (key.uri.clone(), key.size);
        let started = Instant::now();
        let svg = cx.svg_renderer();
        // Decoded on a worker before it's handed over: painting it is then
        // just a texture upload, in the frame it arrives.
        let fut = backend::run(cx, move |e| async move {
            let t = e.thumbnail(&uri, size).await.map_err(|_| ())?;
            let engine = started.elapsed();
            let (width, height) = (t.width, t.height);
            let image = crate::preview::load::decode(t.bytes, t.mime, svg).await.ok_or(())?;
            Ok::<_, ()>((Pic { image, width: width.max(1), height: height.max(1) }, engine))
        });
        cx.spawn(async move |cx| {
            let res = fut.await;
            cx.update(|cx| {
                if crate::timings::enabled() {
                    let th = cx.default_global::<Thumbs>();
                    if let Some(asked) = th.asked.remove(&key) {
                        let st = &mut th.stats;
                        st.n += 1;
                        st.failed += res.is_err() as u32;
                        let engine = res.as_ref().map(|r| r.1).unwrap_or_else(|_| started.elapsed());
                        st.engine += engine;
                        st.decode += started.elapsed().saturating_sub(engine);
                        st.wait += started.saturating_duration_since(asked);
                        let total = asked.elapsed();
                        st.total += total;
                        st.max_total = st.max_total.max(total);
                        if st.n % 25 == 0 {
                            let n = st.n;
                            crate::timings::log(format!(
                                "thumbs: {n} done ({} failed, {} scrolled away before their turn), avg queue {}ms, avg engine {}ms, avg decode {}ms, avg ask→ready {}ms, max {}ms, queued now {}",
                                st.failed,
                                th.skipped,
                                crate::timings::ms(st.wait / n),
                                crate::timings::ms(st.engine / n),
                                crate::timings::ms(st.decode / n),
                                crate::timings::ms(st.total / n),
                                crate::timings::ms(st.max_total),
                                th.queue.len()
                            ));
                        }
                    }
                }
                finish(key, res.map(|r| r.0), cx)
            });
        })
        .detach();
    }
}

fn finish(key: Key, res: Result<Pic, ()>, cx: &mut App) {
    let th = cx.default_global::<Thumbs>();
    th.in_flight = th.in_flight.saturating_sub(1);
    th.tick += 1;
    let tick = th.tick;
    let state = match res {
        Ok(pic) => {
            th.latest.insert(key.uri.clone(), key.clone());
            th.ready += 1;
            State::Ready(pic, tick)
        }
        _ => State::Failed,
    };
    // Dropped from the queue meanwhile? Keep the answer anyway: it's paid for.
    th.map.insert(key.clone(), state);
    if let Some(w) = th.waiters.remove(&key) {
        th.to_notify.extend(w);
    }
    evict(th);
    schedule_flush(cx);
    pump(cx);
}

/// Forget the least recently shown pictures past the limit. GPUI frees a
/// picture's texture once the last reference to it is gone.
fn evict(th: &mut Thumbs) {
    if th.ready <= MAX_READY + MAX_READY / 8 {
        return;
    }
    let mut ages: Vec<(u64, Key)> = th.map.iter().filter_map(|(k, s)| if let State::Ready(_, t) = s { Some((*t, k.clone())) } else { None }).collect();
    ages.sort_by_key(|(t, _)| *t);
    for (_, k) in ages.into_iter().take(th.ready.saturating_sub(MAX_READY)) {
        if let Some(State::Ready(..)) = th.map.remove(&k) {
            th.ready -= 1;
        }
        if th.latest.get(&k.uri) == Some(&k) {
            th.latest.remove(&k.uri);
        }
    }
    // Failures are cheap but shouldn't pile up forever.
    if th.map.len() > MAX_READY * 8 {
        th.map.retain(|_, s| !matches!(s, State::Failed));
    }
}

/// The best picture already here for `uri` (any size), without asking for
/// one: a stand-in while a larger one loads elsewhere (the preview pane,
/// Quick Look).
pub fn peek(uri: &str, version: Option<i64>, cx: &App) -> Option<Pic> {
    let th = cx.try_global::<Thumbs>()?;
    let key = th.latest.get(uri)?;
    if key.version != version.unwrap_or(0) {
        return None;
    }
    match th.map.get(key) {
        Some(State::Ready(pic, _)) => Some(pic.clone()),
        _ => None,
    }
}

/// Redraw the views that waited, at most once a frame or so.
fn schedule_flush(cx: &mut App) {
    let th = cx.default_global::<Thumbs>();
    if th.flush_scheduled || th.to_notify.is_empty() {
        return;
    }
    th.flush_scheduled = true;
    cx.spawn(async move |cx| {
        cx.background_executor().timer(Duration::from_millis(24)).await;
        cx.update(|cx| {
            let th = cx.default_global::<Thumbs>();
            th.flush_scheduled = false;
            let ids: Vec<EntityId> = th.to_notify.drain().collect();
            for id in ids {
                cx.notify(id);
            }
        });
    })
    .detach();
}

/// How a picture fills its box.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Fit {
    /// Whole picture, letterboxed (icons, previews).
    Contain,
    /// Fill the square, cropping (the gallery's filmstrip).
    Cover,
}

/// A file's picture, `size` points square: a real thumbnail for media (and
/// anything the OS can render), the colored type icon otherwise.
#[allow(clippy::too_many_arguments)]
pub fn thumb(
    name: &str,
    is_dir: bool,
    executable: bool,
    modified: Option<i64>,
    uri: &str,
    size: f32,
    fit: Fit,
    icon_scale: f32,
    viewer: EntityId,
    window: &Window,
    cx: &mut App,
) -> AnyElement {
    let pic = if wanted(name, is_dir, uri) { get(uri, modified, bucket(size * window.scale_factor()), viewer, cx) } else { None };
    let frame = div().size(px(size)).flex_none().flex().items_center().justify_center();
    match pic {
        Some(p) => {
            let shadow = gpui::BoxShadow {
                color: gpui::hsla(0., 0., 0., 0.18),
                offset: gpui::point(px(0.), px(1.)),
                blur_radius: px(3.),
                spread_radius: px(0.),
                inset: false,
            };
            let picture = match fit {
                Fit::Cover => img(ImageSource::Render(p.image)).size(px(size)).object_fit(ObjectFit::Cover),
                Fit::Contain => {
                    // Shown at its own size at most, like max-width/max-height: 100%.
                    let scale = (size / p.width as f32).min(size / p.height as f32).min(1.);
                    img(ImageSource::Render(p.image)).w(px(p.width as f32 * scale)).h(px(p.height as f32 * scale)).object_fit(ObjectFit::Fill)
                }
            };
            // A hairline edge so white pages (text, PDFs) don't melt into a light
            // background or glare as a bare rectangle on a dark one.
            let edge = crate::theme::with_alpha(crate::theme::Theme::get(cx).text, 0.14);
            frame.child(picture.rounded(px(4.)).border_1().border_color(edge).shadow(vec![shadow])).into_any_element()
        }
        None => frame.child(file_icon(name, is_dir, executable, (size * icon_scale).round().max(8.), cx)).into_any_element(),
    }
}
