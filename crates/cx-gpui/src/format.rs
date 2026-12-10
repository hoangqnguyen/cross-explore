//! Sizes, dates and type names, as the web UI's format.ts shows them.

use chrono::{DateTime, Datelike, Local, TimeZone};
use cx_core::{Entry, EntryKind};

pub fn ext_of(name: &str) -> String {
    match name.rfind('.') {
        Some(i) if i > 0 => name[i + 1..].to_lowercase(),
        _ => String::new(),
    }
}

pub fn format_size(bytes: u64) -> String {
    if bytes < 1024 {
        return format!("{bytes} bytes");
    }
    const UNITS: [&str; 5] = ["KB", "MB", "GB", "TB", "PB"];
    let mut v = bytes as f64 / 1024.;
    let mut u = 0;
    while v >= 1024. && u < UNITS.len() - 1 {
        v /= 1024.;
        u += 1;
    }
    if v < 10. {
        format!("{v:.1} {}", UNITS[u])
    } else {
        format!("{} {}", group_thousands(v.round() as u64), UNITS[u])
    }
}

pub fn group_thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

pub fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn local(ms: i64) -> Option<DateTime<Local>> {
    Local.timestamp_millis_opt(ms).single()
}

fn time(d: &DateTime<Local>) -> String {
    if uses_24h() {
        d.format("%H:%M").to_string()
    } else {
        d.format("%-I:%M %p").to_string()
    }
}

fn uses_24h() -> bool {
    // Follow the region roughly the way Intl does: 12-hour in the US (and
    // when no locale is set), 24-hour elsewhere.
    let lang = std::env::var("LANG").unwrap_or_default();
    !(lang.is_empty() || lang == "C" || lang.starts_with("C.") || lang.starts_with("en_US"))
}

/// Friendly relative dates like Finder: "Just now", "Today 14:02",
/// "Yesterday 09:10". `compact` fits a narrow column.
pub fn format_date(ms: Option<i64>, now: i64, compact: bool) -> String {
    let Some(ms) = ms else { return String::new() };
    let Some(d) = local(ms) else { return String::new() };
    let diff = now - ms;
    if (0..60_000).contains(&diff) {
        return "Just now".into();
    }
    if (0..3_600_000).contains(&diff) {
        return format!("{} min ago", diff / 60_000);
    }
    let Some(now_d) = local(now) else { return String::new() };
    let today = now_d.date_naive();
    let day = d.date_naive();
    let days = (today - day).num_days();
    if days == 0 {
        return format!("Today {}", time(&d));
    }
    if days == 1 {
        return format!("Yesterday {}", time(&d));
    }
    if (2..=6).contains(&days) {
        let wd = if compact { d.format("%a") } else { d.format("%A") };
        return format!("{wd} {}", time(&d));
    }
    if compact {
        return format!("{}/{}/{:02} {}", d.month(), d.day(), d.year() % 100, time(&d));
    }
    format!("{} {}", d.format("%b %-d, %Y"), time(&d))
}

pub fn format_date_full(ms: Option<i64>) -> String {
    ms.and_then(local)
        .map(|d| d.format("%A, %B %-d, %Y at %-I:%M:%S %p").to_string())
        .unwrap_or_default()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Category {
    Folder,
    Image,
    Video,
    Audio,
    Archive,
    Code,
    Doc,
    Sheet,
    Slides,
    Pdf,
    Text,
    App,
    Font,
    Disk,
    File,
}

pub fn category_of_ext(ext: &str) -> Category {
    use Category::*;
    const T: &[(Category, &str)] = &[
        (Image, "png jpg jpeg gif webp heic heif bmp tiff tif svg ico raw cr2 nef arw dng psd avif"),
        (Video, "mp4 mov mkv avi webm m4v wmv flv mpg mpeg 3gp"),
        (Audio, "mp3 wav flac aac m4a ogg opus aiff wma alac"),
        (Archive, "zip rar 7z tar gz tgz bz2 xz zst lz4 cab"),
        (Code, "js mjs cjs ts tsx jsx rs go py rb java kt swift c h cc cpp hpp cs php sh zsh bash ps1 lua dart scala svelte vue html css scss json yaml yml toml xml sql gradle"),
        (Doc, "doc docx rtf odt pages"),
        (Sheet, "xls xlsx csv ods numbers tsv"),
        (Slides, "ppt pptx key odp"),
        (Pdf, "pdf"),
        (Text, "txt md markdown log ini cfg conf env"),
        (App, "app exe msi pkg deb rpm appimage apk ipa bat cmd"),
        (Font, "ttf otf woff woff2"),
        (Disk, "dmg iso img vhd vhdx vmdk"),
    ];
    for (c, list) in T {
        if list.split(' ').any(|e| e == ext) {
            return *c;
        }
    }
    File
}

pub fn category_of(name: &str, is_dir: bool) -> Category {
    let ext = ext_of(name);
    if is_dir {
        return if ext == "app" { Category::App } else { Category::Folder };
    }
    category_of_ext(&ext)
}

pub fn type_label(e: &Entry) -> String {
    let cat = category_of(&e.name, e.is_dir);
    if e.is_dir {
        return match (cat, e.kind) {
            (Category::App, _) => "Application".into(),
            (_, EntryKind::Symlink) => "Folder alias".into(),
            _ => "File folder".into(),
        };
    }
    let ext = ext_of(&e.name);
    let base = match cat {
        Category::Image => "Image",
        Category::Video => "Video",
        Category::Audio => "Audio",
        Category::Archive => "Archive",
        Category::Doc => "Document",
        Category::Sheet => "Spreadsheet",
        Category::Slides => "Presentation",
        Category::Pdf => "Document",
        Category::Text => "Text Document",
        Category::App => "Application",
        Category::Font => "Font",
        Category::Disk => "Disk Image",
        Category::Code | Category::File | Category::Folder => "",
    };
    if base.is_empty() {
        return if ext.is_empty() { "File".into() } else { format!("{} File", ext.to_uppercase()) };
    }
    format!("{} {base}", ext.to_uppercase())
}

/// Byte range of the name to preselect when renaming: the stem, not the extension.
pub fn stem_range(name: &str, is_dir: bool) -> std::ops::Range<usize> {
    match name.rfind('.') {
        Some(i) if !is_dir && i > 0 => 0..i,
        _ => 0..name.len(),
    }
}

/// "file:///Users/me/a%20b" → "/Users/me/a b" (other URIs unchanged).
pub fn uri_to_path(uri: &str) -> String {
    if let Some(rest) = uri.strip_prefix("file://") {
        let decoded = percent_encoding::percent_decode_str(rest).decode_utf8_lossy().into_owned();
        if cfg!(windows) {
            if let Some(p) = decoded.strip_prefix('/') {
                if p.as_bytes().get(1) == Some(&b':') {
                    return p.replace('/', "\\");
                }
            }
        }
        return decoded;
    }
    uri.to_string()
}

/// The last path segment of a URI, decoded.
pub fn uri_name(uri: &str) -> String {
    let trimmed = uri.trim_end_matches('/');
    let seg = trimmed.rsplit('/').next().unwrap_or(trimmed);
    percent_encoding::percent_decode_str(seg).decode_utf8_lossy().into_owned()
}

/// The parent URI (by path segment).
pub fn uri_parent(uri: &str) -> String {
    let trimmed = uri.trim_end_matches('/');
    match trimmed.rfind('/') {
        Some(i) => trimmed[..i].to_string(),
        None => trimmed.to_string(),
    }
}

/// Child URI of a folder URI, percent-encoding the name like the web UI.
pub fn child_uri(dir: &str, name: &str) -> String {
    const SEG: &percent_encoding::AsciiSet = &percent_encoding::CONTROLS
        .add(b' ')
        .add(b'"')
        .add(b'#')
        .add(b'%')
        .add(b'<')
        .add(b'>')
        .add(b'?')
        .add(b'`')
        .add(b'{')
        .add(b'}')
        .add(b'/')
        .add(b'\\')
        .add(b'^')
        .add(b'|')
        .add(b'[')
        .add(b']');
    let enc = percent_encoding::utf8_percent_encode(name, SEG).to_string();
    if dir.ends_with('/') {
        format!("{dir}{enc}")
    } else {
        format!("{dir}/{enc}")
    }
}

pub fn plural(n: usize, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{} {many}", group_thousands(n as u64))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(format_size(12), "12 bytes");
        assert_eq!(format_size(4096), "4.0 KB");
        assert_eq!(format_size(14 * 1024 * 1024), "14 MB");
    }

    #[test]
    fn uris() {
        assert_eq!(child_uri("file:///a", "b c"), "file:///a/b%20c");
        assert_eq!(uri_name("file:///a/b%20c"), "b c");
        assert_eq!(uri_to_path("file:///a/b%20c"), "/a/b c");
        assert_eq!(stem_range("photo.jpg", false), 0..5);
    }
}
