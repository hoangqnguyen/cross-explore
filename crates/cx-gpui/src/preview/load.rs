//! Fetching what a preview shows, and keeping it: every load goes through a
//! memory cache keyed by the item (URI, modification time, size) and the
//! settings that shape it, so going back to an item, or to one that was
//! fetched ahead (the cursor's neighbors), paints in the same frame.
//! Pictures arrive decoded (on a worker, never on the UI thread), so they
//! paint at once instead of one frame (and a blank) later.

use super::{code, markdown, Content, Kind, Pic};
use crate::backend;
use crate::format::ext_of;
use crate::settings::Settings;
use cx_core::Entry;
use cx_engine::ListEvent;
use cx_thumbs::MediaInfo;
use futures::future::{LocalBoxFuture, Shared};
use futures::FutureExt;
use gpui::{App, Global, Image, ImageFormat, RenderImage};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Decoded pictures and documents kept in memory (estimated bytes)…
const CACHE_BYTES: usize = 320 << 20;
/// …and at most this many items.
const CACHE_ITEMS: usize = 400;

/// Picture sizes asked of the engine (device pixels, longest side). The
/// pane is at most 600 points wide and 220 high; Quick Look covers most of
/// the window (the engine makes 2048 at most).
pub const PANE_PX: u32 = 640;
pub const LARGE_PX: u32 = 2048;

/// What one load produced, and what it cost.
#[derive(Clone)]
pub struct Loaded {
    pub content: Content,
    pub media: Option<MediaInfo>,
    /// Time in the engine (reading, thumbnailing, listing).
    pub engine: Duration,
    /// Time decoding a picture, or parsing / highlighting text.
    pub decode: Duration,
}

/// Everything a load depends on; `key` names it in the cache.
#[derive(Clone)]
pub struct Spec {
    pub key: String,
    pub kind: Kind,
    pub uri: String,
    name: String,
    ext: String,
    text_max: usize,
    markdown: bool,
    folders: bool,
    show_hidden: bool,
    pub large: bool,
}

impl Spec {
    pub fn new(uri: &str, entry: &Entry, try_as: Option<&str>, large: bool, cx: &App) -> Spec {
        let s = Settings::get(cx);
        let kind = super::kind_of(entry, try_as, cx);
        let text_max = if large { 1024 * 1024 } else { s.preview_text_kb.max(1) as usize * 1024 };
        // Only what shapes this kind of preview, so Quick Look and the pane
        // can borrow each other's pictures (see `sibling_key`).
        let shape = match kind {
            Kind::Text | Kind::Html => format!("{text_max}|{}", s.preview_markdown),
            Kind::Folder | Kind::Archive => format!("{}|{}", s.preview_folders, s.show_hidden),
            _ => String::new(),
        };
        let key = format!("{uri}|{:?}|{}|{kind:?}|{shape}|{large}", entry.modified, entry.size);
        Spec {
            key,
            kind,
            uri: uri.to_string(),
            name: entry.name.clone(),
            ext: ext_of(&entry.name),
            text_max,
            markdown: s.preview_markdown,
            folders: s.preview_folders,
            show_hidden: s.show_hidden,
            large,
        }
    }

    /// The same item as the other preview site would load it (Quick Look ↔ pane).
    pub fn sibling_key(&self) -> String {
        let own = format!("|{}", self.large);
        format!("{}|{}", self.key.strip_suffix(&own).unwrap_or(&self.key), !self.large)
    }

    /// Content known without loading anything, if any.
    pub fn immediate(&self) -> Option<Content> {
        match self.kind {
            Kind::Audio | Kind::Other => Some(Content::Icon),
            Kind::Folder | Kind::Archive if !self.folders => Some(Content::Icon),
            _ => None,
        }
    }
}

type Fetch = Shared<LocalBoxFuture<'static, Loaded>>;

struct Slot {
    loaded: Loaded,
    cost: usize,
    used: u64,
}

#[derive(Default)]
struct Cache {
    map: HashMap<String, Slot>,
    inflight: HashMap<String, Fetch>,
    bytes: usize,
    tick: u64,
}

impl Global for Cache {}

/// Rough memory held by a loaded item.
fn cost(l: &Loaded) -> usize {
    let pic = |i: &Arc<RenderImage>| {
        let s = i.size(0);
        (s.width.0.max(0) as usize) * (s.height.0.max(0) as usize) * 4
    };
    256 + match &l.content {
        Content::Image(Pic::Ready(i)) | Content::Poster(i) => pic(i),
        Content::Code(d, _) => d.lines.iter().map(|l| l.text.len() + l.toks.len() * 24 + 48).sum(),
        Content::Markdown(d, _) => d.cost(),
        Content::Listing(v) => v.len() * 160,
        _ => 0,
    }
}

/// A cached load, if there is one (and mark it recently used).
pub fn cached(key: &str, cx: &mut App) -> Option<Loaded> {
    let c = cx.default_global::<Cache>();
    c.tick += 1;
    let tick = c.tick;
    let slot = c.map.get_mut(key)?;
    slot.used = tick;
    Some(slot.loaded.clone())
}

/// Whether a load is cached or under way.
pub fn known(key: &str, cx: &mut App) -> bool {
    let c = cx.default_global::<Cache>();
    c.map.contains_key(key) || c.inflight.contains_key(key)
}

fn insert(key: String, loaded: Loaded, cx: &mut App) {
    let c = cx.default_global::<Cache>();
    c.inflight.remove(&key);
    // Waiting for the cursor to settle is not a result; neither is a load
    // that failed for a reason that may pass (the next look tries again).
    if matches!(loaded.content, Content::Pending | Content::Failed(_)) || crate::timings::no_cache() {
        return;
    }
    c.tick += 1;
    let cost = cost(&loaded);
    if let Some(old) = c.map.insert(key, Slot { loaded, cost, used: c.tick }) {
        c.bytes -= old.cost;
    }
    c.bytes += cost;
    if c.bytes > CACHE_BYTES || c.map.len() > CACHE_ITEMS {
        let mut order: Vec<(u64, String)> = c.map.iter().map(|(k, s)| (s.used, k.clone())).collect();
        order.sort_unstable();
        for (_, k) in order {
            if c.bytes <= CACHE_BYTES * 9 / 10 && c.map.len() <= CACHE_ITEMS * 9 / 10 {
                break;
            }
            // Dropping the last reference to a picture lets GPUI free its texture.
            if let Some(s) = c.map.remove(&k) {
                c.bytes -= s.cost;
            }
        }
    }
}

/// Start (or join) the load for `spec`. It runs to the end and lands in
/// the cache even if nobody waits for it any more.
pub fn fetch(spec: &Spec, cx: &mut App) -> Fetch {
    if let Some(l) = cached(&spec.key, cx) {
        return futures::future::ready(l).boxed_local().shared();
    }
    if let Some(f) = cx.default_global::<Cache>().inflight.get(&spec.key) {
        return f.clone();
    }
    let fut = load(spec.clone(), cx).shared();
    cx.default_global::<Cache>().inflight.insert(spec.key.clone(), fut.clone());
    let (key, f) = (spec.key.clone(), fut.clone());
    cx.spawn(async move |cx| {
        let loaded = f.await;
        cx.update(|cx| insert(key, loaded, cx));
    })
    .detach();
    fut
}

fn image_format(mime: &str) -> ImageFormat {
    match mime {
        "image/jpeg" | "image/jpg" => ImageFormat::Jpeg,
        "image/gif" => ImageFormat::Gif,
        "image/webp" => ImageFormat::Webp,
        "image/bmp" => ImageFormat::Bmp,
        _ => ImageFormat::Png,
    }
}

/// Decode encoded picture bytes into what GPUI paints (BGRA pixels), on
/// the runtime's blocking pool.
pub async fn decode(bytes: Vec<u8>, mime: &'static str, svg: gpui::SvgRenderer) -> Option<Arc<RenderImage>> {
    tokio::task::spawn_blocking(move || Image::from_bytes(image_format(mime), bytes).to_image_data(svg).ok()).await.ok().flatten()
}

fn load(spec: Spec, cx: &App) -> LocalBoxFuture<'static, Loaded> {
    let Spec { kind, uri, name, ext, text_max, markdown, show_hidden, large, .. } = spec;
    let wants_media = kind == Kind::Image;
    let media_fut = {
        let u = uri.clone();
        backend::run(cx, move |e| async move {
            if wants_media {
                e.media_info(&u).await.ok()
            } else {
                None
            }
        })
    };
    let svg = cx.svg_renderer();
    let content_fut = backend::run(cx, move |e| async move {
        let t0 = Instant::now();
        match kind {
            Kind::Text | Kind::Html => {
                let is_md = markdown && kind == Kind::Text && (ext == "md" || ext == "markdown");
                match e.preview_text(&uri, text_max).await {
                    Ok(t) => {
                        let engine = t0.elapsed();
                        let t1 = Instant::now();
                        // Parsing and highlighting are CPU work: off the async workers.
                        let c = tokio::task::spawn_blocking(move || {
                            if is_md {
                                Content::Markdown(Arc::new(markdown::parse(&t.text)), t.truncated)
                            } else {
                                let lang = if !ext.is_empty() { ext } else { t.language.clone().unwrap_or_else(|| name.to_lowercase()) };
                                Content::Code(Arc::new(code::build(&t.text, &lang)), t.truncated)
                            }
                        })
                        .await
                        .unwrap_or_else(|_| Content::Failed("No preview available".into()));
                        (c, engine, t1.elapsed())
                    }
                    Err(_) => (Content::Failed("No preview available".into()), t0.elapsed(), Duration::ZERO),
                }
            }
            Kind::Folder | Kind::Archive => {
                let target = if kind == Kind::Archive { format!("archive://{uri}!/") } else { uri };
                let mut list: Vec<Entry> = Vec::new();
                let r = e
                    .list_dir(&target, |ev| {
                        if let ListEvent::Batch { entries } = ev {
                            list.extend(entries.into_iter().filter(|x| show_hidden || !x.hidden));
                        }
                        true
                    })
                    .await;
                if r.is_err() {
                    list.clear();
                }
                list.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
                (Content::Listing(Arc::new(list)), t0.elapsed(), Duration::ZERO)
            }
            Kind::Image | Kind::Video | Kind::Pdf | Kind::Office | Kind::Font => {
                // An animated GIF in Quick Look plays: GPUI decodes every frame itself.
                if large && kind == Kind::Image && ext == "gif" {
                    if let Some(p) = super::local_path(&uri) {
                        return (Content::Image(Pic::Path(p)), Duration::ZERO, Duration::ZERO);
                    }
                }
                let size = if large { LARGE_PX } else { PANE_PX };
                match e.thumbnail(&uri, size).await {
                    Ok(t) => {
                        let engine = t0.elapsed();
                        let t1 = Instant::now();
                        let pic = decode(t.bytes, t.mime, svg).await;
                        let dec = t1.elapsed();
                        let c = match pic {
                            Some(p) if kind == Kind::Image => Content::Image(Pic::Ready(p)),
                            Some(p) => Content::Poster(p),
                            None if kind == Kind::Image => Content::Failed("This picture can't be shown".into()),
                            None => Content::Icon,
                        };
                        (c, engine, dec)
                    }
                    Err(err) if kind == Kind::Image => (Content::Failed(backend::error_text(&err)), t0.elapsed(), Duration::ZERO),
                    Err(_) => (Content::Icon, t0.elapsed(), Duration::ZERO),
                }
            }
            Kind::Audio | Kind::Other => (Content::Icon, Duration::ZERO, Duration::ZERO),
        }
    });
    async move {
        let ((content, engine, decode), media) = futures::join!(content_fut, media_fut);
        Loaded { content, media, engine, decode }
    }
    .boxed_local()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(key: &str, large: bool) -> Spec {
        Spec {
            key: key.into(),
            kind: Kind::Image,
            uri: "file:///a.jpg".into(),
            name: "a.jpg".into(),
            ext: "jpg".into(),
            text_max: 0,
            markdown: true,
            folders: true,
            show_hidden: false,
            large,
        }
    }

    #[test]
    fn quick_look_and_pane_find_each_others_pictures() {
        assert_eq!(spec("file:///a.jpg|Some(1)|5|Image||true", true).sibling_key(), "file:///a.jpg|Some(1)|5|Image||false");
        assert_eq!(spec("file:///a.jpg|Some(1)|5|Image||false", false).sibling_key(), "file:///a.jpg|Some(1)|5|Image||true");
    }

    #[test]
    fn only_loadable_kinds_load() {
        let mut s = spec("k", false);
        assert!(s.immediate().is_none());
        s.kind = Kind::Audio;
        assert!(matches!(s.immediate(), Some(Content::Icon)));
        s.kind = Kind::Folder;
        assert!(s.immediate().is_none());
        s.folders = false;
        assert!(matches!(s.immediate(), Some(Content::Icon)));
    }
}
