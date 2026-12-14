//! Rendering a file for the preview pane and Quick Look: a port of
//! Preview.svelte and previewKinds.ts. A [`Loader`] follows the item on
//! show, gets what the item's kind needs (text, a picture, a folder
//! listing, media facts) through the cache in [`load`], loads the
//! neighbors ahead, and [`content`] draws it.

pub mod code;
pub mod load;
pub mod markdown;

use crate::backend;
use crate::file_icon::file_icon;
use crate::format::{category_of, ext_of, Category};
use crate::icons::{icon, Icon};
use crate::settings::Settings;
use crate::sizes::Sizes;
use crate::theme::{with_alpha, Theme};
use crate::timings::{self, Trace};
use crate::workspace::is_archive;
use code::CodeDoc;
use cx_core::Entry;
use cx_thumbs::MediaInfo;
use gpui::{
    div, img, prelude::*, px, AnyElement, App, Context, Entity, ObjectFit, RenderImage, ScrollHandle, StyledImage, Subscription, Task, UniformListScrollHandle,
};
use load::{Loaded, Spec};
use markdown::MdDoc;
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How a file is previewed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Text,
    Html,
    Image,
    Video,
    Audio,
    Pdf,
    Font,
    Office,
    Folder,
    Archive,
    Other,
}

/// The ways the user can pick for a file type we don't know: (settings key, label).
pub const PREVIEW_AS: &[(&str, &str)] = &[("text", "Text"), ("image", "Image"), ("video", "Video"), ("audio", "Audio"), ("pdf", "PDF"), ("font", "Font"), ("html", "Web page")];

pub fn preview_label(key: &str) -> &str {
    PREVIEW_AS.iter().find(|(k, _)| *k == key).map(|(_, l)| *l).unwrap_or(key)
}

impl Kind {
    pub fn from_key(k: &str) -> Option<Kind> {
        Some(match k {
            "text" => Kind::Text,
            "image" => Kind::Image,
            "video" => Kind::Video,
            "audio" => Kind::Audio,
            "pdf" => Kind::Pdf,
            "font" => Kind::Font,
            "html" => Kind::Html,
            _ => return None,
        })
    }

    pub fn key(self) -> Option<&'static str> {
        Some(match self {
            Kind::Text => "text",
            Kind::Image => "image",
            Kind::Video => "video",
            Kind::Audio => "audio",
            Kind::Pdf => "pdf",
            Kind::Font => "font",
            Kind::Html => "html",
            _ => return None,
        })
    }
}

const HTML_EXTS: &[&str] = &["html", "htm"];
const TEXT_EXTS: &str = "txt md markdown log csv tsv json yaml yml toml xml ini cfg conf env sh zsh bash ps1 bat js mjs cjs ts tsx jsx rs go py rb java kt swift c h cc cpp hpp cs php lua dart scala svelte vue css scss sql gradle gitignore dockerfile makefile";
const OFFICE_EXTS: &str = "docx docm dotx dotm doc xlsx xlsm xltx xlsb xls ods pptx pptm potx ppsx ppt odt ott odp otp rtf csv tsv";

/// What the file's type alone calls for.
pub fn builtin_kind(e: &Entry) -> Kind {
    if e.is_dir {
        return Kind::Folder;
    }
    if is_archive(&e.name) {
        return Kind::Archive;
    }
    let ext = ext_of(&e.name);
    match category_of(&e.name, false) {
        Category::Image => return Kind::Image,
        Category::Video => return Kind::Video,
        Category::Audio => return Kind::Audio,
        Category::Pdf => return Kind::Pdf,
        Category::Font => return Kind::Font,
        _ => {}
    }
    if HTML_EXTS.contains(&ext.as_str()) {
        return Kind::Html;
    }
    if OFFICE_EXTS.split(' ').any(|x| x == ext) {
        return Kind::Office;
    }
    let cat = category_of(&e.name, false);
    if TEXT_EXTS.split(' ').any(|x| x == ext) || matches!(cat, Category::Code | Category::Text) || ext.is_empty() {
        return Kind::Text;
    }
    Kind::Other
}

/// The way remembered for the file's extension, if any (a settings key).
pub fn remembered_as(e: &Entry, cx: &App) -> Option<String> {
    let ext = ext_of(&e.name);
    if e.is_dir || ext.is_empty() {
        return None;
    }
    Settings::get(cx).preview_as.get(&ext).filter(|k| Kind::from_key(k).is_some()).cloned()
}

/// How to preview: `try_as` (picked for this look; "none" = just the icon),
/// else the way remembered for the extension, else by type.
pub fn kind_of(e: &Entry, try_as: Option<&str>, cx: &App) -> Kind {
    if e.is_dir {
        return Kind::Folder;
    }
    if try_as == Some("none") {
        return Kind::Other;
    }
    try_as.and_then(Kind::from_key).or_else(|| remembered_as(e, cx).and_then(|k| Kind::from_key(&k))).unwrap_or_else(|| builtin_kind(e))
}

/// A picture to draw.
#[derive(Clone)]
pub enum Pic {
    /// Decoded already: paints in the frame it is shown.
    Ready(Arc<RenderImage>),
    /// A local file GPUI decodes itself (an animated GIF in Quick Look).
    Path(PathBuf),
}

/// What the loader has for the item.
#[derive(Clone)]
pub enum Content {
    /// Waiting for the cursor to settle, or loading.
    Pending,
    Code(Arc<CodeDoc>, bool),
    Markdown(Arc<MdDoc>, bool),
    Image(Pic),
    /// A still for a video, PDF, document or font (from the system's thumbnailer).
    Poster(Arc<RenderImage>),
    Listing(Arc<Vec<Entry>>),
    /// Loading failed (the message is shown in Quick Look).
    Failed(String),
    /// Nothing to load: show the file's icon.
    Icon,
}

/// How long the previous item's preview may stay up while the next one
/// loads (instead of flashing blank); after that the stage clears.
const KEEP_STALE: Duration = Duration::from_millis(250);

/// Loads (and keeps) what one preview site shows. One per site: the pane
/// and Quick Look each hold their own; what they load is shared through
/// the cache in [`load`].
pub struct Loader {
    key: String,
    uri: String,
    /// A way to preview picked for this item ("none" = icon only), from the pane's chooser.
    pub try_as: Option<String>,
    pub kind: Kind,
    pub content: Content,
    /// The kind `content` was made for: while the next item loads, the
    /// previous one's preview stays up a moment.
    shown_kind: Kind,
    /// `content` is the previous item's, or a smaller stand-in for this one.
    stale: bool,
    pub media: Option<MediaInfo>,
    pub tags: Vec<String>,
    task: Option<Task<()>>,
    tags_task: Option<Task<()>>,
    clear_task: Option<Task<()>>,
    prefetch_task: Option<Task<()>>,
    /// Items next to this one (URI and entry), loaded ahead once it is shown.
    neighbors: Vec<(String, Entry)>,
    /// When the item last changed: a cursor moving fast (a held arrow key)
    /// waits for it to settle before loading; a single step loads at once.
    last_change: Option<Instant>,
    pub scroll: ScrollHandle,
    pub code_scroll: UniformListScrollHandle,
    pub md_list: gpui::ListState,
    _sizes: Option<Subscription>,
    trace: Rc<RefCell<Option<Trace>>>,
}

impl Loader {
    /// `watch_sizes`: re-render when folder sizes count up (the pane shows them).
    pub fn new(watch_sizes: bool, cx: &mut Context<Self>) -> Loader {
        let sub = watch_sizes.then(|| cx.observe(&Sizes::entity(cx), |_, _, cx| cx.notify()));
        Loader {
            key: String::new(),
            uri: String::new(),
            try_as: None,
            kind: Kind::Other,
            content: Content::Icon,
            shown_kind: Kind::Other,
            stale: false,
            media: None,
            tags: vec![],
            task: None,
            tags_task: None,
            clear_task: None,
            prefetch_task: None,
            neighbors: vec![],
            last_change: None,
            scroll: ScrollHandle::new(),
            code_scroll: UniformListScrollHandle::new(),
            md_list: gpui::ListState::new(0, gpui::ListAlignment::Top, px(0.)),
            _sizes: sub,
            trace: Default::default(),
        }
    }

    pub fn set_try_as(&mut self, a: Option<String>, cx: &mut Context<Self>) {
        self.try_as = a;
        self.key.clear();
        cx.notify();
    }

    /// Show `entry` at `uri`, and load `neighbors` (the items around it)
    /// ahead once it is up. Cheap when nothing changed. A cached preview
    /// shows at once; otherwise it loads at once if the cursor was resting,
    /// after the preview delay if it is moving fast (`large`: never waits).
    pub fn want(&mut self, uri: &str, entry: &Entry, neighbors: Vec<(String, Entry)>, large: bool, cx: &mut Context<Self>) {
        if uri != self.uri {
            self.uri = uri.to_string();
            self.try_as = None;
        }
        self.neighbors = neighbors;
        let spec = Spec::new(uri, entry, self.try_as.as_deref(), large, cx);
        if spec.key == self.key {
            return;
        }
        let now = Instant::now();
        let delay = Duration::from_millis(if large { 0 } else { Settings::get(cx).preview_delay_ms as u64 });
        let settled = self.last_change.is_none_or(|t| now.duration_since(t) >= delay);
        self.last_change = Some(now);
        self.key = spec.key.clone();
        self.kind = spec.kind;
        self.media = None;
        self.tags = vec![];
        self.task = None;
        self.clear_task = None;
        self.prefetch_task = None;
        if timings::enabled() {
            *self.trace.borrow_mut() = Some(Trace::new(format!("{}{} ({:?})", if large { "QL " } else { "" }, entry.name, spec.kind)));
        }

        // Tags (the pane lists them): their own small query, not in the way.
        self.tags_task = (!large).then(|| {
            let u = uri.to_string();
            let f = backend::blocking(cx, move |e| e.tags.get(&u));
            cx.spawn(async move |this, cx| {
                let tags = f.await;
                let _ = this.update(cx, |l, cx| {
                    if l.tags != tags {
                        l.tags = tags;
                        cx.notify();
                    }
                });
            })
        });

        if let Some(c) = spec.immediate() {
            self.show(Loaded { content: c, media: None, engine: Duration::ZERO, decode: Duration::ZERO }, spec.kind, cx);
            self.note("immediate");
            self.start_prefetch(large, cx);
            return;
        }
        if let Some(l) = load::cached(&spec.key, cx) {
            self.show(l, spec.kind, cx);
            self.note("cache");
            self.start_prefetch(large, cx);
            return;
        }

        // Meanwhile: a smaller picture of this item if one is around (the
        // other preview site's, or the icon view's thumbnail), else the
        // previous item's preview for a moment.
        let stand_in = load::cached(&spec.sibling_key(), cx)
            .and_then(|l| l.content.picture())
            .or_else(|| matches!(spec.kind, Kind::Image | Kind::Video | Kind::Pdf | Kind::Office | Kind::Font).then(|| crate::thumbs::peek(uri, entry.modified, cx).map(|p| p.image)).flatten());
        match stand_in {
            Some(p) => {
                self.content = if spec.kind == Kind::Image { Content::Image(Pic::Ready(p)) } else { Content::Poster(p) };
                self.shown_kind = spec.kind;
                self.stale = true;
            }
            None if matches!(self.content, Content::Pending) => {}
            None => {
                self.stale = true;
                self.clear_task = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(KEEP_STALE).await;
                    let _ = this.update(cx, |l, cx| {
                        if l.stale {
                            l.content = Content::Pending;
                            l.shown_kind = l.kind;
                            cx.notify();
                        }
                    });
                }));
            }
        }

        let wait = if settled { Duration::ZERO } else { delay };
        let trace = self.trace.clone();
        let kind = spec.kind;
        self.task = Some(cx.spawn(async move |this, cx| {
            if !wait.is_zero() {
                cx.background_executor().timer(wait).await;
                if let Some(t) = trace.borrow_mut().as_mut() {
                    t.stage("delay");
                }
            }
            let fut = cx.update(|cx| load::fetch(&spec, cx));
            let loaded = fut.await;
            if let Some(t) = trace.borrow_mut().as_mut() {
                t.stage("fetch");
                t.note("engine", loaded.engine);
                t.note("decode", loaded.decode);
            }
            let _ = this.update(cx, |l, cx| {
                l.show(loaded, kind, cx);
                l.start_prefetch(large, cx);
            });
        }));
        cx.notify();
    }

    fn show(&mut self, l: Loaded, kind: Kind, cx: &mut Context<Self>) {
        self.content = l.content;
        self.shown_kind = kind;
        self.media = l.media;
        self.stale = false;
        self.clear_task = None;
        self.scroll = ScrollHandle::new();
        self.code_scroll = UniformListScrollHandle::new();
        if let Content::Markdown(doc, _) = &self.content {
            self.md_list = markdown::list_state(doc);
        }
        cx.notify();
    }

    fn note(&self, stage: &'static str) {
        if let Some(t) = self.trace.borrow_mut().as_mut() {
            t.stage(stage);
        }
    }

    /// Load the neighbors into the cache, one after another, so stepping to
    /// one shows it at once. Dropped (unstarted ones skipped) when the item changes.
    fn start_prefetch(&mut self, large: bool, cx: &mut Context<Self>) {
        if timings::no_cache() {
            return;
        }
        let specs: Vec<Spec> = self
            .neighbors
            .iter()
            .take(if large { 2 } else { 4 })
            // Local files only: ahead of time, a remote picture would be a
            // download the user may never look at.
            .filter(|(u, _)| u.starts_with("file://"))
            .map(|(u, e)| Spec::new(u, e, None, large, cx))
            .filter(|s| s.immediate().is_none())
            .collect();
        if specs.is_empty() {
            return;
        }
        self.prefetch_task = Some(cx.spawn(async move |_, cx| {
            for spec in specs {
                let fut = cx.update(|cx| (!load::known(&spec.key, cx)).then(|| load::fetch(&spec, cx)));
                if let Some(f) = fut {
                    f.await;
                }
            }
        }));
    }
}

impl Content {
    /// The picture shown, if this is one.
    fn picture(&self) -> Option<Arc<RenderImage>> {
        match self {
            Content::Image(Pic::Ready(p)) | Content::Poster(p) => Some(p.clone()),
            _ => None,
        }
    }
}

/// The items around `index` in `rows`, nearest first, to load ahead.
pub fn neighbors(rows: &[crate::folder::ItemRef], index: Option<usize>, uri_of: impl Fn(&crate::folder::ItemRef) -> String) -> Vec<(String, Entry)> {
    let Some(i) = index else { return vec![] };
    [i as isize + 1, i as isize - 1, i as isize + 2, i as isize - 2]
        .into_iter()
        .filter_map(|j| usize::try_from(j).ok().and_then(|j| rows.get(j)))
        .map(|r| (uri_of(r), r.entry.clone()))
        .collect()
}

/// A local path for a `file://` URI.
pub fn local_path(uri: &str) -> Option<PathBuf> {
    uri.starts_with("file://").then(|| PathBuf::from(crate::format::uri_to_path(uri)))
}

/// Whether the way shown is one the user picked (not the file type's own).
pub fn picked(kind: Kind, e: &Entry) -> bool {
    kind != Kind::Other && kind != builtin_kind(e)
}

fn pic_element(p: &Pic) -> gpui::Img {
    match p {
        Pic::Ready(i) => img(i.clone()),
        Pic::Path(path) => img(path.clone()),
    }
}

fn fallback(e: &Entry, large: bool, msg: Option<String>, cx: &App) -> AnyElement {
    let t = *Theme::get(cx);
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(10.))
        .text_color(t.text3)
        .child(file_icon(&e.name, e.is_dir, e.executable, if large { 128. } else { 88. }, cx))
        .when_some(msg, |d, m| d.child(div().text_size(px(13.)).text_center().child(m)))
        .into_any_element()
}

/// The preview itself (the pane's stage, Quick Look's body).
pub fn content(loader: &Entity<Loader>, e: &Entry, uri: &str, large: bool, cx: &App) -> AnyElement {
    let t = *Theme::get(cx);
    let l = loader.read(cx);
    let kind = l.kind;
    let picked = picked(kind, e);
    let failed_msg = |err: &str| -> Option<String> {
        if picked {
            kind.key().map(|k| format!("This file doesn't open as {}.", preview_label(k)))
        } else if large {
            Some(err.to_string())
        } else {
            None
        }
    };
    let note = |truncated: bool| {
        truncated.then(|| {
            div()
                .absolute()
                .bottom(px(8.))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(div().px(px(8.)).rounded(px(4.)).bg(t.layer2).text_size(px(11.)).text_color(t.text3).child("Preview shows the beginning of the file"))
        })
    };
    let open_uri = uri.to_string();
    // Local videos and audio play right here where the platform has a player.
    let slot = if large { crate::video::Slot::QuickLook } else { crate::video::Slot::Pane };
    let autoplay = large && Settings::get(cx).preview_autoplay;
    // Remote ones stream through a local server, so they play without downloading first.
    let playable = (matches!(kind, Kind::Video | Kind::Audio) && crate::video::supported())
        .then(|| match local_path(uri) {
            Some(p) => Some(crate::video::Source::Path(p)),
            None if crate::stream::streamable(uri) => crate::stream::url_for_app(uri, &e.name, e.size, cx).map(crate::video::Source::Url),
            None => None,
        })
        .flatten();
    let inner: AnyElement = match (&l.content, l.shown_kind) {
        _ if kind == Kind::Video && playable.is_some() => div().size_full().child(crate::video::surface(slot, playable.clone().unwrap_or(crate::video::Source::Url(String::new())), autoplay)).into_any_element(),
        _ if kind == Kind::Audio && playable.is_some() => div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(20.))
            .w_full()
            .child(file_icon(&e.name, false, false, 96., cx))
            .child(div().w(px(if large { 420. } else { 240. })).max_w_full().h(px(40.)).child(crate::video::surface(slot, playable.clone().unwrap_or(crate::video::Source::Url(String::new())), autoplay)))
            .into_any_element(),
        (Content::Image(p), _) => {
            let (name, dir, exe) = (e.name.clone(), e.is_dir, e.executable);
            let big = large;
            let th = t;
            pic_element(p)
                .size_full()
                .object_fit(ObjectFit::Contain)
                .rounded(px(6.))
                .with_fallback(move || {
                    let size = if big { 128. } else { 88. };
                    div().size_full().flex().items_center().justify_center().child(img(crate::file_icon::icon_image(&name, dir, exe, size, &th)).size(px(size))).into_any_element()
                })
                .into_any_element()
        }
        (Content::Poster(i), Kind::Video) => div()
            .id("video-poster")
            .relative()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .on_click(move |_, _, cx| crate::opening::open_uri(open_uri.clone(), cx))
            .child(img(i.clone()).size_full().object_fit(ObjectFit::Contain).rounded(px(6.)))
            .child(
                div()
                    .absolute()
                    .size(px(if large { 64. } else { 44. }))
                    .rounded_full()
                    .bg(with_alpha(gpui::black(), 0.55))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(Icon::Play, px(if large { 28. } else { 20. }), gpui::white())),
            )
            .into_any_element(),
        (Content::Poster(i), _) => img(i.clone()).size_full().object_fit(ObjectFit::Contain).rounded(px(6.)).into_any_element(),
        (Content::Code(doc, truncated), _) => div()
            .relative()
            .size_full()
            .child(code::view(if large { "ql-code" } else { "pane-code" }, doc.clone(), &l.code_scroll, large, cx))
            .children(note(*truncated))
            .into_any_element(),
        (Content::Markdown(doc, truncated), _) => div()
            .relative()
            .size_full()
            .child(markdown::view(doc.clone(), &l.md_list, cx))
            .children(note(*truncated))
            .into_any_element(),
        (Content::Listing(list), _) => {
            let max = if large { 500 } else { 60 };
            div()
                .id(if large { "ql-listing" } else { "pane-listing" })
                .size_full()
                .overflow_y_scroll()
                .track_scroll(&l.scroll)
                .p(px(8.))
                .child(div().text_size(px(12.)).text_color(t.text3).px(px(4.)).pb(px(6.)).child(crate::format::plural(list.len(), "item", "items")))
                .children(list.iter().take(max).map(|c| {
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .h(px(24.))
                        .px(px(4.))
                        .text_size(px(12.5))
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .child(file_icon(&c.name, c.is_dir, c.executable, 16., cx))
                        .child(div().min_w_0().truncate().child(c.name.clone()))
                }))
                .into_any_element()
        }
        (Content::Pending, Kind::Office) => div().text_size(px(13.)).text_color(t.text3).child(format!("Rendering {}…", e.name)).into_any_element(),
        (Content::Pending, _) => div().into_any_element(),
        (Content::Failed(err), _) => fallback(e, large, failed_msg(err), cx),
        (Content::Icon, Kind::Audio) => {
            let u = uri.to_string();
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(20.))
                .w_full()
                .child(file_icon(&e.name, false, false, 96., cx))
                .child(
                    div()
                        .id("audio-play")
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .h(px(28.))
                        .px(px(12.))
                        .rounded_full()
                        .bg(t.layer2)
                        .border_1()
                        .border_color(t.stroke_strong)
                        .text_size(px(12.))
                        .cursor_pointer()
                        .hover(|s| s.bg(t.hover))
                        .on_click(move |_, _, cx| crate::opening::open_uri(u.clone(), cx))
                        .child(icon(Icon::Play, px(13.), t.text2))
                        .child("Play"),
                )
                .into_any_element()
        }
        (Content::Icon, _) => fallback(e, large, None, cx),
    };
    // CX_GPUI_TIMINGS: note when this item's preview (or a stand-in for it) first paints.
    let shown = !matches!(l.content, Content::Pending);
    let stale = l.stale;
    let trace = l.trace.clone();
    let watch = shown && trace.borrow().as_ref().is_some_and(|t| !t.painted);
    div()
        .relative()
        .size_full()
        .min_h_0()
        .flex()
        .items_center()
        .justify_center()
        .overflow_hidden()
        .child(inner)
        .when(watch, |d| {
            d.child(
                gpui::canvas(
                    |_, _, _| {},
                    move |_, _, _, _| {
                        if let Some(t) = trace.borrow_mut().as_mut() {
                            if stale {
                                t.interim("previous / smaller picture painted");
                            } else {
                                t.stage("paint");
                                t.finish("painted");
                            }
                        }
                    },
                )
                .absolute()
                .size_0(),
            )
        })
        .into_any_element()
}

/// Facts about a picture for the info list: (label, value).
pub fn media_rows(m: &MediaInfo) -> Vec<(&'static str, String)> {
    let mut out = vec![];
    if let (Some(w), Some(h)) = (m.width, m.height) {
        // EXIF orientations 5–8 turn the picture on its side.
        let (w, h) = if matches!(m.orientation, Some(5..=8)) { (h, w) } else { (w, h) };
        out.push(("Dimensions", format!("{w} × {h}")));
    }
    if let Some(d) = &m.date_taken {
        let shown = chrono::NaiveDateTime::parse_from_str(d, "%Y-%m-%dT%H:%M:%S").map(|t| t.format("%A, %B %-d, %Y at %-I:%M:%S %p").to_string()).unwrap_or_else(|_| d.clone());
        out.push(("Taken", shown));
    }
    let camera = match (&m.camera_make, &m.camera_model) {
        (Some(a), Some(b)) if b.starts_with(a.as_str()) => Some(b.clone()),
        (Some(a), Some(b)) => Some(format!("{a} {b}")),
        (None, Some(b)) => Some(b.clone()),
        (Some(a), None) => Some(a.clone()),
        _ => None,
    };
    if let Some(c) = camera {
        out.push(("Camera", c));
    }
    if let Some(l) = &m.lens_model {
        out.push(("Lens", l.clone()));
    }
    out
}
