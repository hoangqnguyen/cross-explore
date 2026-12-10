//! Form pieces the settings-style dialogs share: grouped cards with rows
//! (the web's `.group` / `.card` / `.srow`), a drop-down select built on the
//! app menu, small link and remove buttons.

use crate::icons::{icon, Icon};
use crate::state::{self, MenuItem};
use crate::theme::Theme;
use gpui::{div, point, prelude::*, px, AnyElement, App, ClickEvent, Div, ElementId, FontWeight, SharedString, Stateful, Window};
use std::rc::Rc;

/// An uppercase group title above a card.
pub fn group_title(title: impl Into<SharedString>, cx: &App) -> Div {
    let t = Theme::get(cx);
    div()
        .mx(px(2.))
        .mb(px(6.))
        .text_size(px(11.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(t.text3)
        .child(title.into().to_uppercase())
}

/// A rounded card whose rows are divided by hairlines.
pub fn card(rows: Vec<AnyElement>, cx: &App) -> Div {
    let t = *Theme::get(cx);
    div()
        .flex()
        .flex_col()
        .rounded(px(8.))
        .bg(t.layer2)
        .border_1()
        .border_color(t.stroke)
        .overflow_hidden()
        .children(rows.into_iter().enumerate().map(move |(i, r)| div().when(i > 0, |d| d.border_t_1().border_color(t.stroke)).child(r)))
}

/// Title + card, with the gap that follows a group.
pub fn group(title: impl Into<SharedString>, rows: Vec<AnyElement>, cx: &App) -> Div {
    div().flex().flex_col().mb(px(20.)).child(group_title(title, cx)).child(card(rows, cx))
}

/// A settings row: label (and hint) on the left, the control on the right.
pub fn srow(label: impl Into<SharedString>, hint: Option<SharedString>, control: impl IntoElement, cx: &App) -> Div {
    let t = Theme::get(cx);
    div()
        .flex()
        .items_center()
        .gap(px(10.))
        .min_h(px(42.))
        .px(px(14.))
        .py(px(8.))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(1.))
                .flex_1()
                .min_w_0()
                .child(div().text_size(px(13.)).text_color(t.text).child(label.into()))
                .when_some(hint, |d, h| d.child(div().text_size(px(11.5)).text_color(t.text3).child(h))),
        )
        .child(control)
}

/// A line of muted text inside a card ("No saved servers.").
pub fn empty_note(text: impl Into<SharedString>, cx: &App) -> Div {
    let t = Theme::get(cx);
    div().px(px(14.)).py(px(12.)).text_size(px(12.5)).text_color(t.text3).child(text.into())
}

/// The position just below a click, where a drop-down opens.
pub fn below(e: &ClickEvent) -> gpui::Point<gpui::Pixels> {
    let p = e.position();
    point(p.x - px(12.), p.y + px(14.))
}

/// A drop-down select (the web's `<select>`): shows the current option's
/// label and opens a menu of the options, the current one checked.
pub fn select<T: Clone + PartialEq + 'static>(
    id: impl Into<ElementId>,
    options: Vec<(T, SharedString)>,
    current: T,
    cx: &App,
    on_pick: impl Fn(T, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let t = *Theme::get(cx);
    let label = options.iter().find(|(v, _)| *v == current).map(|(_, l)| l.clone()).unwrap_or_default();
    let on_pick = Rc::new(on_pick);
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(6.))
        .h(px(28.))
        .pl(px(9.))
        .pr(px(6.))
        .rounded(px(6.))
        .bg(t.layer)
        .border_1()
        .border_color(t.stroke_strong)
        .text_size(px(12.5))
        .text_color(t.text)
        .cursor_pointer()
        .hover(|s| s.bg(t.hover))
        .child(label)
        .child(icon(Icon::ChevronDown, px(12.), t.text3))
        .on_click(move |e, _, cx| {
            let items = options
                .iter()
                .map(|(v, l)| {
                    let checked = *v == current;
                    let (v, f) = (v.clone(), on_pick.clone());
                    MenuItem::new(l.clone(), move |w, cx| f(v.clone(), w, cx)).checked(checked)
                })
                .collect();
            state::open_menu(cx, items, below(e));
        })
}

/// A small text button in the accent color.
pub fn link(id: impl Into<ElementId>, label: impl Into<SharedString>, enabled: bool, cx: &App) -> Stateful<Div> {
    let t = Theme::get(cx);
    div()
        .id(id)
        .flex_none()
        .text_size(px(12.))
        .text_color(if enabled { t.accent } else { t.text3 })
        .when(enabled, |d| d.cursor_pointer().hover(|s| s.opacity(0.8)))
        .child(label.into())
}

/// A round "×" button that removes an entry.
pub fn remove_button(id: impl Into<ElementId>, cx: &App) -> Stateful<Div> {
    let t = *Theme::get(cx);
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(24.))
        .rounded_full()
        .cursor_pointer()
        .hover(|s| s.bg(t.hover))
        .child(icon(Icon::Close, px(12.), t.text3))
}

/// A full-width accent action row inside a card ("Share a folder…").
pub fn add_row(id: impl Into<ElementId>, i: Icon, label: impl Into<SharedString>, cx: &App) -> Stateful<Div> {
    let t = *Theme::get(cx);
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(6.))
        .w_full()
        .h(px(38.))
        .px(px(14.))
        .text_size(px(12.5))
        .font_weight(FontWeight::MEDIUM)
        .text_color(t.accent)
        .cursor_pointer()
        .hover(|s| s.bg(t.hover))
        .child(icon(i, px(14.), t.accent))
        .child(label.into())
}

/// A small outlined button inside a row ("Customize…").
pub fn small_button(id: impl Into<ElementId>, label: impl Into<SharedString>, cx: &App) -> Stateful<Div> {
    let t = *Theme::get(cx);
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .h(px(28.))
        .px(px(12.))
        .rounded(px(6.))
        .bg(t.layer)
        .border_1()
        .border_color(t.stroke_strong)
        .text_size(px(12.5))
        .text_color(t.text)
        .cursor_pointer()
        .hover(|s| s.bg(t.hover))
        .child(label.into())
}

/// An icon in a soft square, leading an entry row.
pub fn entry_icon(i: Icon, cx: &App) -> Div {
    let t = Theme::get(cx);
    div().flex().flex_none().items_center().justify_center().size(px(26.)).rounded(px(6.)).bg(t.hover).child(icon(i, px(15.), t.text2))
}

/// An entry row: icon, title and one-line detail, then optional trailing controls.
pub fn entry(i: Icon, title: impl Into<SharedString>, detail: impl Into<SharedString>, trailing: Vec<AnyElement>, cx: &App) -> Div {
    let t = Theme::get(cx);
    div()
        .flex()
        .items_center()
        .gap(px(10.))
        .min_h(px(42.))
        .px(px(14.))
        .py(px(8.))
        .child(entry_icon(i, cx))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(1.))
                .flex_1()
                .min_w_0()
                .child(div().text_size(px(13.)).text_color(t.text).truncate().child(title.into()))
                .child(div().text_size(px(11.5)).text_color(t.text3).truncate().child(detail.into())),
        )
        .children(trailing)
}
