//! Settings: a port of SettingsDialog.svelte with its Shortcuts
//! (ShortcutsSettings.svelte) and Previews (PreviewSettings.svelte) pages.
//! Every control writes straight to `Settings`, so changes apply live (the
//! theme and key bindings are rebuilt by the app's settings observer).

use super::controls::{add_row, card, empty_note, entry, group, group_title, link, remove_button, select, small_button, srow};
use crate::backend::{self, error_text};
use crate::commands::{self, Command, COMMANDS};
use crate::default_app;
use crate::folder::SHARING_URI;
use crate::icons::{icon, icon_bold, Icon};
use crate::settings::{Keymap, Settings, ViewMode};
use crate::state::{self, close_dialog, toast, toast_error, AppState};
use crate::theme::Theme;
use crate::ui::modal::modal_frame;
use crate::ui::text_input::{TextInput, TextInputEvent};
use crate::ui::{button, checkbox, toggle, ButtonKind};
use crate::workspace::ws;
use cx_engine::{Engine, PeerStatus};
use gpui::{
    div, img, point, prelude::*, px, AnyElement, App, ClipboardItem, Context, Div, Entity, FocusHandle, FontWeight, Image, ImageFormat, Keystroke, MouseButton, ScrollHandle, SharedString,
    Subscription, Window,
};
use std::future::Future;
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    General,
    Shortcuts,
    Previews,
    Sharing,
    Network,
    About,
}

const SECTIONS: [(Section, &str, Icon); 6] = [
    (Section::General, "General", Icon::Settings),
    (Section::Shortcuts, "Shortcuts", Icon::Command),
    (Section::Previews, "Previews", Icon::Eye),
    (Section::Sharing, "Sharing & devices", Icon::Laptop),
    (Section::Network, "Servers", Icon::Server),
    (Section::About, "About", Icon::Info),
];

/// The ways a file type can be previewed (previewKinds.ts' PREVIEW_AS).
const PREVIEW_AS: [(&str, &str); 7] = [("text", "Text"), ("image", "Image"), ("video", "Video"), ("audio", "Audio"), ("pdf", "PDF"), ("font", "Font"), ("html", "Web page")];

static APP_ICON: &[u8] = include_bytes!("../../../../app/src-tauri/icons/128x128.png");

pub struct SettingsDialog {
    section: Section,
    focus: FocusHandle,
    focused: bool,
    panel_scroll: ScrollHandle,
    // Shortcuts
    query: Entity<TextInput>,
    only_custom: bool,
    recording: Option<&'static str>,
    // Previews
    new_ext: Entity<TextInput>,
    new_as: &'static str,
    // Sharing
    code: Option<String>,
    app_icon: Arc<Image>,
    // General: who opens folders (asked when the dialog opens, and after a change)
    default_app: default_app::State,
    _subs: Vec<Subscription>,
}

/// Open Settings; `page` picks the first page ("shortcuts" / "keyboard",
/// "previews", "sharing", "network" / "servers", "about").
pub fn show(page: Option<&str>, _: &mut Window, cx: &mut App) {
    let section = match page.unwrap_or("general") {
        "shortcuts" | "keyboard" | "keys" => Section::Shortcuts,
        "previews" | "preview" => Section::Previews,
        "sharing" | "devices" => Section::Sharing,
        "network" | "servers" => Section::Network,
        "about" => Section::About,
        _ => Section::General,
    };
    let view = cx.new(|cx: &mut Context<SettingsDialog>| {
        let query = cx.new(|cx| TextInput::new(cx).with_placeholder("Search commands or keys"));
        let new_ext = cx.new(|cx| TextInput::new(cx).with_placeholder("Extension, e.g. log2"));
        let mut subs = vec![
            cx.observe(&Settings::entity(cx), |_, _, cx| cx.notify()),
            cx.observe(&AppState::get(cx).devices.clone(), |_, _, cx| cx.notify()),
            cx.subscribe(&query, |_, _, e: &TextInputEvent, cx| match e {
                TextInputEvent::Cancel => close_dialog(cx),
                _ => cx.notify(),
            }),
            cx.subscribe(&new_ext, |d: &mut SettingsDialog, _, e: &TextInputEvent, cx| match e {
                TextInputEvent::Submit => d.add_preview_type(cx),
                TextInputEvent::Cancel => close_dialog(cx),
                _ => cx.notify(),
            }),
        ];
        // Leaving while a shortcut is being recorded must give the keys back.
        subs.push(cx.on_release(|d: &mut SettingsDialog, cx| {
            if d.recording.is_some() {
                state::update_ui(cx, |u| u.recording_keys = false);
            }
        }));
        SettingsDialog {
            section,
            focus: cx.focus_handle(),
            focused: false,
            panel_scroll: ScrollHandle::new(),
            query,
            only_custom: false,
            recording: None,
            new_ext,
            new_as: "text",
            code: None,
            app_icon: Arc::new(Image::from_bytes(ImageFormat::Png, APP_ICON.to_vec())),
            default_app: default_app::state(),
            _subs: subs,
        }
    });
    // While recording, the next key press is the new shortcut: catch it
    // before key bindings (Escape would close the dialog, ⌘W a tab…).
    let weak = view.downgrade();
    let intercept = cx.intercept_keystrokes(move |e, _, cx| {
        let Some(this) = weak.upgrade() else { return };
        let Some(id) = this.read(cx).recording else { return };
        cx.stop_propagation();
        let Some(combo) = combo_of(&e.keystroke) else { return };
        this.update(cx, |d, cx| {
            d.stop_recording(cx);
            if combo != "Escape" {
                add_key(id, &combo, cx);
            }
        });
    });
    view.update(cx, |d, _| d._subs.push(intercept));
    state::open_dialog(cx, view.into());
}

impl SettingsDialog {
    fn go(&mut self, s: Section, cx: &mut Context<Self>) {
        if self.section != s {
            self.section = s;
            self.panel_scroll.set_offset(point(px(0.), px(0.)));
            self.stop_recording(cx);
            cx.notify();
        }
    }

    fn start_recording(&mut self, id: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        self.recording = Some(id);
        // Keep typed keys away from the search field.
        window.focus(&self.focus, cx);
        state::update_ui(cx, |u| u.recording_keys = true);
        cx.notify();
    }

    fn stop_recording(&mut self, cx: &mut Context<Self>) {
        if self.recording.take().is_some() {
            state::update_ui(cx, |u| u.recording_keys = false);
            cx.notify();
        }
    }

    fn add_preview_type(&mut self, cx: &mut Context<Self>) {
        let raw = self.new_ext.read(cx).text();
        let ext = raw.trim().trim_start_matches('.').to_lowercase();
        if ext.is_empty() || ext.contains(|c: char| c.is_whitespace() || c == '/' || c == '\\') {
            return;
        }
        let kind = self.new_as.to_string();
        Settings::update(cx, |d| {
            d.preview_as.insert(ext, kind);
        });
        self.new_ext.update(cx, |i, cx| i.set_text("", cx));
        cx.notify();
    }

    // ---- General ----

    fn general(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let s = Settings::get(cx).clone();
        let t = *Theme::get(cx);

        let choice = |km: Keymap, title: &'static str, text: &'static str| {
            let on = s.keymap == km;
            div()
                .id(SharedString::from(format!("keymap-{title}")))
                .relative()
                .flex()
                .flex_col()
                .gap(px(4.))
                .flex_1()
                .min_w_0()
                .px(px(13.))
                .py(px(12.))
                .bg(if on { t.accent_soft } else { t.layer2 })
                .text_size(px(11.5))
                .line_height(px(16.))
                .text_color(t.text3)
                .cursor_pointer()
                .child(div().text_size(px(13.)).font_weight(FontWeight::BOLD).text_color(if on { t.accent } else { t.text }).child(title))
                .child(text)
                .when(on, |d| {
                    d.child(
                        div()
                            .absolute()
                            .top(px(10.))
                            .right(px(10.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(15.))
                            .rounded_full()
                            .bg(t.accent)
                            .child(icon_bold(Icon::Check, px(10.), t.accent_text)),
                    )
                })
                .on_click(move |_, _, cx| Settings::update(cx, |d| d.keymap = km))
        };
        let choices = div()
            .flex()
            .gap(px(1.))
            .bg(t.stroke)
            .child(choice(Keymap::Finder, "Finder", "↩ renames, ⌘O / ⌘↓ opens, ⌘⌫ to Trash, ⌘[ ⌘] back/forward, ⌘1–4 views, ⌘I Get Info."))
            .child(choice(Keymap::Explorer, "Explorer", "Enter opens, F2 renames, Delete / Shift+Delete, Alt+←/→/↑, Backspace back, F5 refresh, Alt+Enter Properties."))
            .child(choice(Keymap::Commander, "Commander", "Explorer keys plus F3 view, F5 copy, F6 move, F7 new folder, F8 delete, Tab switch pane, Insert select."));

        let customize = small_button("customize", "Customize…", cx).on_click(cx.listener(|d, _, _, cx| d.go(Section::Shortcuts, cx)));
        let auto_label: SharedString =
            format!("Follow the keys above ({})", if s.keymap == Keymap::Commander { "filters" } else { "jumps to the item" }).into();
        let typing = select(
            "type-action",
            vec![("auto", auto_label), ("select", "Jumps to the matching item".into()), ("filter", "Filters the list".into())],
            s.type_action.as_deref().map(|a| if a == "filter" { "filter" } else { "select" }).unwrap_or("auto"),
            cx,
            |v, _, cx| Settings::update(cx, |d| d.type_action = if v == "auto" { None } else { Some(v.to_string()) }),
        );
        let keyboard = group(
            "Keyboard",
            vec![
                choices.into_any_element(),
                srow("Your own shortcuts", Some("Change the key for any command".into()), customize, cx).into_any_element(),
                srow("Typing in a file list", None, typing, cx).into_any_element(),
            ],
            cx,
        );

        let theme = select(
            "theme",
            vec![("system", "Match the system".into()), ("light", "Light".into()), ("dark", "Dark".into())],
            match s.theme.as_str() {
                "light" => "light",
                "dark" => "dark",
                _ => "system",
            },
            cx,
            |v, _, cx| Settings::update(cx, |d| d.theme = v.to_string()),
        );
        let view = select(
            "default-view",
            vec![(ViewMode::Details, "Details".into()), (ViewMode::Icons, "Icons".into()), (ViewMode::Columns, "Columns".into()), (ViewMode::Gallery, "Gallery".into())],
            s.default_view,
            cx,
            |v, _, cx| Settings::update(cx, |d| d.default_view = v),
        );
        let mut sizes: Vec<(u32, SharedString)> = vec![(64, "Small".into()), (96, "Medium".into()), (128, "Large".into()), (192, "Extra large".into())];
        let cur_size = s.icon_size.round() as u32;
        if !sizes.iter().any(|(v, _)| *v == cur_size) {
            sizes.push((cur_size, format!("{cur_size} px").into()));
            sizes.sort_by_key(|(v, _)| *v);
        }
        let icon_size = select("icon-size", sizes, cur_size, cx, |v, _, cx| Settings::update(cx, |d| d.icon_size = v as f32));
        let appearance = group(
            "Appearance",
            vec![
                srow("Theme", None, theme, cx).into_any_element(),
                srow("Default view", None, view, cx).into_any_element(),
                srow("Icon size", Some("In the Icons view (Ctrl/⌘ + scroll changes it too)".into()), icon_size, cx).into_any_element(),
                srow("Compact spacing", Some("Tighter rows in every list".into()), toggle("compact", s.compact, cx, |_, _, cx| Settings::update(cx, |d| d.compact = !d.compact)), cx)
                    .into_any_element(),
                srow("Alternating row colors", None, toggle("stripes", s.stripes, cx, |_, _, cx| Settings::update(cx, |d| d.stripes = !d.stripes)), cx).into_any_element(),
                srow("Show hidden items", None, toggle("hidden", s.show_hidden, cx, |_, _, cx| Settings::update(cx, |d| d.show_hidden = !d.show_hidden)), cx).into_any_element(),
            ],
            cx,
        );

        let safety = group(
            "Safety",
            vec![
                srow(
                    format!("Ask before moving to the {}", state::trash_name()),
                    None,
                    toggle("confirm-trash", s.confirm_trash, cx, |_, _, cx| Settings::update(cx, |d| d.confirm_trash = !d.confirm_trash)),
                    cx,
                )
                .into_any_element(),
                srow(
                    "Ask before deleting permanently",
                    None,
                    toggle("confirm-perm", s.confirm_permanent_delete, cx, |_, _, cx| Settings::update(cx, |d| d.confirm_permanent_delete = !d.confirm_permanent_delete)),
                    cx,
                )
                .into_any_element(),
            ],
            cx,
        );
        div().flex().flex_col().child(keyboard).child(appearance).child(safety).child(self.default_browser(cx)).into_any_element()
    }

    /// "Open folders with Cross Explore": the system's folder handler.
    fn default_browser(&mut self, cx: &mut Context<Self>) -> Div {
        let t = *Theme::get(cx);
        let st = &self.default_app;
        let mut buttons = div().flex().flex_none().gap(px(6.));
        if st.unavailable.is_some() {
            buttons = buttons.child(small_button("default-how", "Copy build command", cx).on_click(|_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string("crates/cx-gpui/bundle.sh --install".to_string()));
                toast(cx, "Copied: run it from the repository, then open Cross Explore from Applications");
            }));
        } else {
            if !st.is_default {
                buttons = buttons.child(small_button("default-make", "Make default", cx).on_click(cx.listener(|d, _, _, cx| {
                    match default_app::make_default() {
                        Ok(m) => toast(cx, m),
                        Err(e) => toast_error(cx, e),
                    }
                    d.default_app = default_app::state();
                    cx.notify();
                })));
            }
            if !st.system_is_default {
                let label = format!("Restore {}", default_app::SYSTEM_BROWSER);
                buttons = buttons.child(small_button("default-restore", label, cx).on_click(cx.listener(|d, _, _, cx| {
                    match default_app::restore_system() {
                        Ok(m) => toast(cx, m),
                        Err(e) => toast_error(cx, e),
                    }
                    d.default_app = default_app::state();
                    cx.notify();
                })));
            }
        }
        let note = div().px(px(14.)).pb(px(12.)).text_size(px(11.5)).line_height(px(16.)).text_color(t.text3).child(default_app::LIMITS);
        group(
            "Default file browser",
            vec![
                srow("Use Cross Explore as the file browser", Some(st.unavailable.clone().unwrap_or_else(|| st.summary.clone()).into()), buttons, cx).into_any_element(),
                note.into_any_element(),
            ],
            cx,
        )
    }

    // ---- Shortcuts ----

    fn shortcuts(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        let s = Settings::get(cx);
        let any_custom = !s.key_bindings.is_empty();
        let q = self.query.read(cx).text().trim().to_lowercase();

        // Commands by group, in registry order.
        let mut groups: Vec<(&'static str, Vec<(&'static Command, Vec<String>, bool)>)> = vec![];
        for c in COMMANDS.iter() {
            let custom = s.key_bindings.contains_key(c.id);
            if self.only_custom && !custom {
                continue;
            }
            let keys: Vec<String> = commands::ranked(c, cx).into_iter().map(|(k, _)| k).collect();
            if !q.is_empty()
                && !format!("{} {}", c.label, c.group.label()).to_lowercase().contains(&q)
                && !keys.iter().any(|k| commands::format_combo(k).to_lowercase().contains(&q))
            {
                continue;
            }
            let g = c.group.label();
            match groups.iter_mut().find(|(name, _)| *name == g) {
                Some((_, rows)) => rows.push((c, keys, custom)),
                None => groups.push((g, vec![(c, keys, custom)])),
            }
        }

        let focused = self.query.read(cx).is_focused(window);
        let search = div()
            .flex()
            .flex_1()
            .items_center()
            .gap(px(6.))
            .h(px(28.))
            .px(px(8.))
            .rounded(px(6.))
            .bg(t.layer)
            .border_1()
            .border_color(if focused { t.accent } else { t.stroke_strong })
            .text_size(px(12.5))
            .text_color(t.text)
            .child(icon(Icon::Search, px(13.), t.text3))
            .child(div().flex_1().min_w_0().child(self.query.clone()));
        let only = checkbox("only-custom", self.only_custom, "Changed only", cx, cx.listener(|d, _, _, cx| {
            d.only_custom = !d.only_custom;
            cx.notify();
        }));
        let reset_all = link("reset-all", "Reset all", any_custom, cx).when(any_custom, |l| {
            l.on_click(|_, _, cx| Settings::update(cx, |d| d.key_bindings.clear()))
        });
        let bar = div().flex().items_center().gap(px(12.)).mb(px(6.)).child(search).child(only).child(reset_all);
        let note = |text: &'static str| div().mx(px(2.)).mb(px(14.)).text_size(px(11.5)).line_height(px(16.)).text_color(t.text3).child(text);

        let mut out = div()
            .flex()
            .flex_col()
            .child(bar)
            .child(note("Shortcuts you change stay the same in every keyboard style. Keys in grey are taken by macOS before they reach the app."));
        if groups.is_empty() {
            out = out.child(note("No commands match."));
        }
        for (g, rows) in groups {
            let rows = rows.into_iter().map(|(c, keys, custom)| self.key_row(c, keys, custom, cx).into_any_element()).collect();
            out = out.child(div().flex().flex_col().mb(px(16.)).child(group_title(g, cx)).child(card(rows, cx)));
        }
        out.into_any_element()
    }

    fn key_row(&self, c: &'static Command, keys: Vec<String>, custom: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *Theme::get(cx);
        let id = c.id;
        let chips = keys.into_iter().map(|k| {
            let reachable = commands::reachable(&k);
            let label = commands::format_combo(&k);
            let key = k.clone();
            div()
                .id(SharedString::from(format!("key-{id}-{k}")))
                .flex()
                .flex_none()
                .items_center()
                .gap(px(3.))
                .h(px(22.))
                .pl(px(7.))
                .pr(px(3.))
                .rounded(px(5.))
                .bg(t.layer)
                .border_1()
                .border_color(t.stroke_strong)
                .text_size(px(12.))
                .text_color(if reachable { t.text } else { t.text3 })
                .when(!reachable, |d| d.tooltip(crate::ui::tooltip("macOS takes this key before Cross Explore sees it")))
                .child(label.clone())
                .child(
                    div()
                        .id(SharedString::from(format!("rm-{id}-{k}")))
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(15.))
                        .rounded(px(3.))
                        .cursor_pointer()
                        .hover(|s| s.bg(t.hover))
                        .child(icon(Icon::Close, px(9.), t.text3))
                        .tooltip(crate::ui::tooltip(format!("Remove {label}")))
                        .on_click(move |_, _, cx| remove_key(id, &key, cx)),
                )
        });
        let recording = self.recording == Some(id);
        let add: AnyElement = if recording {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(4.))
                .h(px(22.))
                .px(px(8.))
                .rounded(px(5.))
                .bg(t.accent_soft)
                .border_1()
                .border_color(t.accent)
                .text_size(px(12.))
                .text_color(t.accent)
                .child("Press keys…")
                .child(div().text_size(px(10.5)).text_color(t.text3).child("Esc cancels"))
                .into_any_element()
        } else {
            div()
                .id(SharedString::from(format!("add-{id}")))
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(22.))
                .rounded(px(5.))
                .cursor_pointer()
                .hover(|s| s.bg(t.hover))
                .child(icon(Icon::Plus, px(11.), t.text3))
                .tooltip(crate::ui::tooltip("Add a shortcut"))
                .on_click(cx.listener(move |d, _, w, cx| d.start_recording(id, w, cx)))
                .into_any_element()
        };
        div()
            .flex()
            .items_center()
            .gap(px(10.))
            .min_h(px(36.))
            .pl(px(14.))
            .pr(px(10.))
            .py(px(5.))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(6.))
                    .text_size(px(13.))
                    .text_color(t.text)
                    .child(c.label)
                    .when(custom, |d| d.child(div().text_color(t.accent).child("•"))),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_end()
                    .items_center()
                    .gap(px(4.))
                    .children(chips)
                    .child(add)
                    .when(custom, |d| {
                        d.child(
                            link(SharedString::from(format!("reset-{id}")), "Reset", true, cx)
                                .ml(px(4.))
                                .tooltip(crate::ui::tooltip("Back to the keyboard style's keys"))
                                .on_click(move |_, _, cx| {
                                    let id = id.to_string();
                                    Settings::update(cx, |d| {
                                        d.key_bindings.remove(&id);
                                    })
                                }),
                        )
                    }),
            )
    }

    // ---- Previews ----

    fn previews(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        let s = Settings::get(cx).clone();

        let delay = select(
            "preview-delay",
            vec![(0u32, "Don't wait".into()), (120, "A moment (0.1 s)".into()), (300, "Until I stop (0.3 s)".into())],
            s.preview_delay_ms,
            cx,
            |v, _, cx| Settings::update(cx, |d| d.preview_delay_ms = v),
        );
        let text_kb = select(
            "preview-kb",
            vec![(64u32, "64 KB".into()), (256, "256 KB".into()), (1024, "1 MB".into())],
            s.preview_text_kb,
            cx,
            |v, _, cx| Settings::update(cx, |d| d.preview_text_kb = v),
        );
        let html = select(
            "preview-html",
            vec![("page", "The page".into()), ("code", "Code".into())],
            if s.preview_html == "code" { "code" } else { "page" },
            cx,
            |v, _, cx| Settings::update(cx, |d| d.preview_html = v.to_string()),
        );
        let behavior = group(
            "Behavior",
            vec![
                srow("Wait before previewing", Some("In the preview pane and gallery, while the selection moves".into()), delay, cx).into_any_element(),
                srow("Text read for the preview pane", Some("Quick Look always reads up to 1 MB".into()), text_kb, cx).into_any_element(),
                srow("HTML files show as", None, html, cx).into_any_element(),
                srow(
                    "Show Markdown formatted",
                    Some("Off shows the source".into()),
                    toggle("md", s.preview_markdown, cx, |_, _, cx| Settings::update(cx, |d| d.preview_markdown = !d.preview_markdown)),
                    cx,
                )
                .into_any_element(),
                srow(
                    "Play video and audio in Quick Look right away",
                    None,
                    toggle("autoplay", s.preview_autoplay, cx, |_, _, cx| Settings::update(cx, |d| d.preview_autoplay = !d.preview_autoplay)),
                    cx,
                )
                .into_any_element(),
                srow(
                    "Show what's inside folders",
                    Some("Folders and archives preview as a list".into()),
                    toggle("folders", s.preview_folders, cx, |_, _, cx| Settings::update(cx, |d| d.preview_folders = !d.preview_folders)),
                    cx,
                )
                .into_any_element(),
            ],
            cx,
        );

        let kinds = || PREVIEW_AS.iter().map(|(k, l)| (*k, SharedString::from(*l))).collect::<Vec<_>>();
        let mut types: Vec<(String, String)> = s.preview_as.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        types.sort();
        let mut rows: Vec<AnyElement> = vec![];
        if types.is_empty() {
            rows.push(
                empty_note("None yet. For a file type Cross Explore doesn't know, pick “Preview as” in the preview pane and Remember it, or add one here.", cx)
                    .into_any_element(),
            );
        }
        for (ext, kind) in types {
            let cur = PREVIEW_AS.iter().map(|(k, _)| *k).find(|k| *k == kind).unwrap_or("text");
            let (e1, e2) = (ext.clone(), ext.clone());
            let sel = select(SharedString::from(format!("as-{ext}")), kinds(), cur, cx, move |v, _, cx| {
                let e = e1.clone();
                Settings::update(cx, |d| {
                    d.preview_as.insert(e, v.to_string());
                })
            });
            let rm = remove_button(SharedString::from(format!("forget-{ext}")), cx).tooltip(crate::ui::tooltip(format!("Forget .{ext}"))).on_click(move |_, _, cx| {
                let e = e2.clone();
                Settings::update(cx, |d| {
                    d.preview_as.remove(&e);
                })
            });
            rows.push(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .min_h(px(42.))
                    .px(px(14.))
                    .py(px(8.))
                    .child(div().flex_1().text_size(px(13.)).child(format!(".{ext}")))
                    .child(sel)
                    .child(rm)
                    .into_any_element(),
            );
        }
        let focused = self.new_ext.read(cx).is_focused(window);
        let can_add = !self.new_ext.read(cx).text().trim().is_empty();
        let add = div()
            .flex()
            .items_center()
            .gap(px(10.))
            .min_h(px(42.))
            .px(px(14.))
            .py(px(8.))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .h(px(28.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .bg(t.layer)
                    .border_1()
                    .border_color(if focused { t.accent } else { t.stroke_strong })
                    .text_size(px(12.5))
                    .child(self.new_ext.clone()),
            )
            .child(select("new-as", kinds(), self.new_as, cx, {
                let me = cx.entity().downgrade();
                move |v, _, cx| {
                    let _ = me.update(cx, |d, cx| {
                        d.new_as = v;
                        cx.notify();
                    });
                }
            }))
            .child(
                div()
                    .id("add-type")
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(px(28.))
                    .px(px(12.))
                    .rounded(px(6.))
                    .bg(t.accent)
                    .text_color(t.accent_text)
                    .text_size(px(12.5))
                    .when(!can_add, |d| d.opacity(0.5))
                    .when(can_add, |d| d.cursor_pointer())
                    .child("Add")
                    .on_click(cx.listener(|d, _, _, cx| d.add_preview_type(cx))),
            );
        rows.push(add.into_any_element());
        let file_types = group("File types", rows, cx);
        div().flex().flex_col().child(behavior).child(file_types).into_any_element()
    }

    // ---- Sharing & devices ----

    fn sharing(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        let Some(peer) = AppState::get(cx).devices.read(cx).peer.clone() else {
            return empty_note("Peer mode isn't available in this build.", cx).into_any_element();
        };

        let enabled = toggle("peer-enabled", peer.enabled, cx, {
            let on = !peer.enabled;
            move |_, _, cx| peer_call(cx, move |e| async move { e.peer_set_enabled(on).await })
        });
        let device = group(
            "This device",
            vec![
                srow("Share with my other devices", Some("Your devices running Cross Explore can browse the folders below, live, and send you files.".into()), enabled, cx)
                    .into_any_element(),
                srow(peer.name.clone(), Some(format!("ID {} · port {}", peer.device_id, peer.port).into()), div(), cx).into_any_element(),
            ],
            cx,
        );

        let mut shared: Vec<AnyElement> = vec![];
        if peer.shares.is_empty() {
            shared.push(empty_note("No folders shared yet.", cx).into_any_element());
        }
        for (i, sh) in peer.shares.iter().enumerate() {
            let ro = sh.read_only;
            let read_only = div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(6.))
                .text_size(px(12.))
                .text_color(t.text2)
                .child(toggle(SharedString::from(format!("ro-{i}")), ro, cx, move |_, _, cx| update_share(i, Some(!ro), cx)))
                .child("Read only");
            let rm = remove_button(SharedString::from(format!("unshare-{i}")), cx).tooltip(crate::ui::tooltip("Stop sharing")).on_click(move |_, _, cx| update_share(i, None, cx));
            shared.push(entry(Icon::Folder, sh.name.clone(), sh.path.display().to_string(), vec![read_only.into_any_element(), rm.into_any_element()], cx).into_any_element());
        }
        shared.push(
            div()
                .flex()
                .flex_col()
                .child(add_row("share-folder", Icon::Plus, "Share a folder…", cx).on_click(|_, w, cx| {
                    let w_ = ws(cx);
                    let w_ = w_.read(cx);
                    let t = w_.active_tab(cx);
                    let local = t.source(cx).info.as_ref().is_some_and(|i| i.local);
                    let dir = t.dir_uri(cx);
                    let shared = AppState::get(cx).devices.read(cx).peer.as_ref().is_some_and(|p| {
                        let path = crate::format::uri_to_path(&dir);
                        p.shares.iter().any(|s| s.path.to_string_lossy() == path)
                    });
                    let uri = if local && dir.starts_with("file://") && !shared { dir } else { crate::workspace::user_home_uri() };
                    close_dialog(cx);
                    crate::dialogs::share::show(uri, w, cx);
                }))
                .child(div().border_t_1().border_color(t.stroke).child(add_row("open-sharing", Icon::Share, "Open the Sharing page", cx).on_click(|_, _, cx| {
                    close_dialog(cx);
                    ws(cx).update(cx, |w, cx| w.navigate_active(SHARING_URI, cx));
                })))
                .into_any_element(),
        );
        let shared = group("Shared folders", shared, cx);

        let auto = toggle("auto-trust", peer.tailnet_auto_trust, cx, {
            let on = !peer.tailnet_auto_trust;
            move |_, _, cx| peer_call(cx, move |e| async move { e.peer_set_auto_trust(on).await })
        });
        let mut trusted: Vec<AnyElement> = vec![srow("Trust my own devices on my Tailscale tailnet automatically", None, auto, cx).into_any_element()];
        if peer.trusted.is_empty() {
            trusted.push(empty_note("No paired devices yet.", cx).into_any_element());
        }
        for d in &peer.trusted {
            let id = d.id.clone();
            let date = chrono::DateTime::from_timestamp_millis(d.added_at).map(|d| d.with_timezone(&chrono::Local).format("%x").to_string()).unwrap_or_default();
            let rm = remove_button(SharedString::from(format!("forget-{id}")), cx).tooltip(crate::ui::tooltip("Remove")).on_click(move |_, _, cx| {
                let id = id.clone();
                peer_call(cx, move |e| async move { e.peer_forget(&id).await })
            });
            trusted.push(entry(Icon::Laptop, d.name.clone(), format!("paired {date}"), vec![rm.into_any_element()], cx).into_any_element());
        }
        let mut pair = div()
            .flex()
            .flex_col()
            .child(add_row("pair-code", Icon::Command, "Show pairing code", cx).on_click(cx.listener(|_, _, _, cx| {
                let fut = backend::run(cx, |e| async move { e.peer_pair_code().await });
                cx.spawn(async move |this, cx| {
                    let r = fut.await;
                    let _ = this.update(cx, |d: &mut SettingsDialog, cx| match r {
                        Ok(code) => {
                            d.code = Some(code);
                            cx.notify();
                        }
                        Err(e) => toast_error(cx, error_text(&e)),
                    });
                })
                .detach();
            })))
            .child(div().border_t_1().border_color(t.stroke).child(add_row("pair-with", Icon::Plus, "Pair with a device…", cx).on_click(|_, w, cx| {
                close_dialog(cx);
                crate::dialogs::pair::show(None, w, cx);
            })));
        if let Some(code) = &self.code {
            pair = pair.child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(4.))
                    .p(px(14.))
                    .border_t_1()
                    .border_color(t.stroke)
                    .child(div().text_size(px(28.)).font_weight(FontWeight::SEMIBOLD).text_color(t.text).child(spaced(code)))
                    .child(div().text_size(px(11.5)).text_color(t.text3).child("Enter this code on the other device within 2 minutes.")),
            );
        }
        trusted.push(pair.into_any_element());
        let trusted = group("Trusted devices", trusted, cx);
        div().flex().flex_col().child(device).child(shared).child(trusted).into_any_element()
    }

    // ---- Servers ----

    fn network(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        let servers = Settings::get(cx).servers.clone();
        let mut rows: Vec<AnyElement> = vec![];
        if servers.is_empty() {
            rows.push(empty_note("No saved servers.", cx).into_any_element());
        }
        for (i, srv) in servers.iter().enumerate() {
            let cloud = ["gdrive://", "dropbox://", "onedrive://"].iter().any(|p| srv.uri.starts_with(p));
            let uri = srv.uri.clone();
            let rm = remove_button(SharedString::from(format!("srv-{i}")), cx).tooltip(crate::ui::tooltip("Remove")).on_click(move |_, _, cx| {
                let uri = uri.clone();
                Settings::update(cx, |d| d.servers.retain(|s| s.uri != uri))
            });
            rows.push(entry(if cloud { Icon::Cloud } else { Icon::Server }, srv.name.clone(), srv.uri.clone(), vec![rm.into_any_element()], cx).into_any_element());
        }
        let actions = div()
            .flex()
            .flex_col()
            .mt(px(8.))
            .rounded(px(8.))
            .bg(t.layer2)
            .border_1()
            .border_color(t.stroke)
            .overflow_hidden()
            .child(add_row("connect", Icon::Server, "Connect to server…", cx).on_click(|_, w, cx| {
                close_dialog(cx);
                crate::dialogs::connect::show(None, w, cx);
            }))
            .child(div().border_t_1().border_color(t.stroke).child(add_row("cloud", Icon::Cloud, "Add cloud account…", cx).on_click(|_, w, cx| {
                close_dialog(cx);
                crate::dialogs::cloud::show(w, cx);
            })));
        div()
            .flex()
            .flex_col()
            .child(div().flex().flex_col().child(group_title("Saved servers", cx)).child(card(rows, cx)))
            .child(actions)
            .into_any_element()
    }

    // ---- About ----

    fn about(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        div()
            .flex()
            .flex_col()
            .items_center()
            .pt(px(36.))
            .child(img(self.app_icon.clone()).size(px(64.)).rounded(px(14.)).mb(px(12.)))
            .child(div().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).mb(px(2.)).child("Cross Explore"))
            .child(div().text_size(px(11.5)).text_color(t.text3).child(format!("Version {}", app_version())))
            .child(
                div()
                    .max_w(px(280.))
                    .mt(px(10.))
                    .mb(px(22.))
                    .text_size(px(12.5))
                    .line_height(px(19.))
                    .text_color(t.text2)
                    .text_center()
                    .child("A fast, live file explorer for your devices, network and tailnet."),
            )
            .child(
                div()
                    .id("reset-settings")
                    .flex()
                    .items_center()
                    .h(px(32.))
                    .px(px(16.))
                    .rounded(px(6.))
                    .bg(t.layer2)
                    .border_1()
                    .border_color(t.stroke_strong)
                    .text_size(px(12.5))
                    .text_color(t.danger)
                    .cursor_pointer()
                    .hover(|s| s.bg(t.hover))
                    .child("Reset all settings")
                    .on_click(|_, _, cx| {
                        Settings::reset(cx);
                        toast(cx, "Settings reset");
                    }),
            )
            .into_any_element()
    }
}

impl Render for SettingsDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.focused {
            self.focused = true;
            window.focus(&self.focus, cx);
        }
        let t = *Theme::get(cx);
        let nav = div().flex().flex_col().gap(px(2.)).w(px(172.)).flex_none().children(SECTIONS.iter().map(|&(sec, label, i)| {
            let active = self.section == sec;
            div()
                .id(label)
                .flex()
                .items_center()
                .gap(px(9.))
                .h(px(32.))
                .px(px(10.))
                .rounded(px(6.))
                .text_size(px(13.))
                .text_color(if active { t.accent } else { t.text2 })
                .when(active, |d| d.bg(t.accent_soft).font_weight(FontWeight::SEMIBOLD))
                .when(!active, |d| d.hover(|s| s.bg(t.hover)))
                .cursor_pointer()
                .child(icon(i, px(16.), if active { t.accent } else { t.text3 }))
                .child(label)
                .on_click(cx.listener(move |d, _, _, cx| d.go(sec, cx)))
        }));
        let panel = match self.section {
            Section::General => self.general(cx),
            Section::Shortcuts => self.shortcuts(window, cx),
            Section::Previews => self.previews(window, cx),
            Section::Sharing => self.sharing(cx),
            Section::Network => self.network(cx),
            Section::About => self.about(cx),
        };
        let body = div()
            .flex()
            .gap(px(22.))
            .h(px(480.))
            .max_h(px(560.))
            // A click anywhere cancels recording a shortcut.
            .on_mouse_down(MouseButton::Left, cx.listener(|d, _, _, cx| d.stop_recording(cx)))
            .child(nav)
            .child(
                div()
                    .id("settings-panel")
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.panel_scroll)
                    .pr(px(4.))
                    .pb(px(4.))
                    .child(panel),
            );
        let footer = button("done", "Done", ButtonKind::Primary, cx).on_click(|_, _, cx| close_dialog(cx)).into_any_element();
        modal_frame("Settings", 700., &self.focus, body, Some(footer), cx).on_action(|_: &crate::ui::modal::ModalConfirm, _, cx| close_dialog(cx))
    }
}

// ---- key bindings (commands.svelte.ts' setKeys / resetKeys) ----

/// Give a command its own list of keys; each moves off any other custom command.
fn set_keys(id: &str, keys: Vec<String>, cx: &mut App) {
    let id = id.to_string();
    Settings::update(cx, |d| {
        for (other, ks) in d.key_bindings.iter_mut() {
            if *other != id {
                ks.retain(|k| !keys.contains(k));
            }
        }
        let mut uniq: Vec<String> = vec![];
        for k in keys {
            if !uniq.contains(&k) {
                uniq.push(k);
            }
        }
        d.key_bindings.insert(id, uniq);
    });
}

fn bound_keys(c: &Command, cx: &App) -> Vec<String> {
    commands::ranked(c, cx).into_iter().map(|(k, _)| k).collect()
}

fn add_key(id: &'static str, combo: &str, cx: &mut App) {
    let Some(c) = commands::by_id(id) else { return };
    let before = bound_keys(c, cx);
    if before.iter().any(|k| k == combo) {
        return;
    }
    let others: Vec<&'static str> = COMMANDS.iter().filter(|o| o.id != id && bound_keys(o, cx).iter().any(|k| k == combo)).map(|o| o.label).collect();
    let mut keys = before;
    keys.push(combo.to_string());
    set_keys(id, keys, cx);
    let label = commands::format_combo(combo);
    if !others.is_empty() {
        toast(cx, format!("{label} now runs “{}” instead of “{}”", c.label, others.join("”, “")));
    }
    if !commands::reachable(combo) {
        toast_error(cx, format!("macOS keeps {label} for itself, so it may never reach Cross Explore"));
    }
}

fn remove_key(id: &'static str, combo: &str, cx: &mut App) {
    let Some(c) = commands::by_id(id) else { return };
    let keys = bound_keys(c, cx).into_iter().filter(|k| k != combo).collect();
    set_keys(id, keys, cx);
}

/// A GPUI keystroke as a combo string in the web format ("Mod+Shift+K").
/// None for a lone modifier key.
fn combo_of(k: &Keystroke) -> Option<String> {
    let key = k.key.as_str();
    if key.is_empty() || matches!(key, "shift" | "control" | "ctrl" | "alt" | "option" | "platform" | "cmd" | "super" | "win" | "function" | "fn" | "capslock") {
        return None;
    }
    let m = k.modifiers;
    let mut shift = m.shift;
    let name: String = match key {
        "left" => "Left".into(),
        "right" => "Right".into(),
        "up" => "Up".into(),
        "down" => "Down".into(),
        "enter" | "return" => "Enter".into(),
        "backspace" => "Backspace".into(),
        "delete" => "Delete".into(),
        "space" | " " => "Space".into(),
        "tab" => "Tab".into(),
        "escape" => "Escape".into(),
        "home" => "Home".into(),
        "end" => "End".into(),
        "pageup" => "PageUp".into(),
        "pagedown" => "PageDown".into(),
        "insert" => "Insert".into(),
        k if k.len() > 1 && k.starts_with('f') && k[1..].chars().all(|c| c.is_ascii_digit()) => k.to_uppercase(),
        k if k.chars().count() == 1 => {
            let c = k.chars().next().unwrap_or(' ');
            if c.is_alphabetic() {
                if c.is_uppercase() {
                    shift = true;
                }
                c.to_uppercase().collect()
            } else if let Some(u) = unshifted(c) {
                // Shift+2 may arrive as "@": record the key, as the web does.
                shift = true;
                u.to_string()
            } else {
                c.to_string()
            }
        }
        k => {
            let mut cs = k.chars();
            cs.next().map(|f| f.to_uppercase().collect::<String>() + cs.as_str()).unwrap_or_default()
        }
    };
    let mut parts: Vec<&str> = vec![];
    if cfg!(target_os = "macos") {
        if m.platform {
            parts.push("Mod");
        }
        if m.control {
            parts.push("Ctrl");
        }
    } else if m.control {
        parts.push("Mod");
    }
    if m.alt {
        parts.push("Alt");
    }
    if shift {
        parts.push("Shift");
    }
    if parts.is_empty() && name == "Escape" {
        return Some("Escape".into());
    }
    let mut out = parts.join("+");
    if !out.is_empty() {
        out.push('+');
    }
    out.push_str(&name);
    Some(out)
}

/// The unshifted key of a shifted symbol on a US keyboard.
fn unshifted(c: char) -> Option<char> {
    let shifted = "~!@#$%^&*()_+{}|:\"<>?";
    let plain = "`1234567890-=[]\\;',./";
    shifted.chars().position(|s| s == c).and_then(|i| plain.chars().nth(i))
}

/// "123456" → "123 456" (easier to read out).
fn spaced(code: &str) -> String {
    code.chars().map(|c| c.to_string()).collect::<Vec<_>>().join(" ")
}

// ---- peer settings ----

/// Run a peer call that returns the new status; show it, or the error.
fn peer_call<F, Fut>(cx: &mut App, f: F)
where
    F: FnOnce(Arc<Engine>) -> Fut,
    Fut: Future<Output = cx_core::Result<PeerStatus>> + Send + 'static,
{
    let fut = backend::run(cx, f);
    cx.spawn(async move |cx| {
        let r = fut.await;
        cx.update(|cx| match r {
            Ok(s) => {
                let d = AppState::get(cx).devices.clone();
                d.update(cx, |d, cx| {
                    d.peer = Some(s);
                    cx.notify();
                });
            }
            Err(e) => toast_error(cx, error_text(&e)),
        })
    })
    .detach();
}

/// Change one share's read-only flag, or stop sharing it (`None`).
fn update_share(i: usize, read_only: Option<bool>, cx: &mut App) {
    let Some(peer) = AppState::get(cx).devices.read(cx).peer.clone() else { return };
    let mut shares = peer.shares;
    if i >= shares.len() {
        return;
    }
    match read_only {
        Some(ro) => shares[i].read_only = ro,
        None => {
            shares.remove(i);
        }
    }
    peer_call(cx, move |e| async move { e.peer_set_shares(shares).await });
}

/// The app's version: the one the release scripts bump (tauri.conf.json),
/// since the crates themselves stay at 0.1.0.
fn app_version() -> &'static str {
    static V: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    V.get_or_init(|| {
        serde_json::from_str::<serde_json::Value>(include_str!("../../../../app/src-tauri/tauri.conf.json"))
            .ok()
            .and_then(|v| v["version"].as_str().map(str::to_string))
            .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string())
    })
}
