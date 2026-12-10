//! File-type icons: a Windows 11 style folder; for files a page with a type
//! glyph (image, video, archive zipper, code…), Office-style letter tiles,
//! language badges, and app tiles for programs. A port of fileTypes.ts and
//! FileIcon.svelte: each icon is drawn as one SVG and cached as an image.

use crate::format::ext_of;
use crate::theme::Theme;
use gpui::{div, img, prelude::*, px, AnyElement, App, Image, ImageFormat, ImageSource, ObjectFit};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{Arc, LazyLock};

#[derive(Clone, Debug)]
enum Mark {
    Path { d: String, fill: bool, width: f32, knock: bool },
    Text { text: &'static str, size: f32, y: f32, weight: u32 },
}

#[derive(Clone, Debug)]
struct Badge {
    text: &'static str,
    bg: &'static str,
    fg: &'static str,
}

#[derive(Clone, Debug)]
struct Spec {
    tile: bool,
    color: &'static str,
    marks: Vec<Mark>,
    badge: Option<Badge>,
    tint: Option<&'static str>,
}

fn circ(cx: f32, cy: f32, r: f32) -> String {
    format!("M{} {}a{r} {r} 0 1 0 {} 0a{r} {r} 0 1 0 {} 0", cx - r, cy, 2. * r, -2. * r)
}
fn f(d: impl Into<String>) -> Mark {
    Mark::Path { d: d.into(), fill: true, width: 1.2, knock: false }
}
fn knock(d: impl Into<String>) -> Mark {
    Mark::Path { d: d.into(), fill: true, width: 1.2, knock: true }
}
fn s(d: impl Into<String>, width: f32) -> Mark {
    Mark::Path { d: d.into(), fill: false, width, knock: false }
}
fn t(text: &'static str, size: f32, y: f32, weight: u32) -> Mark {
    Mark::Text { text, size, y, weight }
}

struct Glyphs;
impl Glyphs {
    fn get(name: &str) -> Vec<Mark> {
        match name {
            "image" => vec![f("M7.3 18.6l3.1-3.9 2.1 2.5 1.6-1.9 2.8 3.3z"), f(circ(14.7, 11.9, 1.35))],
            "video" => vec![f("M7.4 11.6a1 1 0 0 1 1-1h7.2a1 1 0 0 1 1 1v6.3a1 1 0 0 1-1 1H8.4a1 1 0 0 1-1-1z"), knock("M10.9 12.6v4.3l3.4-2.15z")],
            "audio" => vec![s("M10.6 17.4v-6.2l5-1.1v5.9", 1.3), f(circ(9.4, 17.4, 1.3)), f(circ(14.4, 16., 1.3))],
            "zip" => vec![
                f("M11.1 3h1.6v1.4h-1.6zM12.7 4.4h1.6v1.4h-1.6zM11.1 5.8h1.6v1.4h-1.6zM12.7 7.2h1.6v1.4h-1.6zM11.1 8.6h1.6v1.4h-1.6z"),
                f("M10.7 10.8h3.8v4.6a.8.8 0 0 1-.8.8h-2.2a.8.8 0 0 1-.8-.8z"),
            ],
            "code" => vec![s("M10.2 11.4l-2.7 3.1 2.7 3.1M13.8 11.4l2.7 3.1-2.7 3.1M12.8 10.8l-1.6 7.4", 1.3)],
            "braces" => vec![s("M10.3 10.8c-1.3 0-1.3.8-1.3 1.8s-.2 1.9-1.3 1.9c1.1 0 1.3.9 1.3 1.9s0 1.8 1.3 1.8M13.7 10.8c1.3 0 1.3.8 1.3 1.8s.2 1.9 1.3 1.9c-1.1 0-1.3.9-1.3 1.9s0 1.8-1.3 1.8", 1.2)],
            "lines" => vec![s("M8 11h8M8 13.4h8M8 15.8h8M8 18.2h5", 1.1)],
            "markdown" => vec![s("M7.4 18.3v-6.6l2.3 3 2.3-3v6.6", 1.3), s("M15 11.7v6M13.3 16.2l1.7 2 1.7-2", 1.3)],
            "grid" => vec![s("M7.5 10.7h9v8h-9zM7.5 13.4h9M7.5 16h9M10.5 10.7v8", 1.1)],
            "font" => vec![t("Aa", 7.2, 17.6, 600)],
            "disc" => vec![s(circ(12., 14.6, 4.3), 1.3), f(circ(12., 14.6, 1.3))],
            "seal" => vec![f(circ(12., 13., 2.9)), f("M10.3 15.2l-1 4 2.7-1.4 2.7 1.4-1-4")],
            "key" => vec![s(circ(9.7, 14.6, 2.3), 1.3), s("M12 14.6h5M15.3 14.6v2.1M17 14.6v1.6", 1.3)],
            "model" => vec![
                s("M8.6 11.4l6.8 3.2M8.6 17.8l6.8-3.2M8.6 11.4v6.4", 1.),
                f(circ(8.6, 11.4, 1.4)),
                f(circ(8.6, 17.8, 1.4)),
                f(circ(15.4, 14.6, 1.6)),
            ],
            "database" => vec![s("M8 11.4c0-.9 1.8-1.5 4-1.5s4 .6 4 1.5-1.8 1.5-4 1.5-4-.6-4-1.5zM8 11.4v6.4c0 .9 1.8 1.5 4 1.5s4-.6 4-1.5v-6.4M8 14.6c0 .9 1.8 1.5 4 1.5s4-.6 4-1.5", 1.1)],
            "gear" => vec![
                s(circ(12., 14.6, 2.6), 1.3),
                s("M12 10.2v1.6M12 17.4v1.6M7.6 14.6h1.6M14.8 14.6h1.6M8.9 11.5l1.1 1.1M14 16.6l1.1 1.1M8.9 17.7l1.1-1.1M14 12.6l1.1-1.1", 1.3),
            ],
            "globe" => vec![s(format!("{}M7.8 14.6h8.4M12 10.4c-1.4 1.2-2 2.6-2 4.2s.6 3 2 4.2c1.4-1.2 2-2.6 2-4.2s-.6-3-2-4.2", circ(12., 14.6, 4.2)), 1.1)],
            "calendar" => vec![s("M7.5 11.4h9v7.3h-9z", 1.1), f("M7.5 11.4h9v2h-9z"), s("M9.7 10v2M14.3 10v2", 1.1)],
            "contact" => vec![f(circ(12., 12.6, 1.9)), f("M8.7 18.6a3.3 3.3 0 0 1 6.6 0z")],
            "mail" => vec![s("M7.5 11.6h9v6.6h-9zM7.5 11.9l4.5 3.4 4.5-3.4", 1.1)],
            "link" => vec![s("M11 16.2l-.9.9a1.9 1.9 0 0 1-2.7-2.7l1.3-1.3a1.9 1.9 0 0 1 2.7 0M13 13l.9-.9a1.9 1.9 0 0 1 2.7 2.7l-1.3 1.3a1.9 1.9 0 0 1-2.7 0M10.6 15.8l2.8-2.8", 1.2)],
            "cube" => vec![s("M12 10.3l4.1 2.3v4.6L12 19.5l-4.1-2.3v-4.6zM7.9 12.6l4.1 2.3 4.1-2.3M12 14.9v4.6", 1.1)],
            "pen" => vec![s("M12 10.4l3.6 4.1-3.6 4.6-3.6-4.6z", 1.2), f(circ(12., 14.8, 0.9))],
            "book" => vec![s("M7.8 11.2c1.5-.6 3.1-.6 4.2.3 1.1-.9 2.7-.9 4.2-.3v7.4c-1.5-.6-3.1-.6-4.2.3-1.1-.9-2.7-.9-4.2-.3zM12 11.5v7.4", 1.1)],
            "captions" => vec![s("M7.3 11.3h9.4v6.8H7.3z", 1.1), t("CC", 4.2, 16.2, 700)],
            "download" => vec![s("M12 10.4v5.6M9.6 13.8l2.4 2.4 2.4-2.4M8 18.6h8", 1.3)],
            "lock" => vec![f("M8.6 14h6.8v5H8.6z"), s("M10 14v-1.6a2 2 0 0 1 4 0V14", 1.3)],
            "shell" => vec![s("M8 12l2.6 2.4L8 16.8M11.8 17.4h4.2", 1.4)],
            "terminal" => vec![s("M7.2 9.6l3.4 2.9-3.4 2.9M11.8 16.2h5", 1.7)],
            "window" => vec![s("M6.6 7.8h10.8v8.8H6.6z", 1.4), f("M6.6 7.8h10.8v2.2H6.6z"), s("M9 12.6h6M9 14.6h4", 1.2)],
            "box" => vec![s("M12 6.8l5.6 2.9v6.5L12 19.1l-5.6-2.9V9.7zM6.4 9.7l5.6 2.9 5.6-2.9M12 12.6v6.5", 1.3)],
            "cog" => vec![
                s(circ(12., 12.5, 2.8), 1.6),
                s("M12 7.4v1.8M12 15.8v1.8M6.9 12.5h1.8M15.3 12.5h1.8M8.4 8.9l1.3 1.3M14.3 14.8l1.3 1.3M8.4 16.1l1.3-1.3M14.3 10.2l1.3-1.3", 1.6),
            ],
            _ => vec![],
        }
    }
}

fn page(color: &'static str, glyph: &str, tint: Option<&'static str>) -> Spec {
    Spec { tile: false, color, marks: Glyphs::get(glyph), badge: None, tint }
}
fn badge(text: &'static str, bg: &'static str, fg: &'static str, tint: Option<&'static str>) -> Spec {
    Spec { tile: false, color: bg, marks: Glyphs::get("lines"), badge: Some(Badge { text, bg, fg }), tint }
}
fn tile(color: &'static str, glyph: &str) -> Spec {
    Spec { tile: true, color, marks: Glyphs::get(glyph), badge: None, tint: None }
}

static TABLE: LazyLock<HashMap<&'static str, Spec>> = LazyLock::new(|| {
    let mut m: HashMap<&'static str, Spec> = HashMap::new();
    let mut def = |exts: &'static str, spec: Spec| {
        for e in exts.split(' ') {
            m.insert(e, spec.clone());
        }
    };
    def("doc docx docm dot dotx odt ott rtf pages wpd", badge("W", "#2b5fc4", "#fff", Some("#eef3fc")));
    def("xls xlsx xlsm xlsb xlt xltx ods ots numbers", badge("X", "#1d8a4c", "#fff", Some("#edf7f1")));
    def("ppt pptx pptm pps ppsx pot potx odp otp key", badge("P", "#d0602a", "#fff", Some("#fcf1ec")));
    def("pdf", badge("PDF", "#d33b2f", "#fff", Some("#fcefee")));
    def("csv tsv", page("#1d8a4c", "grid", None));
    def("txt text rtfd", page("#6b7686", "lines", None));
    def("log out", page("#8a6d3b", "lines", None));
    def("md markdown mdx", page("#3d4652", "markdown", None));
    def("epub mobi azw azw3 djvu fb2 ibooks", page("#b2562c", "book", None));
    def("png jpg jpeg jfif gif webp heic heif bmp tif tiff ico icns avif jxl insp raw cr2 cr3 nef arw dng orf rw2 raf", page("#2fa66a", "image", None));
    def("svg", page("#e3a008", "pen", None));
    def("psd psb ai eps sketch fig xd afdesign afphoto kra xcf", page("#d23f86", "pen", None));
    def("mp4 mov mkv avi webm m4v wmv flv mpg mpeg 3gp mts m2ts ts vob ogv insv lrv 360 braw r3d", page("#d8434f", "video", None));
    def("mp3 wav flac aac m4a ogg oga opus aiff aif wma alac mid midi amr", page("#d6479b", "audio", None));
    def("srt vtt ass ssa sub sbv", page("#5b6fd6", "captions", None));
    def("ttf otf woff woff2 ttc fon", page("#8e5bd0", "font", None));
    def("stl obj fbx blend glb gltf 3ds dae usdz usd step stp igs iges skp 3mf", page("#0f8b8d", "cube", None));
    def("zip rar 7z tar gz tgz bz2 tbz xz txz zst lz4 lz lzma cab arj z", page("#b7791f", "zip", None));
    def("dmg iso img vhd vhdx vmdk qcow2 toast bin cue", page("#5d6b7c", "disc", None));
    let langs: &[(&'static str, &'static str, &'static str, &'static str)] = &[
        ("js mjs cjs jsx", "JS", "#f0c419", "#1f1f1f"),
        ("ts mts cts tsx", "TS", "#3178c6", "#fff"),
        ("py pyw pyi", "PY", "#3572a5", "#fff"),
        ("ipynb", "NB", "#f37626", "#fff"),
        ("rs", "RS", "#b7410e", "#fff"),
        ("go", "GO", "#00a7d0", "#fff"),
        ("java class", "JV", "#b07219", "#fff"),
        ("kt kts", "KT", "#7f52ff", "#fff"),
        ("swift", "SW", "#f05138", "#fff"),
        ("c", "C", "#555d6b", "#fff"),
        ("h hpp hh hxx", "H", "#6e7681", "#fff"),
        ("cpp cc cxx c++", "C++", "#d6336c", "#fff"),
        ("cs", "C#", "#178600", "#fff"),
        ("php", "PHP", "#777bb4", "#fff"),
        ("rb", "RB", "#cc342d", "#fff"),
        ("lua", "LUA", "#000080", "#fff"),
        ("dart", "DT", "#00a4b4", "#fff"),
        ("scala sc", "SC", "#c22d40", "#fff"),
        ("r rmd", "R", "#276dc3", "#fff"),
        ("m mm", "OC", "#438eff", "#fff"),
        ("css", "CSS", "#663399", "#fff"),
        ("scss sass less", "CSS", "#c6538c", "#fff"),
        ("svelte", "SV", "#ff3e00", "#fff"),
        ("vue", "VUE", "#41b883", "#fff"),
        ("zig", "ZIG", "#d9822b", "#fff"),
        ("ex exs", "EX", "#6e4a7e", "#fff"),
        ("hs", "HS", "#5e5086", "#fff"),
    ];
    for (exts, text, bg, fg) in langs {
        def(exts, Spec { tile: false, color: bg, marks: Glyphs::get("code"), badge: Some(Badge { text, bg, fg }), tint: None });
    }
    def("html htm xhtml", page("#e34c26", "globe", None));
    def("json jsonc json5 geojson webmanifest", page("#c58a00", "braces", None));
    def("xml plist xsd xsl xslt svgz rss atom", page("#e37933", "code", None));
    def("yaml yml toml ini cfg conf config env properties editorconfig gradle cmake mk makefile dockerfile nix", page("#5c6b7a", "gear", None));
    def("sh bash zsh fish ksh csh", page("#2f7d32", "shell", None));
    def("sql", page("#336791", "database", None));
    def("db sqlite sqlite3 db3 mdb accdb realm", page("#336791", "database", None));
    def("parquet feather arrow avro orc npy npz mat hdf5 h5 nc pkl pickle joblib", page("#4c5bd4", "database", None));
    def("pth pt onnx safetensors ckpt tflite mlmodel mlpackage pb gguf ggml keras engine", page("#e8710a", "model", None));
    def("lock", page("#6b7686", "lock", None));
    def("cer crt der p7b p7c pem mobileprovision provisionprofile p12 pfx csr", page("#0f8b6a", "seal", None));
    def("key pub asc gpg sig ppk keystore jks", page("#a07d12", "key", None));
    def("url webloc desktop website", page("#2878d6", "link", None));
    def("ics ical vcs", page("#e0443e", "calendar", None));
    def("vcf vcard", page("#3f7fbf", "contact", None));
    def("eml msg mbox emlx", page("#2878d6", "mail", None));
    def("torrent", page("#4c8f2f", "download", None));
    def("exe com scr", tile("#6453d6", "window"));
    def("app", tile("#2f7fe0", "window"));
    def("bat cmd ps1 psm1 command tool run", tile("#2b3137", "terminal"));
    def("msi msix appx appxbundle", tile("#2f6fd6", "box"));
    def("pkg mpkg", tile("#b7791f", "box"));
    def("deb", tile("#c7194f", "box"));
    def("rpm", tile("#c42020", "box"));
    def("apk aab xapk", tile("#2e9d5b", "box"));
    def("ipa", tile("#1f7ae0", "box"));
    def("appimage flatpak flatpakref snap", tile("#3b6fb6", "box"));
    def("jar war ear", tile("#e76f00", "box"));
    def("vsix crx xpi", tile("#0a7cc9", "box"));
    def("dll so dylib sys drv ocx ko", tile("#5d6b7c", "cog"));
    def("lnk", tile("#6b7686", "link"));
    m
});

const SCRIPT_EXTS: &[&str] = &[
    "sh", "bash", "zsh", "fish", "ksh", "csh", "py", "pl", "rb", "js", "php", "lua", "tcl", "command", "run", "bin", "out", "elf",
    "x86_64", "arm64", "aarch64",
];

/// The spec key for a file: an extension in the table, a well-known name, or a fallback.
fn spec_key(name: &str, executable: bool) -> String {
    let ext = ext_of(name);
    let lower = name.to_lowercase();
    if executable && (ext.is_empty() || SCRIPT_EXTS.contains(&ext.as_str())) {
        return "@runnable".into();
    }
    if TABLE.contains_key(ext.as_str()) {
        return ext;
    }
    let stem = lower.trim_end_matches(".md").trim_end_matches(".txt");
    match stem {
        "dockerfile" | "makefile" => stem.into(),
        "license" | "licence" => "@license".into(),
        "readme" => "md".into(),
        ".gitignore" => "@gitignore".into(),
        ".env" => "env".into(),
        _ => "@fallback".into(),
    }
}

fn spec_for(key: &str) -> Spec {
    match key {
        "@runnable" => tile("#2b3137", "terminal"),
        "@license" => page("#6b7686", "seal", None),
        "@gitignore" => page("#f05033", "gear", None),
        "@fallback" => page("#8a94a3", "lines", None),
        k => TABLE.get(k).cloned().unwrap_or_else(|| page("#8a94a3", "lines", None)),
    }
}

const FONT: &str = "Helvetica Neue, Helvetica, Arial, Segoe UI, DejaVu Sans, sans-serif";

fn marks_svg(out: &mut String, marks: &[Mark], ink: &str, knock_fill: &str, faint: bool, boost: f32) {
    use std::fmt::Write;
    let op = if faint { " opacity=\"0.35\"" } else { "" };
    for m in marks {
        match m {
            Mark::Text { text, size, y, weight } => {
                let _ = write!(out, r#"<text x="12" y="{y}" text-anchor="middle" font-size="{size}" font-weight="{weight}" fill="{ink}" font-family="{FONT}">{text}</text>"#);
            }
            Mark::Path { d, fill: true, knock, .. } => {
                let fill = if *knock { knock_fill } else { ink };
                let _ = write!(out, r#"<path d="{d}" fill="{fill}"{op}/>"#);
            }
            Mark::Path { d, width, .. } => {
                let w = width * boost;
                let _ = write!(out, r#"<path d="{d}" fill="none" stroke="{ink}" stroke-width="{w}" stroke-linecap="round" stroke-linejoin="round"{op}/>"#);
            }
        }
    }
}

fn hexs(h: gpui::Hsla) -> String {
    let r = gpui::Rgba::from(h);
    format!(
        "#{:02x}{:02x}{:02x}",
        (r.r * 255.) as u8,
        (r.g * 255.) as u8,
        (r.b * 255.) as u8
    )
}

fn build_svg(key: &str, is_dir: bool, size: f32, theme: &Theme) -> String {
    use std::fmt::Write;
    let px = (size * 2.).round(); // rasterized at 2x for crisp edges
    let mut out = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="{px}" height="{px}" viewBox="0 0 24 24">"#);
    if is_dir && key != "app" {
        out.push_str(r##"<path d="M2 6.2C2 5 3 4 4.2 4h4.6c.6 0 1.1.2 1.5.6L12 6.3h7.8C21 6.3 22 7.3 22 8.5V9H2z" fill="#e8a520"/><path d="M2 8.8C2 7.8 2.8 7 3.8 7h16.4c1 0 1.8.8 1.8 1.8v9C22 19 21 20 19.8 20H4.2C3 20 2 19 2 17.8z" fill="#fcc94a"/><path d="M2 10.5h20" stroke="#ffe08a" stroke-width=".8" opacity=".8"/>"##);
        out.push_str("</svg>");
        return out;
    }
    let spec = spec_for(key);
    let small = size <= 24.;
    let page = hexs(theme.file_page);
    let fold = hexs(theme.file_fold);
    let edge_alpha = theme.file_edge.a;
    if spec.tile {
        let _ = write!(
            out,
            r##"<rect x="3" y="3.2" width="18" height="17.6" rx="4.2" fill="{c}"/><path d="M3 7.4a4.2 4.2 0 0 1 4.2-4.2h9.6A4.2 4.2 0 0 1 21 7.4V11H3z" fill="#fff" opacity=".13"/><rect x="3.4" y="3.6" width="17.2" height="16.8" rx="3.9" fill="none" stroke="black" stroke-opacity=".12" stroke-width=".8"/>"##,
            c = spec.color
        );
        if small {
            out.push_str(r#"<g transform="translate(12 12) scale(1.12) translate(-12 -12)">"#);
        } else {
            out.push_str("<g>");
        }
        marks_svg(&mut out, &spec.marks, "#fff", spec.color, false, 1.);
        out.push_str("</g></svg>");
        return out;
    }
    let tint = spec.tint.map(|s| s.to_string()).unwrap_or(page.clone());
    let _ = write!(
        out,
        r#"<path d="M6 2.5h8l5 5v13a1 1 0 0 1-1 1H6a1 1 0 0 1-1-1v-17a1 1 0 0 1 1-1z" fill="{tint}" stroke="black" stroke-opacity="{edge_alpha}" stroke-width=".9"/><path d="M14 2.5v4a1 1 0 0 0 1 1h4" fill="{fold}" stroke="black" stroke-opacity="{edge_alpha}" stroke-width=".9" stroke-linejoin="round"/>"#
    );
    let boost = if small { 1.25 } else { 1. };
    if let Some(b) = &spec.badge {
        marks_svg(&mut out, &spec.marks, "#8b95a3", &tint, true, boost);
        let bs = match b.text.len() {
            1 => 7.6,
            2 => 5.6,
            _ => 4.3,
        };
        if small {
            let _ = write!(out, r#"<rect x="2" y="9.6" width="14" height="12" rx="2.2" fill="{}"/>"#, b.bg);
            let _ = write!(
                out,
                r#"<text x="9" y="{}" transform="translate(9 15.6) scale(1.22) translate(-9 -15.6)" text-anchor="middle" font-size="{bs}" font-weight="800" fill="{}" font-family="{FONT}" letter-spacing="-.2">{}</text>"#,
                15.6 + bs * 0.44,
                b.fg,
                b.text
            );
        } else {
            let _ = write!(out, r#"<rect x="2.6" y="11.2" width="11.4" height="9.8" rx="1.9" fill="{}"/>"#, b.bg);
            let _ = write!(
                out,
                r#"<text x="8.3" y="{}" text-anchor="middle" font-size="{bs}" font-weight="800" fill="{}" font-family="{FONT}" letter-spacing="-.2">{}</text>"#,
                16.1 + bs * 0.36,
                b.fg,
                b.text
            );
        }
    } else {
        if small {
            out.push_str(r#"<g transform="translate(12 14.8) scale(1.28) translate(-12 -14.8)">"#);
        } else {
            out.push_str("<g>");
        }
        marks_svg(&mut out, &spec.marks, spec.color, &tint, false, boost);
        out.push_str("</g>");
    }
    out.push_str("</svg>");
    out
}

thread_local! {
    static CACHE: RefCell<HashMap<(String, bool, u32, bool), Arc<Image>>> = RefCell::new(HashMap::new());
}

/// The icon image for an entry at `size` logical pixels.
pub fn icon_image(name: &str, is_dir: bool, executable: bool, size: f32, theme: &Theme) -> Arc<Image> {
    let key = if is_dir {
        if ext_of(name) == "app" { "app".to_string() } else { "@folder".into() }
    } else {
        spec_key(name, executable)
    };
    // Sizes are bucketed so a resize doesn't build a new image per pixel.
    let bucket = if size <= 24. { size.round() as u32 } else { ((size / 16.).ceil() * 16.) as u32 };
    let k = (key.clone(), is_dir && key != "app", bucket, theme.dark);
    CACHE.with(|c| {
        if let Some(img) = c.borrow().get(&k) {
            return img.clone();
        }
        let svg = build_svg(&key, k.1, bucket as f32, theme);
        let img = Arc::new(Image::from_bytes(ImageFormat::Svg, svg.into_bytes()));
        c.borrow_mut().insert(k, img.clone());
        img
    })
}

/// A file icon element.
pub fn file_icon(name: &str, is_dir: bool, executable: bool, size: f32, cx: &App) -> AnyElement {
    let theme = Theme::get(cx);
    let image = icon_image(name, is_dir, executable, size, theme);
    img(ImageSource::Image(image))
        .size(px(size))
        .flex_none()
        .object_fit(ObjectFit::Contain)
        .into_any_element()
}

/// A folder icon with the "shared with my devices" badge.
pub fn shared_folder_icon(size: f32, cx: &App) -> AnyElement {
    let theme = *Theme::get(cx);
    let b = (size * 0.46).round().max(10.);
    div()
        .relative()
        .size(px(size))
        .flex_none()
        .child(file_icon("folder", true, false, size, cx))
        .child(
            div()
                .absolute()
                .right(px(-b * 0.25))
                .bottom(px(-b * 0.2))
                .size(px(b))
                .rounded_full()
                .bg(theme.accent)
                .border_1()
                .border_color(theme.layer)
                .flex()
                .items_center()
                .justify_center()
                .child(crate::icons::icon_bold(crate::icons::Icon::Share, px((size * 0.3).round().max(7.)), theme.accent_text)),
        )
        .into_any_element()
}
