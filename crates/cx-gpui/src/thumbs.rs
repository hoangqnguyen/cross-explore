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
use gpui::{div, img, prelude::*, px, AnyElement, App, EntityId, Global, Image, ImageFormat, ImageSource, ObjectFit, Window};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

/// Thumbnails come in a few fixed sizes, scaled down to fit: zooming the
/// icons in 10% steps then reuses cached pictures instead of making every
/// visible one again at each step.
const SIZES: [u32; 11] = [32, 48, 64, 96, 128, 192, 256, 384, 512, 768, 1024];
/// Pictures kept in memory.
const MAX_READY: usize = 600;
/// Requests waiting for a slot; older ones are dropped (the view asks again
/// if it still shows them).
const MAX_QUEUED: usize = 256;
const MAX_IN_FLIGHT: usize = 6;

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
    pub image: Arc<Image>,
    pub width: u32,
    pub height: u32,
}

enum State {
    Queued,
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
        Some(State::Queued) | Some(State::Loading) => {
            th.waiters.entry(key.clone()).or_default().insert(viewer);
        }
        None => {
            th.map.insert(key.clone(), State::Queued);
            th.waiters.entry(key.clone()).or_default().insert(viewer);
            th.queue.push(key.clone());
            if th.queue.len() > MAX_QUEUED {
                let old = th.queue.remove(0);
                th.map.remove(&old);
                th.waiters.remove(&old);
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
        th.map.insert(key.clone(), State::Loading);
        th.in_flight += 1;
        let (uri, size) = (key.uri.clone(), key.size);
        let fut = backend::run(cx, move |e| async move {
            e.thumbnail(&uri, size).await.map(|t| (t.bytes, t.mime, t.width, t.height)).map_err(|_| ())
        });
        cx.spawn(async move |cx| {
            let res = fut.await;
            cx.update(|cx| finish(key, res, cx));
        })
        .detach();
    }
}

fn finish(key: Key, res: Result<(Vec<u8>, &'static str, u32, u32), ()>, cx: &mut App) {
    let th = cx.default_global::<Thumbs>();
    th.in_flight = th.in_flight.saturating_sub(1);
    th.tick += 1;
    let tick = th.tick;
    let state = match res {
        Ok((bytes, mime, width, height)) if !bytes.is_empty() => {
            let format = match mime {
                "image/jpeg" => ImageFormat::Jpeg,
                "image/webp" => ImageFormat::Webp,
                "image/gif" => ImageFormat::Gif,
                "image/bmp" => ImageFormat::Bmp,
                _ => ImageFormat::Png,
            };
            let pic = Pic { image: Arc::new(Image::from_bytes(format, bytes)), width: width.max(1), height: height.max(1) };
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
    let evicted = evict(th);
    for image in evicted {
        image.remove_asset(cx);
    }
    schedule_flush(cx);
    pump(cx);
}

/// Forget the least recently shown pictures past the limit.
fn evict(th: &mut Thumbs) -> Vec<Arc<Image>> {
    if th.ready <= MAX_READY + MAX_READY / 8 {
        return vec![];
    }
    let mut ages: Vec<(u64, Key)> = th.map.iter().filter_map(|(k, s)| if let State::Ready(_, t) = s { Some((*t, k.clone())) } else { None }).collect();
    ages.sort_by_key(|(t, _)| *t);
    let mut out = vec![];
    for (_, k) in ages.into_iter().take(th.ready.saturating_sub(MAX_READY)) {
        if let Some(State::Ready(pic, _)) = th.map.remove(&k) {
            out.push(pic.image);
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
    out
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
                Fit::Cover => img(ImageSource::Image(p.image)).size(px(size)).object_fit(ObjectFit::Cover),
                Fit::Contain => {
                    // Shown at its own size at most, like max-width/max-height: 100%.
                    let scale = (size / p.width as f32).min(size / p.height as f32).min(1.);
                    img(ImageSource::Image(p.image)).w(px(p.width as f32 * scale)).h(px(p.height as f32 * scale)).object_fit(ObjectFit::Fill)
                }
            };
            frame.child(picture.rounded(px(4.)).shadow(vec![shadow])).into_any_element()
        }
        None => frame.child(file_icon(name, is_dir, executable, (size * icon_scale).round().max(8.), cx)).into_any_element(),
    }
}
