//! Add a Google Drive, Dropbox or OneDrive account: paste the app's client
//! ID once (kept in the data folder's `cloud.json`, shared with the Tauri
//! app), then sign in through the system browser. A port of
//! CloudDialog.svelte and the Tauri app's cmd/cloud.rs.

use crate::backend::{self, error_text};
use crate::icons::{icon, Icon};
use crate::settings::{SavedServer, Settings};
use crate::state::{self, close_dialog};
use crate::theme::Theme;
use crate::ui::modal::{labeled, modal_frame, ModalConfirm};
use crate::ui::text_input::{field, TextInput, TextInputEvent};
use crate::ui::{button, ButtonKind};
use crate::workspace::ws;
use cx_cloud::{ClientConfig, CloudConnector, Service};
use cx_core::{CxError, Location, Scheme};
use gpui::{div, prelude::*, px, App, Context, Entity, FocusHandle, SharedString, Subscription, Window};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

pub fn is_cloud_scheme(s: &str) -> bool {
    Service::from_scheme(s).is_some()
}

// ---- app registrations (cloud.json) ----

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(rename_all = "camelCase")]
struct SavedClient {
    client_id: String,
    #[serde(default)]
    client_secret: Option<String>,
}

fn config_file(cx: &App) -> PathBuf {
    backend::engine(cx).data_dir.join("cloud.json")
}

fn load(path: &Path) -> HashMap<String, SavedClient> {
    std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn config_for(s: Service, saved: &SavedClient) -> ClientConfig {
    let mut c = ClientConfig::new(s, saved.client_id.trim());
    if let Some(secret) = saved.client_secret.as_deref().filter(|x| !x.trim().is_empty()) {
        c = c.with_secret(secret.trim());
    }
    c
}

/// The registration in effect: `cloud.json` first, then the `CX_*` env vars
/// (what the engine registered its connectors with).
fn client_for(s: Service, cx: &App) -> Option<ClientConfig> {
    load(&config_file(cx))
        .get(s.scheme())
        .filter(|c| !c.client_id.trim().is_empty())
        .map(|c| config_for(s, c))
        .or_else(|| ClientConfig::from_env(s))
}

fn scheme_of(s: Service) -> Scheme {
    Scheme::parse(s.scheme()).expect("cloud schemes are core schemes")
}

/// Save (or clear, with an empty ID) the registration and swap in a
/// connector that uses it.
fn set_client(s: Service, client_id: &str, secret: Option<String>, cx: &App) -> Result<(), CxError> {
    let file = config_file(cx);
    let mut saved = load(&file);
    let entry = SavedClient { client_id: client_id.trim().to_string(), client_secret: secret.filter(|x| !x.trim().is_empty()) };
    let config = if entry.client_id.is_empty() {
        saved.remove(s.scheme());
        ClientConfig::from_env(s)
    } else {
        let c = config_for(s, &entry);
        saved.insert(s.scheme().to_string(), entry);
        Some(c)
    };
    let engine = backend::engine(cx);
    let connector = CloudConnector::new(s, scheme_of(s)).with_store(engine.vfs.credentials().clone()).with_client(config);
    engine.vfs.register(std::sync::Arc::new(connector));
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let bytes = serde_json::to_vec_pretty(&saved).map_err(|e| CxError::Io(e.to_string()))?;
    std::fs::write(&file, bytes).map_err(|e| CxError::Io(format!("cannot save {}: {e}", file.display())))
}

struct Help {
    url: &'static str,
    steps: &'static str,
}

fn help(s: Service) -> Help {
    match s {
        Service::GDrive => Help {
            url: "https://console.cloud.google.com/apis/credentials",
            steps: "Google Cloud Console → enable the Google Drive API → OAuth consent screen (add yourself as a test user) → Credentials → Create OAuth client ID → Desktop app. Paste the client ID and secret.",
        },
        Service::Dropbox => Help {
            url: "https://www.dropbox.com/developers/apps",
            steps: "Dropbox App Console → Create app (Scoped access, Full Dropbox) → Permissions: files.content.read/write, files.metadata.read/write, account_info.read → Settings: add redirect URI http://127.0.0.1:47480/callback. Paste the App key.",
        },
        Service::OneDrive => Help {
            url: "https://entra.microsoft.com/#view/Microsoft_AAD_RegisteredApps/ApplicationsListBlade",
            steps: "Microsoft Entra → App registrations → New (any org directory + personal accounts) → Authentication: Mobile and desktop, redirect http://127.0.0.1/callback, allow public client flows → API permissions: Files.ReadWrite.All, User.Read, offline_access. Paste the Application (client) ID.",
        },
    }
}

// ---- the dialog ----

pub struct CloudDialog {
    service: Service,
    client_id: Entity<TextInput>,
    secret: Entity<TextInput>,
    editing: bool,
    busy: bool,
    error: Option<String>,
    navigate: bool,
    on_done: Option<Rc<dyn Fn(&mut App)>>,
    focus: FocusHandle,
    focused: bool,
    _subs: Vec<Subscription>,
}

impl CloudDialog {
    fn needs_id(&self, cx: &App) -> bool {
        self.editing || client_for(self.service, cx).is_none_or(|c| c.client_id.is_empty())
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.error = None;
        let s = self.service;
        if self.needs_id(cx) {
            let id = self.client_id.read(cx).text().trim().to_string();
            if id.is_empty() {
                self.error = Some(if s == Service::Dropbox { "Paste the App key first." } else { "Paste the client ID first." }.into());
                cx.notify();
                return;
            }
            let secret = self.secret.read(cx).text().trim().to_string();
            if let Err(e) = set_client(s, &id, (!secret.is_empty()).then_some(secret), cx) {
                self.error = Some(error_text(&e));
                cx.notify();
                return;
            }
            self.editing = false;
        }
        let Some(client) = client_for(s, cx) else { return };
        self.busy = true;
        self.focused = false;
        cx.notify();
        let start = backend::run(cx, move |_| async move { cx_cloud::start_authorization(s, &client).await });
        cx.spawn(async move |this, cx| {
            let result: Result<String, CxError> = async {
                let req = start.await?;
                let url = req.url.clone();
                cx.update(|cx| cx.open_url(&url));
                let finish = cx.update(|cx| {
                    backend::run(cx, move |e| async move {
                        let signed = req.wait(Duration::from_secs(300)).await?;
                        let ep = signed.endpoint(scheme_of(s));
                        let creds = signed.credentials();
                        e.vfs.credentials().set(&ep, &creds, true)?;
                        e.vfs.clear_failure(&ep);
                        e.vfs.connect(&ep, Some(creds)).await?;
                        Ok::<_, CxError>(Location::remote(ep, "/").uri())
                    })
                });
                finish.await
            }
            .await;
            let _ = this.update(cx, |d, cx| {
                d.busy = false;
                match result {
                    Ok(uri) => {
                        let rest = uri.split_once("://").map(|(_, r)| r).unwrap_or(&uri);
                        let account = percent_encoding::percent_decode_str(rest.split('/').next().unwrap_or(rest)).decode_utf8_lossy().into_owned();
                        if !Settings::get(cx).servers.iter().any(|sv| sv.uri == uri) {
                            let (name, u) = (format!("{} ({account})", s.label()), uri.clone());
                            Settings::update(cx, |st| st.servers.push(SavedServer { name, uri: u }));
                        }
                        let me = cx.entity_id();
                        let (navigate, done) = (d.navigate, d.on_done.clone());
                        super::connect::close_if_current(me, cx);
                        if navigate {
                            ws(cx).update(cx, |w, cx| w.navigate_active(&uri, cx));
                        }
                        if let Some(f) = done {
                            f(cx);
                        }
                    }
                    Err(e) => {
                        let text = error_text(&e);
                        d.error = Some(if matches!(e, CxError::Cancelled) || text.to_lowercase().contains("cancel") {
                            "Sign-in was cancelled or timed out.".into()
                        } else {
                            text
                        });
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn pick(&mut self, s: Service, cx: &mut Context<Self>) {
        self.service = s;
        self.error = None;
        self.editing = false;
        self.client_id.update(cx, |i, cx| i.set_text("", cx));
        self.secret.update(cx, |i, cx| i.set_text("", cx));
        self.focused = false;
        cx.notify();
    }
}

impl Render for CloudDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let needs_id = self.needs_id(cx);
        if !self.focused || (!self.focus.contains_focused(window, cx) && state::ui(cx).menu.is_none()) {
            self.focused = true;
            if needs_id && !self.busy {
                let i = self.client_id.clone();
                i.update(cx, |i, cx| i.focus(window, cx));
            } else {
                window.focus(&self.focus, cx);
            }
        }
        let t = *Theme::get(cx);
        let s = self.service;
        let busy = self.busy;
        let services = div().flex().gap(px(8.)).mb(px(12.)).children(Service::ALL.into_iter().map(|sv| {
            let active = sv == s;
            let configured = client_for(sv, cx).is_some_and(|c| !c.client_id.is_empty());
            div()
                .id(SharedString::from(format!("svc-{}", sv.scheme())))
                .flex()
                .flex_col()
                .flex_1()
                .items_center()
                .gap(px(4.))
                .py(px(12.))
                .px(px(6.))
                .rounded(px(8.))
                .border_1()
                .border_color(if active { t.accent } else { t.stroke_strong })
                .when(active, |d| d.shadow_sm())
                .bg(t.layer2)
                .when(!busy, |d| d.cursor_pointer().hover(|st| st.bg(t.hover)))
                .child(icon(Icon::Cloud, px(20.), if active { t.accent } else { t.text2 }))
                .child(sv.label())
                .child(div().text_size(px(11.)).text_color(t.text3).child(if configured { "Ready" } else { "Needs client ID" }))
                .when(!busy, |d| d.on_click(cx.listener(move |d, _, _, cx| d.pick(sv, cx))))
        }));

        let link = |id: &'static str, label: &'static str| {
            div().id(id).text_color(t.accent).cursor_pointer().hover(|st| st.underline()).child(label)
        };
        let mut body = div().flex().flex_col().child(services);
        if needs_id {
            let h = help(s);
            let url = h.url;
            body = body
                .child(
                    div()
                        .mb(px(12.))
                        .text_color(t.text2)
                        .child(format!("{} only lets registered apps in, so Cross Explore uses your own (free) app registration. {}", s.label(), h.steps))
                        .child(link("console", "Open console").on_click(move |_, _, cx| cx.open_url(url))),
                )
                .child(labeled(if s == Service::Dropbox { "App key" } else { "Client ID" }, field(&self.client_id, window, cx), cx));
            if s == Service::GDrive {
                body = body.child(labeled("Client secret", field(&self.secret, window, cx), cx));
            }
            let (a, b) = s.env_vars();
            body = body.child(div().mb(px(8.)).text_size(px(12.)).text_color(t.text3).child(format!(
                "Or set {a}{} in the environment.",
                b.map(|b| format!(" / {b}")).unwrap_or_default()
            )));
        } else {
            body = body.child(
                div()
                    .mb(px(8.))
                    .text_color(t.text2)
                    .child(format!("Your browser opens to sign in to {}. Come back here when it says you're done.", s.label()))
                    .child(link("change-id", "Change client ID").on_click(cx.listener(move |d, _, _, cx| {
                        d.editing = true;
                        let id = client_for(s, cx).map(|c| c.client_id).unwrap_or_default();
                        d.client_id.update(cx, |i, cx| i.set_text(id, cx));
                        d.focused = false;
                        cx.notify();
                    }))),
            );
        }
        if busy && !needs_id {
            body = body.child(div().flex().items_center().gap(px(8.)).mb(px(8.)).child(crate::ui::spinner(14., cx)).child("Waiting for the browser…"));
        }
        if let Some(e) = &self.error {
            body = body.child(div().text_color(t.danger).child(e.clone()));
        }
        let footer = div()
            .flex()
            .gap(px(8.))
            .child(button("cancel", "Cancel", ButtonKind::Secondary, cx).on_click(|_, _, cx| close_dialog(cx)))
            .child(
                button("signin", if busy { "Signing in…" } else { "Sign in with browser" }, ButtonKind::Primary, cx)
                    .when(busy, |b| b.opacity(0.5))
                    .on_click(cx.listener(|d, _, _, cx| d.submit(cx))),
            )
            .into_any_element();
        modal_frame("Add cloud account", 500., &self.focus, body, Some(footer), cx).on_action(cx.listener(|d, _: &ModalConfirm, _, cx| d.submit(cx)))
    }
}

/// Open the dialog for `service` ("gdrive", "dropbox", "onedrive"; default
/// Google Drive). On success the account is added to the sidebar, opened
/// when `navigate` is set, and `on_done` runs.
pub fn ask(service: Option<&str>, navigate: bool, on_done: Option<Rc<dyn Fn(&mut App)>>, cx: &mut App) {
    let service = service.and_then(Service::from_scheme).unwrap_or(Service::GDrive);
    let view = cx.new(|cx| {
        let client_id = cx.new(TextInput::new);
        let secret = cx.new(|cx| TextInput::new(cx).masked());
        let subs = [client_id.clone(), secret.clone()]
            .into_iter()
            .map(|i| {
                cx.subscribe(&i, |d: &mut CloudDialog, _, e: &TextInputEvent, cx| match e {
                    TextInputEvent::Submit => d.submit(cx),
                    TextInputEvent::Cancel => close_dialog(cx),
                    _ => cx.notify(),
                })
            })
            .collect();
        CloudDialog { service, client_id, secret, editing: false, busy: false, error: None, navigate, on_done, focus: cx.focus_handle(), focused: false, _subs: subs }
    });
    state::open_dialog(cx, view.into());
}

pub fn show(_: &mut Window, cx: &mut App) {
    ask(None, true, None, cx);
}
