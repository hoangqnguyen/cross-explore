//! Connect to a server (SMB, SFTP, FTP/FTPS, WebDAV, S3, another Cross
//! Explore device), with the host-key prompt in between; plus what the
//! web UI's connect.ts and accounts.ts did: the shared connect flow, URI
//! building, "Sign in as another user", and the automatic sign-in /
//! host-key prompts when a location fails to open. A port of
//! ConnectDialog.svelte.

use super::hostkey::{self, HostKey};
use crate::backend::{self, error_text};
use crate::icons::{icon, Icon};
use crate::settings::{SavedServer, Settings};
use crate::state::{self, close_dialog, toast_error, MenuItem};
use crate::theme::Theme;
use crate::ui::modal::{labeled, modal_frame, ModalConfirm};
use crate::ui::text_input::{field, TextInput, TextInputEvent};
use crate::ui::{button, checkbox, ButtonKind};
use crate::workspace::ws;
use cx_core::{Credentials, CxError, Secret};
use gpui::{div, prelude::*, px, App, AsyncApp, Context, Entity, EntityId, FocusHandle, SharedString, Subscription, Window};
use std::cell::RefCell;
use std::rc::Rc;

// ---- protocols and URIs ----

pub struct Protocol {
    pub scheme: &'static str,
    pub label: &'static str,
    pub port: u16,
}

pub const PROTOCOLS: [Protocol; 8] = [
    Protocol { scheme: "smb", label: "SMB (Windows / NAS share)", port: 445 },
    Protocol { scheme: "sftp", label: "SFTP (SSH)", port: 22 },
    Protocol { scheme: "ftp", label: "FTP", port: 21 },
    Protocol { scheme: "ftps", label: "FTPS (FTP over TLS)", port: 21 },
    Protocol { scheme: "davs", label: "WebDAV (HTTPS)", port: 443 },
    Protocol { scheme: "dav", label: "WebDAV (HTTP)", port: 80 },
    Protocol { scheme: "s3", label: "S3 / object storage (AWS, R2, B2, MinIO…)", port: 443 },
    Protocol { scheme: "peer", label: "Cross Explore device", port: 47470 },
];

fn protocol(scheme: &str) -> Option<&'static Protocol> {
    PROTOCOLS.iter().find(|p| p.scheme == scheme)
}

/// JavaScript's encodeURIComponent.
fn encode_component(s: &str) -> String {
    const SET: &percent_encoding::AsciiSet =
        &percent_encoding::NON_ALPHANUMERIC.remove(b'-').remove(b'_').remove(b'.').remove(b'!').remove(b'~').remove(b'*').remove(b'\'').remove(b'(').remove(b')');
    percent_encoding::utf8_percent_encode(s, SET).to_string()
}

fn decode(s: &str) -> String {
    percent_encoding::percent_decode_str(s).decode_utf8_lossy().into_owned()
}

fn is_word(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_alphanumeric() || c == '_')
}

/// `scheme://[user@]host[:port]/path`, leaving out the default port.
pub fn build_uri(scheme: &str, host: &str, port: &str, user: &str, path: &str) -> String {
    let mut h = host.trim();
    if let Some(i) = h.find("://") {
        if is_word(&h[..i]) {
            h = &h[i + 3..];
        }
    }
    if let Some(i) = h.find('/') {
        h = &h[..i];
    }
    let u = if user.trim().is_empty() { String::new() } else { format!("{}@", encode_component(user.trim())) };
    let def = protocol(scheme).map(|p| p.port);
    let port = port.trim();
    let pt = if !port.is_empty() && port.parse::<u16>().ok() != def { format!(":{port}") } else { String::new() };
    let path = path.trim();
    let p = if path.is_empty() { "/".to_string() } else { format!("/{}", path.trim_start_matches('/').split('/').map(encode_component).collect::<Vec<_>>().join("/")) };
    let host = if h.contains(':') && !h.starts_with('[') { format!("[{h}]") } else { h.to_string() };
    format!("{scheme}://{u}{host}{pt}{p}")
}

/// The pieces of a pasted `scheme://user@host:port/path`.
struct Pasted {
    scheme: String,
    user: Option<String>,
    host: String,
    port: Option<String>,
    path: Option<String>,
}

fn parse_pasted(s: &str) -> Option<Pasted> {
    let s = s.trim();
    let i = s.find("://")?;
    let scheme = &s[..i];
    if !is_word(scheme) {
        return None;
    }
    let rest = &s[i + 3..];
    let (auth, path) = match rest.find('/') {
        Some(j) => (&rest[..j], Some(&rest[j..])),
        None => (rest, None),
    };
    let (user, hostport) = match auth.rfind('@') {
        Some(j) => (Some(&auth[..j]), &auth[j + 1..]),
        None => (None, auth),
    };
    if user.is_some_and(|u| u.is_empty()) {
        return None;
    }
    let (host, port) = if hostport.starts_with('[') {
        let end = hostport.find(']')?;
        (&hostport[..=end], &hostport[end + 1..])
    } else {
        match hostport.find(':') {
            Some(j) => (&hostport[..j], &hostport[j..]),
            None => (hostport, ""),
        }
    };
    if host.is_empty() {
        return None;
    }
    let port = match port.strip_prefix(':') {
        Some(p) if !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()) => Some(p.to_string()),
        None if port.is_empty() => None,
        _ => return None,
    };
    Some(Pasted { scheme: scheme.to_lowercase(), user: user.map(decode), host: host.to_string(), port, path: path.map(decode) })
}

/// The login part of a server URI.
#[allow(dead_code)]
pub struct Remote {
    pub scheme: String,
    pub user: String,
    pub host: String,
    pub port: String,
}

/// Protocols that have users.
const WITH_USERS: [&str; 7] = ["sftp", "ftp", "ftps", "smb", "dav", "davs", "s3"];

pub fn parse_remote(uri: &str) -> Option<Remote> {
    let p = parse_pasted(uri)?;
    if !WITH_USERS.contains(&p.scheme.as_str()) {
        return None;
    }
    Some(Remote { scheme: p.scheme, user: p.user.unwrap_or_default(), host: p.host.to_lowercase(), port: p.port.unwrap_or_default() })
}

// ---- the connect flow ----

#[allow(dead_code)]
pub struct ConnectError {
    pub error: String,
    /// The server wants (other) credentials.
    pub auth: bool,
}

/// Connect, showing unknown SSH host keys / FTPS certificates for review
/// and retrying once trusted. Sign-in failures come back for the caller,
/// which owns the password field, to show (connect.ts).
pub async fn try_connect(uri: String, credentials: Option<Credentials>, remember: bool, cx: &mut AsyncApp) -> Result<(), ConnectError> {
    for _ in 0..3 {
        let (u, c) = (uri.clone(), credentials.clone());
        let fut = cx.update(|cx| backend::run(cx, move |e| async move { e.connect_server(&u, c, remember).await }));
        let err = match fut.await {
            Ok(()) => return Ok(()),
            Err(e) => e,
        };
        if let Some(key) = HostKey::from_error(&err) {
            let answer = cx.update(|cx| hostkey::ask(cx, key.clone()));
            if !answer.await {
                return Err(ConnectError { error: "Connection cancelled".into(), auth: false });
            }
            let trust = cx.update(|cx| backend::blocking(cx, move |e| e.trust_host_key(&key.uri, &key.key_type, &key.fingerprint)));
            if let Err(e) = trust.await {
                return Err(ConnectError { error: error_text(&e), auth: false });
            }
            continue;
        }
        if let CxError::AuthRequired { reason, .. } = &err {
            let error = if !reason.is_empty() {
                reason.clone()
            } else if credentials.is_some() {
                "Wrong user name or password".into()
            } else {
                "Sign in required".into()
            };
            return Err(ConnectError { error, auth: true });
        }
        return Err(ConnectError { error: error_text(&err), auth: false });
    }
    Err(ConnectError { error: "Couldn't verify the server".into(), auth: false })
}

pub fn keychain_name() -> &'static str {
    if state::is_mac() {
        "Keychain"
    } else {
        "system keychain"
    }
}

/// Close the dialog only if it is still the one on screen.
pub fn close_if_current(id: EntityId, cx: &mut App) -> bool {
    if state::ui(cx).dialog.as_ref().is_some_and(|d| d.entity_id() == id) {
        close_dialog(cx);
        true
    } else {
        false
    }
}

/// Reload every tab showing `uri` (after signing in or trusting a key).
pub fn reload_tabs_showing(uri: &str, cx: &mut App) {
    let w = ws(cx);
    let ids: Vec<u64> = w.read(cx).all_tabs().filter(|t| t.folder.read(cx).uri == uri).map(|t| t.id).collect();
    w.update(cx, |w, cx| {
        for id in ids {
            w.reload(id, cx);
        }
    });
}

thread_local! {
    /// The last location+problem we prompted for (ViewStates' `asked`).
    static ASKED: RefCell<String> = const { RefCell::new(String::new()) };
}

/// A folder failed to open because it needs a sign-in or an unknown host
/// key: ask right away instead of making people click through an error,
/// once per folder and kind of problem (trusting a key can lead to a
/// sign-in prompt next). Called from `folder.rs` when a listing fails.
pub fn location_failed(folder_uri: String, err: CxError, cx: &mut App) {
    let kind = match &err {
        CxError::AuthRequired { .. } => "auth",
        CxError::HostKeyUnknown { .. } => "hostKey",
        _ => return,
    };
    let key = format!("{folder_uri}|{kind}");
    if ASKED.with(|a| *a.borrow() == key) {
        return;
    }
    ASKED.with(|a| *a.borrow_mut() = key);
    let done: Rc<dyn Fn(&mut App)> = {
        let u = folder_uri.clone();
        Rc::new(move |cx| {
            // Signed in: a later failure here is a new problem worth asking about.
            ASKED.with(|a| a.borrow_mut().clear());
            reload_tabs_showing(&u, cx)
        })
    };
    match err {
        CxError::AuthRequired { uri, user, reason } => {
            let service = uri.split_once("://").map(|(s, _)| s.to_string()).filter(|s| super::cloud::is_cloud_scheme(s));
            match service {
                Some(s) => super::cloud::ask(Some(&s), false, Some(done), cx),
                None => super::sign_in::ask(uri, user, reason, Some(done), cx),
            }
        }
        e => {
            let Some(key) = HostKey::from_error(&e) else { return };
            let answer = hostkey::ask(cx, key.clone());
            cx.spawn(async move |cx| {
                if !answer.await {
                    return;
                }
                // Remember the key, then connect again (which may now ask to sign in).
                let trust = cx.update(|cx| backend::blocking(cx, move |e| e.trust_host_key(&key.uri, &key.key_type, &key.fingerprint)));
                let r = trust.await;
                cx.update(|cx| match r {
                    Ok(()) => done(cx),
                    Err(e) => toast_error(cx, error_text(&e)),
                });
            })
            .detach();
        }
    }
}

/// The error view's "Sign in…" / "Review…" button: ask again even if we
/// already asked for this folder.
#[allow(dead_code)]
pub fn resolve_location_error(folder_uri: String, err: CxError, cx: &mut App) {
    ASKED.with(|a| a.borrow_mut().clear());
    location_failed(folder_uri, err, cx);
}

/// Open the Connect dialog for the same machine, ready for another user
/// name (accounts.ts `signInAsAnother`).
pub fn sign_in_as_another(uri: &str, cx: &mut App) {
    let Some(r) = parse_remote(uri) else {
        show_with(String::new(), None, false, cx);
        return;
    };
    let host = if r.host.contains(':') && !r.host.starts_with('[') { format!("[{}]", r.host) } else { r.host.clone() };
    let port = if r.port.is_empty() { String::new() } else { format!(":{}", r.port) };
    show_with(format!("{}://{host}{port}/", r.scheme), Some(r.scheme), true, cx);
}

// ---- the dialog ----

pub struct ConnectDialog {
    scheme: String,
    host: Entity<TextInput>,
    port: Entity<TextInput>,
    path: Entity<TextInput>,
    user: Entity<TextInput>,
    password: Entity<TextInput>,
    key_path: Entity<TextInput>,
    anonymous: bool,
    remember: bool,
    save: bool,
    busy: bool,
    error: Option<String>,
    focus: FocusHandle,
    focused: bool,
    focus_user: bool,
    /// Tab was pressed in this field: focus the next one on render.
    next_field: Option<Field>,
    _subs: Vec<Subscription>,
}

#[derive(Clone, Copy, PartialEq)]
enum Field {
    Host,
    Port,
    Path,
    User,
    Password,
    KeyPath,
}

impl ConnectDialog {
    fn new(host: String, scheme: Option<String>, focus_user: bool, cx: &mut Context<Self>) -> ConnectDialog {
        let mk = |cx: &mut Context<Self>, masked: bool| {
            cx.new(|cx| {
                let mut i = TextInput::new(cx);
                i.tab_completes = true;
                if masked {
                    i = i.masked();
                }
                i
            })
        };
        let inputs = [mk(cx, false), mk(cx, false), mk(cx, false), mk(cx, false), mk(cx, true), mk(cx, false)];
        let fields = [Field::Host, Field::Port, Field::Path, Field::User, Field::Password, Field::KeyPath];
        let subs = inputs
            .iter()
            .zip(fields)
            .map(|(input, f)| {
                cx.subscribe(input, move |d: &mut ConnectDialog, _, e: &TextInputEvent, cx| match e {
                    TextInputEvent::Changed(text) => {
                        if f == Field::Host {
                            d.apply_pasted(text.clone(), cx);
                        }
                        d.error = None;
                        cx.notify();
                    }
                    TextInputEvent::Submit => d.submit(cx),
                    TextInputEvent::Cancel => close_dialog(cx),
                    TextInputEvent::Complete => {
                        d.next_field = Some(f);
                        cx.notify();
                    }
                    _ => cx.notify(),
                })
            })
            .collect();
        let [host_i, port, path, user, password, key_path] = inputs;
        let mut d = ConnectDialog {
            scheme: scheme.filter(|s| protocol(s).is_some()).unwrap_or_else(|| "smb".into()),
            host: host_i,
            port,
            path,
            user,
            password,
            key_path,
            anonymous: false,
            remember: true,
            save: true,
            busy: false,
            error: None,
            focus: cx.focus_handle(),
            focused: false,
            focus_user,
            next_field: None,
            _subs: subs,
        };
        d.host.update(cx, |i, cx| i.set_text(host.clone(), cx));
        d.apply_pasted(host, cx);
        d.update_placeholders(cx);
        d
    }

    /// Pasting a full URI fills in everything.
    fn apply_pasted(&mut self, text: String, cx: &mut Context<Self>) {
        let Some(p) = parse_pasted(&text) else { return };
        let s = match p.scheme.as_str() {
            "webdavs" | "https" => "davs".to_string(),
            "webdav" | "http" => "dav".to_string(),
            "ssh" => "sftp".to_string(),
            other => other.to_string(),
        };
        if protocol(&s).is_some() {
            self.scheme = s;
        }
        if let Some(u) = p.user {
            self.user.update(cx, |i, cx| i.set_text(u, cx));
        }
        if let Some(pt) = p.port {
            self.port.update(cx, |i, cx| i.set_text(pt, cx));
        }
        if let Some(path) = p.path {
            self.path.update(cx, |i, cx| i.set_text(path, cx));
        }
        let host = p.host;
        self.host.update(cx, |i, cx| i.set_text(host, cx));
        self.update_placeholders(cx);
    }

    fn update_placeholders(&mut self, cx: &mut Context<Self>) {
        let s3 = self.scheme == "s3";
        let host_ph = if s3 { "s3.eu-west-1.amazonaws.com, <account>.r2.cloudflarestorage.com" } else { "nas.local, 192.168.1.20, host.tailnet.ts.net or a full URI" };
        let path_ph = match self.scheme.as_str() {
            "smb" => "Share/folder",
            "s3" => "my-bucket/photos",
            _ => "/home/me",
        };
        let port_ph = protocol(&self.scheme).map(|p| p.port.to_string()).unwrap_or_default();
        self.host.update(cx, |i, cx| {
            i.placeholder = host_ph.into();
            cx.notify()
        });
        self.path.update(cx, |i, cx| {
            i.placeholder = path_ph.into();
            cx.notify()
        });
        self.port.update(cx, |i, cx| {
            i.placeholder = port_ph.into();
            cx.notify()
        });
        self.key_path.update(cx, |i, cx| {
            i.placeholder = "~/.ssh/id_ed25519".into();
            cx.notify()
        });
    }

    fn text(&self, i: &Entity<TextInput>, cx: &App) -> String {
        i.read(cx).text()
    }

    fn uri(&self, cx: &App) -> String {
        let host = self.text(&self.host, cx);
        if host.trim().is_empty() {
            return String::new();
        }
        let user = if self.anonymous { String::new() } else { self.text(&self.user, cx) };
        build_uri(&self.scheme, &host, &self.text(&self.port, cx), &user, &self.text(&self.path, cx))
    }

    /// The inputs on screen, in tab order.
    fn visible_fields(&self) -> Vec<Field> {
        let mut v = vec![Field::Host, Field::Port, Field::Path];
        if self.scheme != "peer" && !self.anonymous {
            v.extend([Field::User, Field::Password]);
            if self.scheme == "sftp" {
                v.push(Field::KeyPath);
            }
        }
        v
    }

    fn input(&self, f: Field) -> &Entity<TextInput> {
        match f {
            Field::Host => &self.host,
            Field::Port => &self.port,
            Field::Path => &self.path,
            Field::User => &self.user,
            Field::Password => &self.password,
            Field::KeyPath => &self.key_path,
        }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let uri = self.uri(cx);
        if uri.is_empty() || self.busy {
            return;
        }
        self.busy = true;
        self.error = None;
        cx.notify();
        let user = self.text(&self.user, cx);
        let password = self.text(&self.password, cx);
        let key_path = self.text(&self.key_path, cx).trim().to_string();
        let key_path = if self.scheme == "sftp" { key_path } else { String::new() };
        let creds = if self.anonymous || self.scheme == "peer" || (user.is_empty() && password.is_empty() && key_path.is_empty()) {
            None
        } else {
            let secret = if !key_path.is_empty() {
                Secret::Key { path: key_path, passphrase: (!password.is_empty()).then_some(password) }
            } else if !password.is_empty() {
                Secret::Password { password }
            } else {
                Secret::None
            };
            Some(Credentials { user, secret })
        };
        let remember = self.remember;
        let save = self.save;
        let host = self.text(&self.host, cx).trim().to_string();
        let path = self.text(&self.path, cx).trim().to_string();
        cx.spawn(async move |this, cx| {
            let r = try_connect(uri.clone(), creds, remember, cx).await;
            let _ = this.update(cx, |d, cx| {
                d.busy = false;
                d.focused = false; // the host-key prompt took focus
                match r {
                    Err(e) => {
                        d.error = Some(e.error);
                        cx.notify();
                    }
                    Ok(()) => {
                        if save && !Settings::get(cx).servers.iter().any(|s| s.uri == uri) {
                            let name = if path.is_empty() { host.clone() } else { format!("{host}/{}", path.trim_start_matches('/')) };
                            let u = uri.clone();
                            Settings::update(cx, |s| s.servers.push(SavedServer { name, uri: u }));
                        }
                        let me = cx.entity_id();
                        if close_if_current(me, cx) {
                            ws(cx).update(cx, |w, cx| w.navigate_active(&uri, cx));
                        }
                    }
                }
            });
        })
        .detach();
    }

    fn protocol_menu(&self, position: gpui::Point<gpui::Pixels>, cx: &mut Context<Self>) {
        let me = cx.entity().downgrade();
        let items = PROTOCOLS
            .iter()
            .map(|p| {
                let me = me.clone();
                let scheme = p.scheme;
                MenuItem::new(p.label, move |_, cx| {
                    let _ = me.update(cx, |d, cx| {
                        d.scheme = scheme.to_string();
                        d.update_placeholders(cx);
                        cx.notify();
                    });
                })
                .checked(self.scheme == p.scheme)
            })
            .collect();
        state::open_menu(cx, items, position);
    }
}

impl ConnectDialog {
    fn render_body(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let t = *Theme::get(cx);
        let s3 = self.scheme == "s3";
        let label = protocol(&self.scheme).map(|p| p.label).unwrap_or("");
        let uri = self.uri(cx);
        let has_key = !self.text(&self.key_path, cx).trim().is_empty() && self.scheme == "sftp";

        let cloud = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .pb(px(12.))
            .mb(px(12.))
            .border_b_1()
            .border_color(t.stroke)
            .child(div().text_color(t.text3).child("Cloud:"))
            .children([("gdrive", "Google Drive"), ("dropbox", "Dropbox"), ("onedrive", "OneDrive")].into_iter().map(|(id, l)| {
                div()
                    .id(SharedString::from(format!("cloud-{id}")))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .h(px(28.))
                    .px(px(10.))
                    .rounded(px(6.))
                    .bg(t.layer2)
                    .border_1()
                    .border_color(t.stroke_strong)
                    .cursor_pointer()
                    .hover(|s| s.bg(t.hover))
                    .child(icon(Icon::Cloud, px(14.), t.text2))
                    .child(l)
                    .on_click(move |_, _, cx| {
                        close_dialog(cx);
                        super::cloud::ask(Some(id), true, None, cx);
                    })
            }));

        let select = div()
            .id("protocol")
            .flex()
            .items_center()
            .justify_between()
            .h(px(32.))
            .px(px(10.))
            .rounded(px(6.))
            .bg(t.layer2)
            .border_1()
            .border_color(t.stroke_strong)
            .cursor_pointer()
            .child(label)
            .child(icon(Icon::ChevronDown, px(14.), t.text2))
            .on_click(cx.listener(|d, e: &gpui::ClickEvent, _, cx| d.protocol_menu(e.position(), cx)));

        let mut body = div()
            .flex()
            .flex_col()
            .child(cloud)
            .child(labeled("Protocol", select, cx))
            .child(
                div()
                    .flex()
                    .gap(px(10.))
                    .child(div().w(gpui::relative(0.74)).flex_none().child(labeled("Server", field(&self.host, window, cx), cx)))
                    .child(div().flex_1().min_w_0().child(labeled("Port", field(&self.port, window, cx), cx))),
            )
            .child(labeled(if s3 { "Bucket (optional)" } else { "Folder (optional)" }, field(&self.path, window, cx), cx));
        if self.scheme != "peer" {
            body = body.child(
                div().mb(px(12.)).child(checkbox("anon", self.anonymous, "Connect as guest", cx, cx.listener(|d, _, _, cx| {
                    d.anonymous = !d.anonymous;
                    cx.notify();
                }))),
            );
            if !self.anonymous {
                body = body.child(
                    div()
                        .flex()
                        .gap(px(10.))
                        .child(div().flex_1().min_w_0().child(labeled(if s3 { "Access key ID" } else { "User" }, field(&self.user, window, cx), cx)))
                        .child(div().flex_1().min_w_0().child(labeled(
                            if s3 {
                                "Secret access key"
                            } else if has_key {
                                "Key passphrase"
                            } else {
                                "Password"
                            },
                            field(&self.password, window, cx),
                            cx,
                        ))),
                );
                if self.scheme == "sftp" {
                    body = body.child(labeled("Private key file (optional — ssh-agent and ~/.ssh keys are tried automatically)", field(&self.key_path, window, cx), cx));
                }
                body = body.child(div().mb(px(12.)).child(checkbox(
                    "remember",
                    self.remember,
                    format!("Remember password in the {}", keychain_name()),
                    cx,
                    cx.listener(|d, _, _, cx| {
                        d.remember = !d.remember;
                        cx.notify();
                    }),
                )));
            }
        }
        body = body.child(div().mb(px(12.)).child(checkbox("save", self.save, "Add to the sidebar", cx, cx.listener(|d, _, _, cx| {
            d.save = !d.save;
            cx.notify();
        }))));
        if let Some(e) = &self.error {
            body = body.child(div().mb(px(8.)).text_color(t.danger).child(e.clone()));
        }
        if !uri.is_empty() {
            body = body.child(div().text_size(px(12.)).text_color(t.text3).child(uri));
        }
        body
    }
}

impl Render for ConnectDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Tab moves to the next field on screen.
        if let Some(f) = self.next_field.take() {
            let v = self.visible_fields();
            let i = v.iter().position(|x| *x == f).map(|i| (i + 1) % v.len()).unwrap_or(0);
            let input = self.input(v[i]).clone();
            input.update(cx, |i, cx| {
                i.select_all_text(cx);
                i.focus(window, cx)
            });
        }
        // First show, or back from the host-key prompt: focus a field.
        if (!self.focused || !self.focus.contains_focused(window, cx)) && state::ui(cx).menu.is_none() {
            let first = !self.focused;
            self.focused = true;
            let target = if first && self.focus_user { self.user.clone() } else { self.host.clone() };
            if !target.read(cx).is_focused(window) && !self.visible_fields().iter().any(|f| self.input(*f).read(cx).is_focused(window)) {
                target.update(cx, |i, cx| {
                    if first && self.focus_user {
                        i.select_all_text(cx);
                    }
                    i.focus(window, cx)
                });
            }
        }
        let uri_empty = self.uri(cx).is_empty();
        let busy = self.busy;
        let footer = div()
            .flex()
            .gap(px(8.))
            .child(button("cancel", "Cancel", ButtonKind::Secondary, cx).on_click(|_, _, cx| close_dialog(cx)))
            .child(
                button("connect", if busy { "Connecting…" } else { "Connect" }, ButtonKind::Primary, cx)
                    .when(uri_empty || busy, |b| b.opacity(0.5))
                    .on_click(cx.listener(|d, _, _, cx| d.submit(cx))),
            )
            .into_any_element();
        let body = self.render_body(window, cx);
        modal_frame("Connect to server", 480., &self.focus, body, Some(footer), cx).on_action(cx.listener(|d, _: &ModalConfirm, _, cx| d.submit(cx)))
    }
}

/// Open the Connect dialog, optionally with a server (name, address or full URI) filled in.
pub fn show(prefill: Option<String>, _: &mut Window, cx: &mut App) {
    show_with(prefill.unwrap_or_default(), None, false, cx);
}

/// Open the Connect dialog with a server and protocol filled in;
/// `focus_user` lands in the user field (signing in as someone else).
pub fn show_with(host: String, scheme: Option<String>, focus_user: bool, cx: &mut App) {
    let view = cx.new(|cx| ConnectDialog::new(host, scheme, focus_user, cx));
    state::open_dialog(cx, view.into());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uris() {
        assert_eq!(build_uri("smb", "nas.local", "", "", ""), "smb://nas.local/");
        assert_eq!(build_uri("smb", "nas.local", "445", "me", "Share/a b"), "smb://me@nas.local/Share/a%20b");
        assert_eq!(build_uri("sftp", "sftp://host.example/x", "2222", "", "/srv"), "sftp://host.example:2222/srv");
        assert_eq!(build_uri("sftp", "fe80::1", "", "", ""), "sftp://[fe80::1]/");
        let p = parse_pasted("ssh://bob%40x@host.example:2222/home/bob").unwrap();
        assert_eq!((p.scheme.as_str(), p.user.as_deref(), p.host.as_str(), p.port.as_deref(), p.path.as_deref()), ("ssh", Some("bob@x"), "host.example", Some("2222"), Some("/home/bob")));
        assert!(parse_pasted("nas.local").is_none());
        let r = parse_remote("sftp://me@[fe80::1]:22/x").unwrap();
        assert_eq!((r.host.as_str(), r.port.as_str(), r.user.as_str()), ("[fe80::1]", "22", "me"));
        assert!(parse_remote("peer://abc/").is_none());
    }
}
