//! The preview pane (right side) for the active tab's cursor item: a port of
//! PreviewPane.svelte. A preview of the item plus its info (Explorer's
//! details pane and Finder's preview column in one), or a summary of the
//! selection, or of the folder when nothing is focused.

use crate::format::{ext_of, format_date_full, format_size, group_thousands, type_label, uri_to_path};
use crate::icons::{icon, Icon};
use crate::preview::{self, builtin_kind, preview_label, remembered_as, Kind, Loader, PREVIEW_AS};
use crate::settings::Settings;
use crate::sizes::{self, Sizes};
use crate::state::{self, MenuItem};
use crate::theme::{hex, Theme};
use crate::views::sidebar::TAG_COLORS;
use crate::workspace::ws;
use gpui::{canvas, div, prelude::*, px, AnyElement, App, Bounds, Context, Entity, Pixels, SharedString, Window};
use std::cell::Cell;

pub const MIN_WIDTH: f32 = 220.;
pub const MAX_WIDTH: f32 = 600.;

#[derive(Clone, Copy)]
struct PreviewResize;

struct Empty;
impl Render for Empty {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// Where the pane's right edge is on screen (resizing measures from it).
#[derive(Default)]
struct Geom {
    right: Cell<f32>,
}

fn tag_color(tag: &str, cx: &App) -> gpui::Hsla {
    TAG_COLORS.iter().find(|(n, _)| *n == tag).map(|(_, c)| hex(c)).unwrap_or(Theme::get(cx).text3)
}

fn link(id: impl Into<gpui::ElementId>, text: impl Into<SharedString>, cx: &App) -> gpui::Stateful<gpui::Div> {
    let t = Theme::get(cx);
    div().id(id).text_size(px(12.)).text_color(t.accent).cursor_pointer().hover(|s| s.underline()).child(text.into())
}

fn action_button(id: &'static str, i: Icon, label: &'static str, cx: &App) -> gpui::Stateful<gpui::Div> {
    let t = *Theme::get(cx);
    div()
        .id(id)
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
        .child(icon(i, px(14.), t.text))
        .child(label)
}

/// The pane, when it is turned on.
pub fn render(window: &mut Window, cx: &mut App) -> AnyElement {
    let t = *Theme::get(cx);
    let width = Settings::get(cx).preview_width.clamp(MIN_WIDTH, MAX_WIDTH);
    let loader = window.use_keyed_state("preview-pane-loader", cx, |_, cx| Loader::new(true, cx));
    let geom = window.use_keyed_state("preview-pane-geom", cx, |_, _| Geom::default());

    let body = body(&loader, window, cx);

    let g1 = geom.clone();
    let g2 = geom.clone();
    div()
        .relative()
        .flex_none()
        .w(px(width))
        .h_full()
        .bg(t.layer)
        .child(
            div()
                .id("preview-pane")
                .size_full()
                .overflow_y_scroll()
                .p(px(16.))
                .flex()
                .flex_col()
                .gap(px(6.))
                .text_size(px(13.))
                .child(body),
        )
        .child(
            canvas(
                move |b: Bounds<Pixels>, _, cx| {
                    g1.read(cx).right.set(f32::from(b.right()));
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        )
        .child(
            div()
                .id("preview-grip")
                .absolute()
                .left(px(-3.))
                .top_0()
                .bottom_0()
                .w(px(6.))
                .cursor_col_resize()
                .on_drag(PreviewResize, |_, _, _, cx| cx.new(|_| Empty))
                .on_drag_move(move |e: &gpui::DragMoveEvent<PreviewResize>, _, cx| {
                    let right = g2.read(cx).right.get();
                    if right <= 0. {
                        return;
                    }
                    let w = (right - f32::from(e.event.position.x)).round().clamp(MIN_WIDTH, MAX_WIDTH);
                    if (Settings::get(cx).preview_width - w).abs() >= 1. {
                        Settings::update(cx, |d| d.preview_width = w);
                    }
                }),
        )
        .into_any_element()
}

fn body(loader: &Entity<Loader>, _window: &mut Window, cx: &mut App) -> AnyElement {
    let t = *Theme::get(cx);
    let w = ws(cx);
    let (tab_id, entry, uri, sel, where_, folder, around) = {
        let w = w.read(cx);
        let tab = w.active_tab(cx);
        let sel = tab.selected_entries(cx);
        let entry = tab.cursor_entry(cx).or_else(|| (sel.len() == 1).then(|| sel[0].clone()));
        let uri = entry.as_ref().map(|e| tab.uri_of(e, cx));
        // The rows around it, loaded ahead so the next step shows at once.
        let around = entry.as_ref().map(|e| preview::neighbors(&tab.visible(cx), tab.index_of(e.key(), cx), |r| tab.uri_of(r, cx))).unwrap_or_default();
        let where_ = entry.as_ref().map(|e| uri_to_path(&e.parent.clone().unwrap_or_else(|| tab.dir_uri(cx))));
        let src = tab.source(cx);
        let folder = src.info.as_ref().map(|i| (i.name.clone(), i.local && src.kind == crate::folder::SourceKind::Folder, tab.visible(cx).len(), tab.dir_uri(cx)));
        (tab.id, entry, uri, sel, where_, folder, around)
    };

    if let (Some(item), Some(uri)) = (entry, uri) {
        let e = item.entry.clone();
        loader.update(cx, |l, cx| l.want(&uri, &e, around, false, cx));
        let (try_as, tags, media) = {
            let l = loader.read(cx);
            (l.try_as.clone(), l.tags.clone(), l.media.clone())
        };
        let ext = if e.is_dir { String::new() } else { ext_of(&e.name) };
        let remembered = remembered_as(&e, cx);
        let chooser = !e.is_dir && (builtin_kind(&e) == Kind::Other || remembered.is_some());
        let chosen = try_as.clone().or(remembered.clone()).unwrap_or_else(|| "none".into());

        let mut col = div().flex().flex_col().gap(px(6.));
        col = col.child(div().relative().h(px(220.)).flex_none().flex().mb(px(6.)).child(preview::content(loader, &e, &uri, false, cx)));

        if chooser {
            col = col.child(preview_as(loader, &ext, &chosen, remembered.as_deref(), cx));
        }

        col = col
            .child(div().mt(px(4.)).text_size(px(14.)).font_weight(gpui::FontWeight::SEMIBOLD).child(e.name.clone()))
            .child(div().text_size(px(12.)).text_color(t.text2).child(type_label(&e)));

        let open_item = item.clone();
        let tag_uri = uri.clone();
        col = col.child(
            div()
                .flex()
                .gap(px(6.))
                .my(px(6.))
                .child(action_button("preview-open", Icon::Open, "Open", cx).on_click(move |_, _, cx| {
                    let it = open_item.clone();
                    ws(cx).update(cx, |w, cx| w.open_item(tab_id, &it, false, cx));
                }))
                .child(action_button("preview-tags", Icon::Tag, "Tags", cx).on_click(move |_, window, cx| crate::dialogs::tags::show(vec![tag_uri.clone()], window, cx))),
        );

        if !tags.is_empty() {
            col = col.child(div().flex().flex_wrap().gap(px(6.)).children(tags.iter().map(|tag| {
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .text_size(px(12.))
                    .pl(px(6.))
                    .pr(px(8.))
                    .py(px(2.))
                    .rounded(px(10.))
                    .bg(t.hover)
                    .child(div().size(px(8.)).rounded_full().bg(tag_color(tag, cx)))
                    .child(tag.clone())
            })));
        }

        // The facts.
        let mut rows: Vec<(&'static str, AnyElement)> = vec![];
        let muted = |s: String| div().text_color(t.text3).child(s);
        let size_el: AnyElement = if e.is_dir {
            match Sizes::get(&uri, cx) {
                Some(p) => div()
                    .flex()
                    .flex_wrap()
                    .gap(px(4.))
                    .child(format!("{}{}", format_size(p.bytes), if p.done { "" } else { "…" }))
                    .child(muted(format!("({} files)", group_thousands(p.files))))
                    .into_any_element(),
                None => {
                    let u = uri.clone();
                    link("preview-calc", "Calculate", cx).on_click(move |_, _, cx| sizes::compute(u.clone(), cx)).into_any_element()
                }
            }
        } else {
            div().flex().flex_wrap().gap(px(4.)).child(format_size(e.size)).child(muted(format!("({} bytes)", group_thousands(e.size)))).into_any_element()
        };
        rows.push(("Size", size_el));
        if let Some(m) = &media {
            for (k, v) in preview::media_rows(m) {
                rows.push((k, div().child(v).into_any_element()));
            }
        }
        rows.push(("Modified", div().child(format_date_full(e.modified)).into_any_element()));
        if e.created.is_some() {
            rows.push(("Created", div().child(format_date_full(e.created)).into_any_element()));
        }
        if let Some(p) = where_ {
            rows.push(("Where", div().min_w_0().overflow_hidden().child(p).into_any_element()));
        }
        if e.readonly {
            rows.push(("Access", div().child("Read only").into_any_element()));
        }
        col = col.child(
            div().mt(px(8.)).flex().flex_col().gap(px(6.)).text_size(px(12.)).children(
                rows.into_iter()
                    .map(|(k, v)| div().flex().gap(px(12.)).child(div().flex_none().w(px(64.)).text_color(t.text3).child(k)).child(div().flex_1().min_w_0().text_color(t.text).child(v))),
            ),
        );
        return col.into_any_element();
    }

    if sel.len() > 1 {
        let bytes: u64 = sel.iter().filter(|e| !e.entry.is_dir).map(|e| e.entry.size).sum();
        return summary(Icon::Copy, format!("{} items selected", sel.len()), format!("{} in files", format_size(bytes)), None, cx);
    }

    if let Some((name, open, n, dir)) = folder {
        let action = open.then(|| link("preview-open-dir", "Open with default app", cx).on_click(move |_, _, cx| crate::opening::open_uri(dir.clone(), cx)).into_any_element());
        return summary(Icon::Folder, name, format!("{} items", group_thousands(n as u64)), action, cx);
    }
    div().into_any_element()
}

fn summary(i: Icon, title: String, sub: String, action: Option<AnyElement>, cx: &App) -> AnyElement {
    let t = *Theme::get(cx);
    div()
        .mt(px(40.))
        .flex()
        .flex_col()
        .items_center()
        .gap(px(6.))
        .text_color(t.text3)
        .text_center()
        .child(icon(i, px(48.), t.text3))
        .child(div().text_size(px(14.)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(t.text).child(title))
        .child(div().text_size(px(12.)).text_color(t.text2).child(sub))
        .children(action)
        .into_any_element()
}

/// "Preview as" for file types we don't know: try a way for this file, then
/// remember it for every file with that extension.
fn preview_as(loader: &Entity<Loader>, ext: &str, chosen: &str, remembered: Option<&str>, cx: &App) -> AnyElement {
    let t = *Theme::get(cx);
    let label = if chosen == "none" { "Icon only".to_string() } else { preview_label(chosen).to_string() };
    let l = loader.clone();
    let current = chosen.to_string();
    let select = div()
        .id("preview-as-select")
        .flex_1()
        .min_w_0()
        .h(px(26.))
        .px(px(6.))
        .flex()
        .items_center()
        .justify_between()
        .rounded(px(6.))
        .bg(t.layer)
        .border_1()
        .border_color(t.stroke_strong)
        .text_color(t.text)
        .cursor_pointer()
        .child(label)
        .child(icon(Icon::ChevronDown, px(12.), t.text2))
        .on_click(move |e, _, cx| {
            let mut items = vec![];
            let options = std::iter::once(("none", "Icon only")).chain(PREVIEW_AS.iter().copied());
            for (k, lbl) in options {
                let l = l.clone();
                let key = k.to_string();
                items.push(MenuItem::new(lbl, move |_, cx| l.update(cx, |l, cx| l.set_try_as(Some(key.clone()), cx))).checked(current == k));
            }
            state::open_menu(cx, items, e.position());
        });

    let mut col = div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .px(px(10.))
        .py(px(8.))
        .mb(px(4.))
        .rounded(px(6.))
        .bg(t.layer2)
        .border_1()
        .border_color(t.stroke)
        .text_size(px(12.))
        .child(div().flex().items_center().gap(px(8.)).text_color(t.text2).child("Preview as").child(select));

    if !ext.is_empty() {
        let ext_s = ext.to_string();
        if chosen != "none" && Some(chosen) != remembered {
            let (l, ext, key) = (loader.clone(), ext_s.clone(), chosen.to_string());
            col = col.child(
                div()
                    .id("preview-remember")
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(6.))
                    .h(px(26.))
                    .rounded(px(6.))
                    .bg(t.accent)
                    .text_color(t.accent_text)
                    .cursor_pointer()
                    .child(icon(Icon::Check, px(13.), t.accent_text))
                    .child(format!("Remember for .{ext_s} files"))
                    .on_click(move |_, _, cx| {
                        let (ext, key) = (ext.clone(), key.clone());
                        Settings::update(cx, |d| {
                            d.preview_as.insert(ext.clone(), key.clone());
                        });
                        l.update(cx, |l, cx| l.set_try_as(None, cx));
                        state::toast(cx, format!(".{ext} files now preview as {}. Change it in Settings → Previews.", preview_label(&key)));
                    }),
            );
        } else if let Some(r) = remembered {
            let forget = {
                let (l, ext) = (loader.clone(), ext_s.clone());
                move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
                    let ext = ext.clone();
                    Settings::update(cx, |d| {
                        d.preview_as.remove(&ext);
                    });
                    l.update(cx, |l, cx| l.set_try_as(None, cx));
                }
            };
            if chosen == r {
                col = col.child(
                    div()
                        .flex()
                        .gap(px(4.))
                        .text_color(t.text3)
                        .child(format!("Remembered for .{ext_s} files ·"))
                        .child(link("preview-forget", "Forget", cx).on_click(forget)),
                );
            } else {
                col = col.child(link("preview-forget", format!("Stop previewing .{ext_s} files as {}", preview_label(r)), cx).on_click(forget));
            }
        }
    }
    col.into_any_element()
}
