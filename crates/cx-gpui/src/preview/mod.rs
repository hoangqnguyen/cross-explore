//! Rendering a file for the preview pane and Quick Look: a port of
//! Preview.svelte and previewKinds.ts. A [`Loader`] follows the item on
//! show (waiting for the cursor to settle), fetches what the item's kind
//! needs from the engine (text, a thumbnail, a folder listing, media facts,
//! tags) and [`content`] draws it.

pub mod code;
pub mod markdown;

use crate::backend;
use crate::file_icon::file_icon;
use crate::format::{category_of, ext_of, Category};
use crate::icons::{icon, Icon};
use crate::settings::Settings;
use crate::sizes::Sizes;
use crate::theme::{with_alpha, Theme};
use crate::workspace::is_archive;
use code::CodeDoc;
use cx_core::Entry;
use cx_engine::ListEvent;
use cx_thumbs::MediaInfo;
use futures::future::LocalBoxFuture;
use futures::FutureExt;
use gpui::{
    div, img, prelude::*, px, AnyElement, App, Context, Entity, Image, ImageFormat, ObjectFit, ScrollHandle, StyledImage, Subscription, Task, UniformListScrollHandle,
};
use markdown::MdDoc;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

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
    Bytes(Arc<Image>),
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
    Poster(Arc<Image>),
    Listing(Arc<Vec<Entry>>),
    /// Loading failed (the message is shown in Quick Look).
    Failed(String),
    /// Nothing to load: show the file's icon.
    Icon,
}

/// Loads (and keeps) what one preview site shows. One per site: the pane
/// and Quick Look each hold their own.
pub struct Loader {
    key: String,
    uri: String,
    /// A way to preview picked for this item ("none" = icon only), from the pane's chooser.
    pub try_as: Option<String>,
    pub kind: Kind,
    pub content: Content,
    pub media: Option<MediaInfo>,
    pub tags: Vec<String>,
    task: Option<Task<()>>,
    pub scroll: ScrollHandle,
    pub code_scroll: UniformListScrollHandle,
    _sizes: Option<Subscription>,
}

fn image_format(mime: &str) -> ImageFormat {
    match mime {
        "image/jpeg" | "image/jpg" => ImageFormat::Jpeg,
        "image/gif" => ImageFormat::Gif,
        "image/webp" => ImageFormat::Webp,
        _ => ImageFormat::Png,
    }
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
            media: None,
            tags: vec![],
            task: None,
            scroll: ScrollHandle::new(),
            code_scroll: UniformListScrollHandle::new(),
            _sizes: sub,
        }
    }

    pub fn set_try_as(&mut self, a: Option<String>, cx: &mut Context<Self>) {
        self.try_as = a;
        self.key.clear();
        cx.notify();
    }

    /// Show `entry` at `uri`. Cheap when nothing changed; otherwise resets
    /// and loads after the preview delay (at once when `large`).
    pub fn want(&mut self, uri: &str, entry: &Entry, large: bool, cx: &mut Context<Self>) {
        if uri != self.uri {
            self.uri = uri.to_string();
            self.try_as = None;
        }
        let s = Settings::get(cx);
        let kind = kind_of(entry, self.try_as.as_deref(), cx);
        let key = format!(
            "{uri}|{:?}|{}|{kind:?}|{}|{}|{}|{}|{large}",
            entry.modified, entry.size, s.preview_text_kb, s.preview_markdown, s.preview_folders, s.show_hidden
        );
        if key == self.key {
            return;
        }
        self.key = key;
        self.kind = kind;
        self.media = None;
        self.tags = vec![];
        self.scroll = ScrollHandle::new();
        self.code_scroll = UniformListScrollHandle::new();
        let delay = if large { 0 } else { s.preview_delay_ms as u64 };
        let text_max = if large { 1024 * 1024 } else { s.preview_text_kb.max(1) as usize * 1024 };
        let markdown = s.preview_markdown;
        let folders = s.preview_folders;
        let show_hidden = s.show_hidden;
        let ext = ext_of(&entry.name);
        let local = local_path(uri);

        // A local image Quick Look can draw itself, at full size.
        if large && kind == Kind::Image && local.is_some() && gpui::Img::extensions().contains(&ext.as_str()) {
            self.content = Content::Image(Pic::Path(local.clone().unwrap()));
        } else {
            self.content = match kind {
                Kind::Audio | Kind::Other => Content::Icon,
                Kind::Folder | Kind::Archive if !folders => Content::Icon,
                _ => Content::Pending,
            };
        }
        let needs_content = matches!(self.content, Content::Pending);
        let wants_media = kind == Kind::Image;
        let name = entry.name.clone();
        let uri = uri.to_string();
        self.task = Some(cx.spawn(async move |this, cx| {
            if delay > 0 {
                cx.background_executor().timer(Duration::from_millis(delay)).await;
            }
            let (content_fut, media_fut, tags_fut) = cx.update(|cx| {
                let content_fut: Option<LocalBoxFuture<'static, Content>> =
                    needs_content.then(|| load(kind, uri.clone(), name, ext, text_max, markdown, show_hidden, large, cx));
                let u = uri.clone();
                let media_fut = wants_media.then(|| backend::run(cx, move |e| async move { e.media_info(&u).await.ok() }).boxed_local());
                let u = uri.clone();
                let tags_fut = (!large).then(|| backend::blocking(cx, move |e| e.tags.get(&u)).boxed_local());
                (content_fut, media_fut, tags_fut)
            });
            if let Some(f) = tags_fut {
                let tags = f.await;
                let _ = this.update(cx, |l, cx| {
                    l.tags = tags;
                    cx.notify();
                });
            }
            if let Some(f) = content_fut {
                let c = f.await;
                let _ = this.update(cx, |l, cx| {
                    l.content = c;
                    cx.notify();
                });
            }
            if let Some(f) = media_fut {
                let m = f.await;
                let _ = this.update(cx, |l, cx| {
                    l.media = m;
                    cx.notify();
                });
            }
        }));
    }
}

/// A local path for a `file://` URI.
pub fn local_path(uri: &str) -> Option<PathBuf> {
    uri.starts_with("file://").then(|| PathBuf::from(crate::format::uri_to_path(uri)))
}

#[allow(clippy::too_many_arguments)]
fn load(kind: Kind, uri: String, name: String, ext: String, text_max: usize, markdown: bool, show_hidden: bool, large: bool, cx: &App) -> LocalBoxFuture<'static, Content> {
    match kind {
        Kind::Text | Kind::Html => {
            let is_md = markdown && kind == Kind::Text && (ext == "md" || ext == "markdown");
            backend::run(cx, move |e| async move {
                match e.preview_text(&uri, text_max).await {
                    Ok(t) if is_md => Content::Markdown(Arc::new(markdown::parse(&t.text)), t.truncated),
                    Ok(t) => {
                        let lang = if !ext.is_empty() { ext } else { t.language.clone().unwrap_or_else(|| name.to_lowercase()) };
                        Content::Code(Arc::new(code::build(&t.text, &lang)), t.truncated)
                    }
                    Err(_) => Content::Failed("No preview available".into()),
                }
            })
            .boxed_local()
        }
        Kind::Folder | Kind::Archive => {
            let target = if kind == Kind::Archive { format!("archive://{uri}!/") } else { uri };
            backend::run(cx, move |e| async move {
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
                Content::Listing(Arc::new(list))
            })
            .boxed_local()
        }
        Kind::Image | Kind::Video | Kind::Pdf | Kind::Office | Kind::Font => {
            let size = if large { 2048 } else { 640 };
            backend::run(cx, move |e| async move {
                match e.thumbnail(&uri, size).await {
                    Ok(t) => {
                        let img = Arc::new(Image::from_bytes(image_format(t.mime), t.bytes));
                        if kind == Kind::Image {
                            Content::Image(Pic::Bytes(img))
                        } else {
                            Content::Poster(img)
                        }
                    }
                    Err(err) if kind == Kind::Image => Content::Failed(backend::error_text(&err)),
                    Err(_) => Content::Icon,
                }
            })
            .boxed_local()
        }
        Kind::Audio | Kind::Other => async { Content::Icon }.boxed_local(),
    }
}

/// Whether the way shown is one the user picked (not the file type's own).
pub fn picked(kind: Kind, e: &Entry) -> bool {
    kind != Kind::Other && kind != builtin_kind(e)
}

fn pic_element(p: &Pic) -> gpui::Img {
    match p {
        Pic::Bytes(i) => img(i.clone()),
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
    let inner: AnyElement = match (&l.content, kind) {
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
            .child(markdown::view(if large { "ql-md" } else { "pane-md" }, doc.clone(), &l.scroll, cx))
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
    div().relative().size_full().min_h_0().flex().items_center().justify_center().overflow_hidden().child(inner).into_any_element()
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
