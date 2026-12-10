//! The modal dialog frame (backdrop, title, scrolling body, footer) and the
//! two everyday dialogs built on it: confirm and prompt.

use crate::state::close_dialog;
use crate::theme::Theme;
use crate::ui::text_input::{field, TextInput, TextInputEvent};
use crate::ui::{button, ButtonKind};
use gpui::{AnimationExt, 
    actions, div, prelude::*, px, AnyElement, App, Context, Entity, EventEmitter, FocusHandle, Focusable, KeyBinding, SharedString, Subscription, Window,
};
use std::rc::Rc;

actions!(modal, [ModalCancel, ModalConfirm]);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("escape", ModalCancel, Some("Modal")),
        KeyBinding::new("enter", ModalConfirm, Some("Modal && !TextInput")),
        KeyBinding::new("tab", crate::ui::text_input::Complete, Some("Modal && !TextInput")),
    ]);
    crate::ui::menu::bind_keys(cx);
}

/// Event a dialog view emits to be closed.
pub struct DismissEvent;

/// Frame a dialog: backdrop + centered box. `body` scrolls; `footer` holds buttons.
pub fn modal_frame(
    title: impl Into<SharedString>,
    width: f32,
    focus: &FocusHandle,
    body: impl IntoElement,
    footer: Option<AnyElement>,
    cx: &App,
) -> gpui::Div {
    let t = *Theme::get(cx);
    div()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .bg(t.scrim)
        .key_context("Modal")
        .track_focus(focus)
        .on_action(|_: &ModalCancel, _, cx| close_dialog(cx))
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| close_dialog(cx))
        .child(
            div()
                .id("modal-box")
                .occlude()
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .flex()
                .flex_col()
                .w(px(width))
                .max_w(gpui::relative(0.92))
                .max_h(gpui::relative(0.9))
                .rounded(px(12.))
                .bg(t.flyout)
                .border_1()
                .border_color(t.stroke_strong)
                .shadow_2xl()
                .text_size(px(13.))
                .text_color(t.text)
                .child(div().px(px(22.)).pt(px(20.)).pb(px(6.)).text_size(px(16.)).font_weight(gpui::FontWeight::SEMIBOLD).child(title.into()))
                .child(div().id("modal-body").flex().flex_col().px(px(22.)).pt(px(8.)).pb(px(16.)).min_h_0().flex_shrink_1().overflow_y_scroll().child(body))
                .when_some(footer, |d, f| {
                    d.child(
                        div()
                            .flex()
                            .justify_end()
                            .gap(px(8.))
                            .px(px(22.))
                            .py(px(14.))
                            .border_t_1()
                            .border_color(t.stroke)
                            .bg(t.hover)
                            .rounded_b(px(12.))
                            .child(f),
                    )
                }).with_animation("modal-pop", crate::ui::pop_in(), |el, d| el.opacity(d).mt(px(6. * (1. - d)))))
}

/// A labeled form field.
pub fn labeled(label: impl Into<SharedString>, child: impl IntoElement, cx: &App) -> gpui::Div {
    let t = Theme::get(cx);
    div()
        .flex()
        .flex_col()
        .gap(px(5.))
        .mb(px(12.))
        .child(div().text_size(px(12.)).text_color(t.text2).child(label.into()))
        .child(child)
}

// ---- confirm ----

type OnOk = Rc<dyn Fn(&mut Window, &mut App)>;

pub struct ConfirmDialog {
    title: SharedString,
    message: SharedString,
    ok: SharedString,
    danger: bool,
    on_ok: OnOk,
    focus: FocusHandle,
    focused_once: bool,
}

impl EventEmitter<DismissEvent> for ConfirmDialog {}

impl Focusable for ConfirmDialog {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl ConfirmDialog {
    fn ok(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let f = self.on_ok.clone();
        close_dialog(cx);
        f(window, cx);
    }
}

impl Render for ConfirmDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.focused_once {
            self.focused_once = true;
            window.focus(&self.focus, cx);
        }
        let footer = div()
            .flex()
            .gap(px(8.))
            .child(button("cancel", "Cancel", ButtonKind::Secondary, cx).on_click(|_, _, cx| close_dialog(cx)))
            .child(
                button("ok", self.ok.clone(), if self.danger { ButtonKind::Danger } else { ButtonKind::Primary }, cx)
                    .on_click(cx.listener(|d, _, w, cx| d.ok(w, cx))),
            )
            .into_any_element();
        modal_frame(self.title.clone(), 440., &self.focus, div().child(self.message.clone()), Some(footer), cx)
            .on_action(cx.listener(|d, _: &ModalConfirm, w, cx| d.ok(w, cx)))
    }
}

/// Ask before doing something; `on_ok` runs when confirmed.
pub fn confirm(
    cx: &mut App,
    title: impl Into<SharedString>,
    message: impl Into<SharedString>,
    ok: impl Into<SharedString>,
    danger: bool,
    on_ok: impl Fn(&mut Window, &mut App) + 'static,
) {
    let (title, message, ok) = (title.into(), message.into(), ok.into());
    let view = cx.new(|cx| ConfirmDialog { title, message, ok, danger, on_ok: Rc::new(on_ok), focus: cx.focus_handle(), focused_once: false });
    crate::state::open_dialog(cx, view.into());
}

// ---- prompt ----

type OnText = Rc<dyn Fn(String, &mut Window, &mut App)>;

pub struct PromptDialog {
    title: SharedString,
    label: SharedString,
    ok: SharedString,
    input: Entity<TextInput>,
    on_ok: OnText,
    focus: FocusHandle,
    focused_once: bool,
    pending_submit: bool,
    _sub: Subscription,
}

impl PromptDialog {
    fn ok(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.input.read(cx).text().trim().to_string();
        if text.is_empty() {
            return;
        }
        let f = self.on_ok.clone();
        close_dialog(cx);
        f(text, window, cx);
    }
}

impl Render for PromptDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.pending_submit) {
            self.ok(window, cx);
        }
        if !self.focused_once {
            self.focused_once = true;
            let input = self.input.clone();
            input.update(cx, |i, cx| {
                // File names select up to the extension, like a rename.
                let text = i.text();
                let end = match text.rfind('.') {
                    Some(d) if d > 0 => d,
                    _ => text.len(),
                };
                i.select_range(0..end, cx);
                i.focus(window, cx);
            });
        }
        let empty = self.input.read(cx).text().trim().is_empty();
        let footer = div()
            .flex()
            .gap(px(8.))
            .child(button("cancel", "Cancel", ButtonKind::Secondary, cx).on_click(|_, _, cx| close_dialog(cx)))
            .child(
                button("ok", self.ok.clone(), ButtonKind::Primary, cx)
                    .when(empty, |b| b.opacity(0.5))
                    .on_click(cx.listener(|d, _, w, cx| d.ok(w, cx))),
            )
            .into_any_element();
        let body = labeled(self.label.clone(), field(&self.input, window, cx), cx);
        modal_frame(self.title.clone(), 440., &self.focus, body, Some(footer), cx)
    }
}

/// Ask for a line of text; `on_ok` gets it trimmed (never empty).
pub fn prompt(
    cx: &mut App,
    title: SharedString,
    label: String,
    value: String,
    ok: SharedString,
    on_ok: impl Fn(String, &mut Window, &mut App) + 'static,
) {
    let view = cx.new(|cx| {
        let input = cx.new(|cx| TextInput::new(cx).with_text(value));
        let sub = cx.subscribe(&input, |d: &mut PromptDialog, _, e: &TextInputEvent, cx| match e {
            TextInputEvent::Submit => {
                // Needs the window: handled on the next render.
                d.pending_submit = true;
                cx.notify();
            }
            TextInputEvent::Cancel => close_dialog(cx),
            _ => cx.notify(),
        });
        PromptDialog { title, label: label.into(), ok, input, on_ok: Rc::new(on_ok), focus: cx.focus_handle(), focused_once: false, pending_submit: false, _sub: sub }
    });
    crate::state::open_dialog(cx, view.into());
}
