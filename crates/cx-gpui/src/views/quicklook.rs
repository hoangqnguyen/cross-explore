//! Quick Look: a large preview of the cursor item over the window, a port of
//! QuickLook.svelte. Arrow keys keep walking the list underneath, so you can
//! flip through photos without closing it; Space, Esc or F3 close it and
//! Enter opens the item.

use crate::format::{format_size, type_label};
use crate::icons::{icon, Icon};
use crate::preview::{self, Loader};
use crate::state::{self, toast_error};
use crate::theme::{with_alpha, Theme};
use crate::ui::tooltip;
use crate::workspace::ws;
use gpui::{actions, div, prelude::*, px, relative, AnyElement, App, Context, Entity, FocusHandle, KeyBinding, MouseButton, Subscription, Window};

actions!(quicklook, [Close, OpenItem, Prev, Next, First, Last, PagePrev, PageNext]);

/// Quick Look's keys (in the "QuickLook" key context). `commands::bind_all` calls this.
pub fn bind_keys(cx: &mut App) {
    let ctx = Some("QuickLook");
    cx.bind_keys([
        KeyBinding::new("escape", Close, ctx),
        KeyBinding::new("space", Close, ctx),
        KeyBinding::new("f3", Close, ctx),
        KeyBinding::new("enter", OpenItem, ctx),
        KeyBinding::new("left", Prev, ctx),
        KeyBinding::new("up", Prev, ctx),
        KeyBinding::new("right", Next, ctx),
        KeyBinding::new("down", Next, ctx),
        KeyBinding::new("home", First, ctx),
        KeyBinding::new("end", Last, ctx),
        KeyBinding::new("pageup", PagePrev, ctx),
        KeyBinding::new("pagedown", PageNext, ctx),
    ]);
}

pub struct QuickLookView {
    focus: FocusHandle,
    focused: bool,
    loader: Entity<Loader>,
    _sub: Subscription,
}

impl QuickLookView {
    fn new(cx: &mut Context<Self>) -> QuickLookView {
        let loader = cx.new(|cx| Loader::new(false, cx));
        // What the loader brings in redraws Quick Look.
        let sub = cx.observe(&loader, |_, _, cx| cx.notify());
        QuickLookView { focus: cx.focus_handle(), focused: false, loader, _sub: sub }
    }
}

pub fn close(cx: &mut App) {
    state::update_ui(cx, |u| {
        u.quicklook = false;
        u.focus_list_request = true;
    });
}

fn step(delta: isize, cx: &mut App) {
    ws(cx).update(cx, |w, cx| {
        let t = w.active_tab_mut(cx);
        t.move_cursor(delta, false, cx);
        cx.notify();
    });
}

fn open_current(cx: &mut App) {
    let w = ws(cx);
    let (id, item) = {
        let w = w.read(cx);
        let tab = w.active_tab(cx);
        (tab.id, current(tab, cx))
    };
    if let Some(item) = item {
        close(cx);
        w.update(cx, |w, cx| w.open_item(id, &item, false, cx));
    }
}

fn current(tab: &crate::workspace::Tab, cx: &App) -> Option<crate::folder::ItemRef> {
    tab.cursor_entry(cx).or_else(|| tab.selected_entries(cx).into_iter().next())
}

/// The Quick Look overlay, if open.
pub fn render(window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    let view = window.use_keyed_state("quicklook", cx, |_, cx| QuickLookView::new(cx));
    if !state::ui(cx).quicklook {
        if view.read(cx).focused {
            view.update(cx, |v, _| v.focused = false);
        }
        return None;
    }
    let has_entry = {
        let w = ws(cx).read(cx);
        current(w.active_tab(cx), cx).is_some()
    };
    if !has_entry {
        close(cx);
        return None;
    }
    let t = *Theme::get(cx);
    Some(
        div()
            .absolute()
            .inset_0()
            .child(
                div()
                    .id("ql-backdrop")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .bg(with_alpha(gpui::black(), 0.18))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| close(cx)),
            )
            .child(div().absolute().top(relative(0.06)).bottom(relative(0.06)).left(relative(0.10)).right(relative(0.10)).child(view))
            .text_color(t.text)
            .into_any_element(),
    )
}

fn header_button(id: &'static str, i: Icon, size: f32, tip: &'static str, cx: &App) -> gpui::Stateful<gpui::Div> {
    let t = *Theme::get(cx);
    div()
        .id(id)
        .flex_none()
        .size(px(32.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.))
        .cursor_pointer()
        .hover(|s| s.bg(t.hover))
        .tooltip(tooltip(tip))
        .child(icon(i, px(size), t.text2))
}

impl Render for QuickLookView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.focused {
            self.focused = true;
            window.focus(&self.focus, cx);
        }
        let t = *Theme::get(cx);
        let (item, uri, index, count, local, around) = {
            let w = ws(cx).read(cx);
            let tab = w.active_tab(cx);
            let item = current(tab, cx);
            let uri = item.as_ref().map(|e| tab.uri_of(e, cx));
            let index = item.as_ref().and_then(|e| tab.index_of(e.key(), cx));
            let local = tab.source(cx).info.as_ref().is_some_and(|i| i.local);
            let rows = tab.visible(cx);
            // The items an arrow key goes to next, loaded ahead.
            let around = preview::neighbors(&rows, index, |r| tab.uri_of(r, cx));
            (item, uri, index, rows.len(), local, around)
        };
        let (Some(item), Some(uri)) = (item, uri) else {
            return div().into_any_element();
        };
        let e = item.entry.clone();
        self.loader.update(cx, |l, cx| l.want(&uri, &e, around, true, cx));
        let media = self.loader.read(cx).media.clone();

        let mut sub = type_label(&e);
        if !e.is_dir {
            sub.push_str(&format!(" · {}", format_size(e.size)));
        }
        if let Some((w, h)) = media.as_ref().and_then(|m| Some((m.width?, m.height?))) {
            let (w, h) = if media.as_ref().is_some_and(|m| matches!(m.orientation, Some(5..=8))) { (h, w) } else { (w, h) };
            sub.push_str(&format!(" · {w} × {h}"));
        }
        if let Some(i) = index {
            sub.push_str(&format!(" · {} of {}", i + 1, count));
        }

        let reveal_uri = uri.clone();
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.))
            .pl(px(16.))
            .pr(px(8.))
            .py(px(8.))
            .border_b_1()
            .border_color(t.stroke)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(div().font_weight(gpui::FontWeight::SEMIBOLD).truncate().child(e.name.clone()))
                    .child(div().text_size(px(11.5)).text_color(t.text3).truncate().child(sub)),
            )
            .child(header_button("ql-open", Icon::Open, 16., "Open", cx).on_click(|_, _, cx| open_current(cx)))
            .when(local, |d| {
                d.child(header_button("ql-reveal", Icon::Folder, 16., "Show in folder", cx).on_click(move |_, _, cx| {
                    if let Err(err) = cx_engine::system::reveal_entry(&reveal_uri) {
                        toast_error(cx, crate::backend::error_text(&err));
                    }
                }))
            })
            .child(header_button("ql-close", Icon::Close, 14., "Close (Space)", cx).on_click(|_, _, cx| close(cx)));

        div()
            .id("quicklook")
            .key_context("QuickLook")
            .track_focus(&self.focus)
            .on_action(|_: &Close, _, cx| close(cx))
            .on_action(|_: &OpenItem, _, cx| open_current(cx))
            .on_action(|_: &Prev, _, cx| step(-1, cx))
            .on_action(|_: &Next, _, cx| step(1, cx))
            .on_action(|_: &First, _, cx| step(isize::MIN / 2, cx))
            .on_action(|_: &Last, _, cx| step(isize::MAX / 2, cx))
            .on_action(|_: &PagePrev, _, cx| step(-10, cx))
            .on_action(|_: &PageNext, _, cx| step(10, cx))
            .occlude()
            .size_full()
            .flex()
            .flex_col()
            .rounded(px(12.))
            .bg(t.flyout)
            .border_1()
            .border_color(t.stroke_strong)
            .shadow_lg()
            .overflow_hidden()
            .child(header)
            .child(div().relative().flex_1().min_h_0().flex().p(px(16.)).child(preview::content(&self.loader, &e, &uri, true, cx)))
            .into_any_element()
    }
}
