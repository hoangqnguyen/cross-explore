//! Small building blocks shared by every view: buttons, toggles, menus,
//! modals, text fields and scrollbars, styled like the web UI's Fluent look.

pub mod menu;
pub mod modal;
pub mod scrollbar;
pub mod text_input;

use crate::icons::{icon, Icon};
use crate::theme::{with_alpha, Theme};
use gpui::{div, prelude::*, px, AnyElement, App, ClickEvent, Div, ElementId, SharedString, Stateful, Window};

/// A flat toolbar button with an icon and optional label (the command bar's).
pub fn tool_button(id: impl Into<ElementId>, i: Option<Icon>, label: Option<SharedString>, enabled: bool, cx: &App) -> Stateful<Div> {
    let t = *Theme::get(cx);
    let color = if enabled { t.text } else { with_alpha(t.text, 0.35) };
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(6.))
        .h(px(32.))
        .px(px(if label.is_some() { 10. } else { 8. }))
        .rounded(px(6.))
        .text_size(px(13.))
        .text_color(color)
        .when(enabled, |d| d.hover(|s| s.bg(t.hover)).active(|s| s.bg(t.pressed)).cursor_pointer())
        .when_some(i, |d, i| d.child(icon(i, px(16.), color)))
        .when_some(label, |d, l| d.child(l))
}

/// A square icon button (title bar, address bar).
pub fn icon_button(id: impl Into<ElementId>, i: Icon, enabled: bool, cx: &App) -> Stateful<Div> {
    let t = *Theme::get(cx);
    let color = if enabled { t.text2 } else { with_alpha(t.text2, 0.35) };
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(28.))
        .rounded(px(6.))
        .when(enabled, |d| d.hover(|s| s.bg(t.hover)).active(|s| s.bg(t.pressed)).cursor_pointer())
        .child(icon(i, px(16.), color))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ButtonKind {
    Primary,
    Secondary,
    Danger,
}

/// A dialog button.
pub fn button(id: impl Into<ElementId>, label: impl Into<SharedString>, kind: ButtonKind, cx: &App) -> Stateful<Div> {
    let t = *Theme::get(cx);
    let (bg, fg, border) = match kind {
        ButtonKind::Primary => (t.accent, t.accent_text, t.accent),
        ButtonKind::Danger => (t.danger, if t.dark { gpui::black() } else { gpui::white() }, t.danger),
        ButtonKind::Secondary => (t.layer2, t.text, t.stroke_strong),
    };
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .h(px(32.))
        .min_w(px(80.))
        .px(px(14.))
        .rounded(px(6.))
        .bg(bg)
        .border_1()
        .border_color(border)
        .text_size(px(13.))
        .text_color(fg)
        .cursor_pointer()
        .hover(move |s| s.opacity(0.9))
        .active(|s| s.opacity(0.8))
        .child(label.into())
}

/// An on/off switch.
pub fn toggle(id: impl Into<ElementId>, on: bool, cx: &App, on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Stateful<Div> {
    let t = *Theme::get(cx);
    div()
        .id(id)
        .flex_none()
        .w(px(40.))
        .h(px(20.))
        .rounded_full()
        .border_1()
        .border_color(if on { t.accent } else { t.text2 })
        .bg(if on { t.accent } else { gpui::transparent_black() })
        .cursor_pointer()
        .relative()
        .child(
            div()
                .absolute()
                .top(px(if on { 3. } else { 4. }))
                .left(px(if on { 22. } else { 4. }))
                .size(px(if on { 12. } else { 10. }))
                .rounded_full()
                .bg(if on { t.accent_text } else { t.text2 }),
        )
        .on_click(on_click)
}

/// A checkbox with a label.
pub fn checkbox(id: impl Into<ElementId>, checked: bool, label: impl Into<SharedString>, cx: &App, on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Stateful<Div> {
    let t = *Theme::get(cx);
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(8.))
        .cursor_pointer()
        .text_size(px(13.))
        .text_color(t.text)
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .size(px(16.))
                .rounded(px(4.))
                .border_1()
                .border_color(if checked { t.accent } else { t.stroke_strong })
                .bg(if checked { t.accent } else { t.layer2 })
                .when(checked, |d| d.child(icon(Icon::Check, px(12.), t.accent_text))),
        )
        .child(label.into())
        .on_click(on_click)
}

pub fn separator_v(cx: &App) -> Div {
    let t = Theme::get(cx);
    div().w(px(1.)).h(px(20.)).mx(px(4.)).bg(t.stroke_strong).flex_none()
}

/// The quick ease used when a menu, palette or dialog appears.
pub fn pop_in() -> gpui::Animation {
    gpui::Animation::new(std::time::Duration::from_millis(140)).with_easing(gpui::ease_out_quint())
}

/// A tooltip view.
pub struct Tooltip {
    text: SharedString,
}

impl Render for Tooltip {
    fn render(&mut self, _: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        let t = Theme::get(cx);
        div()
            .px(px(8.))
            .py(px(4.))
            .rounded(px(4.))
            .bg(t.flyout)
            .border_1()
            .border_color(t.stroke_strong)
            .shadow_md()
            .text_size(px(12.))
            .text_color(t.text)
            .child(self.text.clone())
    }
}

pub fn tooltip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> gpui::AnyView + 'static {
    let text: SharedString = text.into();
    move |_, cx| cx.new(|_| Tooltip { text: text.clone() }).into()
}

/// A spinner: a ring with a moving arc.
pub fn spinner(size: f32, cx: &App) -> AnyElement {
    let t = *Theme::get(cx);
    use gpui::{Animation, AnimationExt, Transformation};
    crate::icons::icon(Icon::Reload, px(size), t.text2)
        .with_animation("spin", Animation::new(std::time::Duration::from_millis(900)).repeat(), |s, delta| {
            s.with_transformation(Transformation::rotate(gpui::percentage(delta)))
        })
        .into_any_element()
}
