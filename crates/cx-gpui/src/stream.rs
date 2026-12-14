//! Streams files from anywhere the engine can read (paired devices, SFTP,
//! SMB, WebDAV, FTP, cloud drives) to the system's media player, so remote
//! videos and audio play in the preview without being downloaded first.
//!
//! A small HTTP/1.1 server on 127.0.0.1 with byte ranges: the player asks for
//! the parts it needs (the index at the end of an MP4, the bit it seeks to)
//! and each request becomes a read from that offset through the engine. Only
//! files the preview has handed out are served, under a random token that
//! changes every run.

use cx_core::Location;
use cx_engine::Engine;
use std::collections::hash_map::RandomState;
use std::collections::HashMap;
use std::hash::BuildHasher;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

#[derive(Clone)]
struct Served {
    uri: String,
    /// 0 when unknown: looked up on the first request.
    size: u64,
    mime: &'static str,
}

struct Streamer {
    port: u16,
    token: String,
    files: Mutex<HashMap<u64, Served>>,
    by_uri: Mutex<HashMap<String, u64>>,
    next: AtomicU64,
}

static STREAMER: OnceLock<Option<Arc<Streamer>>> = OnceLock::new();

/// Whether the preview should stream `uri` (anything but a local file or one
/// of the app's own places).
pub fn streamable(uri: &str) -> bool {
    uri.contains("://") && !uri.starts_with("file://")
}

/// A `http://127.0.0.1` address the media player can stream `uri` from.
pub fn url_for_app(uri: &str, name: &str, size: u64, cx: &gpui::App) -> Option<String> {
    let b = cx.global::<crate::backend::Backend>();
    url_for(&b.engine, &b.rt, uri, name, size)
}

pub fn url_for(engine: &Arc<Engine>, rt: &tokio::runtime::Handle, uri: &str, name: &str, size: u64) -> Option<String> {
    let s = STREAMER.get_or_init(|| start(engine.clone(), rt)).as_ref()?;
    let id = {
        let mut by_uri = s.by_uri.lock().unwrap();
        match by_uri.get(uri) {
            Some(id) => *id,
            None => {
                let id = s.next.fetch_add(1, Ordering::Relaxed);
                by_uri.insert(uri.to_string(), id);
                s.files.lock().unwrap().insert(id, Served { uri: uri.to_string(), size, mime: mime_of(name) });
                id
            }
        }
    };
    // The name (and so the extension) last: players look at it for the type.
    let name = percent_encoding::utf8_percent_encode(name, percent_encoding::NON_ALPHANUMERIC).to_string();
    Some(format!("http://127.0.0.1:{}/{}/{id}/{name}", s.port, s.token))
}

fn start(engine: Arc<Engine>, rt: &tokio::runtime::Handle) -> Option<Arc<Streamer>> {
    let std_listener = std::net::TcpListener::bind(("127.0.0.1", 0)).ok()?;
    std_listener.set_nonblocking(true).ok()?;
    let port = std_listener.local_addr().ok()?.port();
    let token = format!("{:016x}{:016x}", RandomState::new().hash_one(port), RandomState::new().hash_one(std::process::id()));
    let s = Arc::new(Streamer { port, token, files: Mutex::default(), by_uri: Mutex::default(), next: AtomicU64::new(1) });
    let shared = s.clone();
    rt.spawn(async move {
        let Ok(listener) = tokio::net::TcpListener::from_std(std_listener) else { return };
        while let Ok((sock, _)) = listener.accept().await {
            let _ = sock.set_nodelay(true);
            tokio::spawn(connection(sock, shared.clone(), engine.clone()));
        }
    });
    Some(s)
}

async fn connection(sock: tokio::net::TcpStream, s: Arc<Streamer>, engine: Arc<Engine>) {
    let (r, mut w) = sock.into_split();
    let mut r = BufReader::new(r);
    // Keep-alive: one request after another until the player hangs up.
    while let Ok(Some(req)) = read_request(&mut r).await {
        if respond(&req, &s, &engine, &mut w).await.is_err() || req.close {
            return;
        }
    }
}

struct Request {
    method: String,
    target: String,
    range: Option<String>,
    /// `Connection: close`: hang up after this response.
    close: bool,
}

async fn read_request<R: tokio::io::AsyncBufRead + Unpin>(r: &mut R) -> std::io::Result<Option<Request>> {
    let mut line = String::new();
    if r.read_line(&mut line).await? == 0 {
        return Ok(None);
    }
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let target = parts.next().unwrap_or("").to_string();
    let mut range = None;
    let mut close = false;
    loop {
        let mut h = String::new();
        if r.read_line(&mut h).await? == 0 {
            return Ok(None);
        }
        let h = h.trim_end();
        if h.is_empty() {
            break;
        }
        if let Some((k, v)) = h.split_once(':') {
            if k.trim().eq_ignore_ascii_case("range") {
                range = Some(v.trim().to_string());
            } else if k.trim().eq_ignore_ascii_case("connection") {
                close = v.trim().eq_ignore_ascii_case("close");
            }
        }
    }
    Ok(Some(Request { method, target, range, close }))
}

async fn respond<W: tokio::io::AsyncWrite + Unpin>(req: &Request, s: &Streamer, engine: &Engine, w: &mut W) -> std::io::Result<()> {
    let simple = |code: &str, extra: &str| format!("HTTP/1.1 {code}\r\nContent-Length: 0\r\n{extra}Connection: keep-alive\r\n\r\n");
    if req.method != "GET" && req.method != "HEAD" {
        return w.write_all(simple("405 Method Not Allowed", "").as_bytes()).await;
    }
    // /<token>/<id>/<name>
    let mut parts = req.target.trim_start_matches('/').splitn(3, '/');
    let served = match (parts.next(), parts.next().and_then(|id| id.parse::<u64>().ok())) {
        (Some(t), Some(id)) if t == s.token => s.files.lock().unwrap().get(&id).cloned(),
        _ => None,
    };
    let Some(served) = served else {
        return w.write_all(simple("404 Not Found", "").as_bytes()).await;
    };
    let Ok(loc) = Location::parse(&served.uri) else {
        return w.write_all(simple("404 Not Found", "").as_bytes()).await;
    };
    let provider = match engine.vfs.provider(&loc).await {
        Ok(p) => p,
        Err(_) => return w.write_all(simple("502 Bad Gateway", "").as_bytes()).await,
    };
    let size = match served.size {
        0 => match provider.stat(&loc).await {
            Ok(e) => e.size,
            Err(_) => return w.write_all(simple("502 Bad Gateway", "").as_bytes()).await,
        },
        n => n,
    };
    let (start, end, partial) = match req.range.as_deref().map(|r| parse_range(r, size)) {
        Some(Some((a, b))) => (a, b, true),
        Some(None) => return w.write_all(simple("416 Range Not Satisfiable", &format!("Content-Range: bytes */{size}\r\n")).as_bytes()).await,
        None => (0, size.saturating_sub(1), false),
    };
    let len = if size == 0 { 0 } else { end - start + 1 };
    // Open before answering, so a failure is an error status, not a cut-off body.
    let body = if req.method == "GET" && len > 0 {
        match provider.open_read(&loc, start).await {
            Ok(r) => Some(r),
            Err(_) => return w.write_all(simple("502 Bad Gateway", "").as_bytes()).await,
        }
    } else {
        None
    };
    if std::env::var_os("CX_GPUI_STREAM_LOG").is_some() {
        eprintln!("stream: {} {:?} -> {start}-{end}/{size}", req.method, req.range);
    }
    let head = format!(
        "HTTP/1.1 {}\r\nContent-Type: {}\r\nAccept-Ranges: bytes\r\nContent-Length: {len}\r\n{}Cache-Control: no-store\r\nConnection: keep-alive\r\n\r\n",
        if partial { "206 Partial Content" } else { "200 OK" },
        served.mime,
        if partial { format!("Content-Range: bytes {start}-{end}/{size}\r\n") } else { String::new() },
    );
    w.write_all(head.as_bytes()).await?;
    if let Some(body) = body {
        let t0 = std::time::Instant::now();
        let sent = tokio::io::copy(&mut body.take(len), w).await;
        if std::env::var_os("CX_GPUI_STREAM_LOG").is_some() {
            eprintln!("stream:   sent {:?} of {len} in {:.2}s", sent.as_ref().ok(), t0.elapsed().as_secs_f64());
        }
        let sent = sent?;
        if sent < len {
            // The file ended early (it changed?): the response is short, so drop the connection.
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
    }
    w.flush().await
}

/// The first range of a `Range: bytes=…` header as inclusive offsets, or
/// `None` when it can't be satisfied.
fn parse_range(v: &str, size: u64) -> Option<(u64, u64)> {
    let spec = v.strip_prefix("bytes=")?.split(',').next()?.trim();
    let (a, b) = spec.split_once('-')?;
    let (a, b) = (a.trim(), b.trim());
    if size == 0 {
        return None;
    }
    let last = size - 1;
    let (start, end) = if a.is_empty() {
        // The last n bytes.
        let n: u64 = b.parse().ok()?;
        if n == 0 {
            return None;
        }
        (size.saturating_sub(n), last)
    } else {
        let start: u64 = a.parse().ok()?;
        let end = if b.is_empty() { last } else { b.parse::<u64>().ok()?.min(last) };
        (start, end)
    };
    (start <= end && start <= last).then_some((start, end))
}

fn mime_of(name: &str) -> &'static str {
    match crate::format::ext_of(name).as_str() {
        "mp4" | "m4v" => "video/mp4",
        "mov" | "qt" => "video/quicktime",
        "3gp" => "video/3gpp",
        "webm" => "video/webm",
        "mkv" => "video/x-matroska",
        "avi" => "video/x-msvideo",
        "ts" | "m2ts" | "mts" => "video/mp2t",
        "m4a" | "m4b" | "aac" => "audio/mp4",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "aif" | "aiff" => "audio/aiff",
        "flac" => "audio/flac",
        "ogg" | "oga" | "opus" => "audio/ogg",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges() {
        assert_eq!(parse_range("bytes=0-1", 100), Some((0, 1)));
        assert_eq!(parse_range("bytes=10-", 100), Some((10, 99)));
        assert_eq!(parse_range("bytes=90-500", 100), Some((90, 99)));
        assert_eq!(parse_range("bytes=-10", 100), Some((90, 99)));
        assert_eq!(parse_range("bytes=-500", 100), Some((0, 99)));
        assert_eq!(parse_range("bytes=0-0, 5-9", 100), Some((0, 0)));
        assert_eq!(parse_range("bytes=100-", 100), None);
        assert_eq!(parse_range("bytes=5-2", 100), None);
        assert_eq!(parse_range("bytes=0-1", 0), None);
        assert_eq!(parse_range("items=0-1", 100), None);
    }

    #[test]
    fn streamable_uris() {
        assert!(streamable("sftp://me@host/home/me/a.mp4"));
        assert!(streamable("peer://device/Movies/a.mov"));
        assert!(!streamable("file:///Users/me/a.mp4"));
        assert!(!streamable("cx:home"));
    }
}

/// For the self-test: a plain `Range: bytes=…` request against `url` must
/// come back 206 with the right `Content-Range` and length.
pub fn check_range(url: &str, size: u64) -> bool {
    use std::io::{Read, Write};
    let Some(rest) = url.strip_prefix("http://") else { return false };
    let Some((host, path)) = rest.split_once('/') else { return false };
    let Ok(mut sock) = std::net::TcpStream::connect(host) else { return false };
    let _ = sock.set_read_timeout(Some(std::time::Duration::from_secs(20)));
    let (a, b) = (size / 2, (size / 2 + 99).min(size.saturating_sub(1)));
    let _ = write!(sock, "GET /{path} HTTP/1.1\r\nHost: {host}\r\nRange: bytes={a}-{b}\r\nConnection: close\r\n\r\n");
    let mut buf = Vec::new();
    let _ = sock.read_to_end(&mut buf);
    let Some(split) = buf.windows(4).position(|w| w == b"\r\n\r\n") else {
        eprintln!("stream check: no response");
        return false;
    };
    let head = String::from_utf8_lossy(&buf[..split]).to_string();
    let body = buf.len() - split - 4;
    let ok = head.starts_with("HTTP/1.1 206") && head.contains(&format!("Content-Range: bytes {a}-{b}/{size}")) && body as u64 == b - a + 1;
    eprintln!("stream check: {} · {body} bytes · {}", head.lines().next().unwrap_or(""), if ok { "ok" } else { "WRONG" });
    ok
}
