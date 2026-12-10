//! Popup menus (context menus, toolbar dropdowns) with submenus, checks,
//! shortcuts and keyboard navigation.

use crate::icons::{icon, Icon};
use crate::state::{AppState, MenuItem};
use crate::theme::Theme;
use gpui::{
    actions, anchored, deferred, div, prelude::*, px, App, Context, Anchor, ElementId, Entity, FocusHandle, Focusable, KeyBinding, Pixels, Point, Window,
};
use std::rc::Rc;

actions!(menu, [MenuUp, MenuDown, MenuConfirm, MenuCancel, MenuOpenSub, MenuCloseSub]);

pub fn bind_keys(cx: &mut App) {
    let ctx = Some("Menu");
    cx.bind_keys([
        KeyBinding::new("up", MenuUp, ctx),
        KeyBinding::new("down", MenuDown, ctx),
        KeyBinding::new("enter", MenuConfirm, ctx),
        KeyBinding::new("space", MenuConfirm, ctx),
        KeyBinding::new("escape", MenuCancel, ctx),
        KeyBinding::new("right", MenuOpenSub, ctx),
        KeyBinding::new("left", MenuCloseSub, ctx),
    ]);
}

pub struct MenuView {
    pub items: Rc<Vec<MenuItem>>,
    highlighted: Option<usize>,
    open_sub: Option<(usize, Entity<MenuView>)>,
    focus: FocusHandle,
    is_sub: bool,
}

impl MenuView {
    pub fn new(items: Rc<Vec<MenuItem>>, is_sub: bool, cx: &mut Context<Self>) -> MenuView {
        MenuView { items, highlighted: None, open_sub: None, focus: cx.focus_handle(), is_sub }
    }

    fn selectable(&self, i: usize) -> bool {
        matches!(self.items.get(i), Some(MenuItem::Action { enabled: true, .. }) | Some(MenuItem::Submenu { .. }))
    }

    fn step(&mut self, dir: isize, cx: &mut Context<Self>) {
        let n = self.items.len() as isize;
        if n == 0 {
            return;
        }
        let mut i = self.highlighted.map(|h| h as isize).unwrap_or(if dir > 0 { -1 } else { n });
        for _ in 0..n {
            i = (i + dir + n) % n;
            if self.selectable(i as usize) {
                self.highlighted = Some(i as usize);
                break;
            }
        }
        cx.notify();
    }

    fn up(&mut self, _: &MenuUp, _: &mut Window, cx: &mut Context<Self>) {
        self.step(-1, cx);
    }
    fn down(&mut self, _: &MenuDown, _: &mut Window, cx: &mut Context<Self>) {
        self.step(1, cx);
    }
    fn confirm(&mut self, _: &MenuConfirm, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(i) = self.highlighted {
            self.activate(i, window, cx);
        }
    }
    fn cancel(&mut self, _: &MenuCancel, _: &mut Window, cx: &mut Context<Self>) {
        close(cx);
    }
    fn open_sub_key(&mut self, _: &MenuOpenSub, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(i) = self.highlighted {
            if let Some(MenuItem::Submenu { items, .. }) = self.items.get(i) {
                let items = items.clone();
                let sub = cx.new(|cx| MenuView::new(items, true, cx));
                sub.update(cx, |s, cx| s.step(1, cx));
                let fh = sub.read(cx).focus.clone();
                self.open_sub = Some((i, sub));
                window.focus(&fh, cx);
                cx.notify();
            }
        }
    }
    fn close_sub_key(&mut self, _: &MenuCloseSub, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_sub {
            cx.propagate();
            return;
        }
        if self.open_sub.take().is_some() {
            window.focus(&self.focus, cx);
            cx.notify();
        }
    }

    fn activate(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        match self.items.get(i).cloned() {
            Some(MenuItem::Action { enabled: true, action, .. }) => {
                close(cx);
                action(window, cx);
            }
            Some(MenuItem::Submenu { items, .. }) => {
                let sub = cx.new(|cx| MenuView::new(items, true, cx));
                self.open_sub = Some((i, sub));
                cx.notify();
            }
            _ => {}
        }
    }
}

fn close(cx: &mut App) {
    let ui = AppState::get(cx).ui.clone();
    ui.update(cx, |u, cx| u.close_menu(cx));
}

impl Focusable for MenuView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for MenuView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *Theme::get(cx);
        let any_icon = self.items.iter().any(|i| matches!(i, MenuItem::Action { icon: Some(_), .. } | MenuItem::Action { checked: Some(_), .. } | MenuItem::Submenu { icon: Some(_), .. }));
        let open_sub = self.open_sub.clone();
        div()
            .key_context("Menu")
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::up))
            .on_action(cx.listener(Self::down))
            .on_action(cx.listener(Self::confirm))
            .on_action(cx.listener(Self::cancel))
            .on_action(cx.listener(Self::open_sub_key))
            .on_action(cx.listener(Self::close_sub_key))
            .occlude()
            .flex()
            .flex_col()
            .min_w(px(220.))
            .max_w(px(420.))
            .p(px(4.))
            .rounded(px(8.))
            .bg(t.flyout)
            .border_1()
            .border_color(t.stroke_strong)
            .shadow_lg()
            .text_size(px(13.))
            .text_color(t.text)
            .children(self.items.iter().enumerate().map(|(i, item)| {
                let hl = self.highlighted == Some(i);
                match item {
                    MenuItem::Separator => div().my(px(4.)).mx(px(-4.)).h(px(1.)).bg(t.stroke).into_any_element(),
                    MenuItem::Action { label, icon: ic, shortcut, enabled, checked, danger, .. } => {
                        let color = if !*enabled { t.text3 } else if *danger { t.danger } else { t.text };
                        div()
                            .id(ElementId::Integer(i as u64))
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .h(px(30.))
                            .px(px(10.))
                            .rounded(px(5.))
                            .text_color(color)
                            .when(hl && *enabled, |d| d.bg(t.hover))
                            .when(*enabled, |d| d.hover(|s| s.bg(t.hover)).cursor_pointer())
                            .when(any_icon, |d| {
                                d.child(div().size(px(16.)).flex_none().map(|d| match (checked, ic) {
                                    (Some(true), _) => d.child(icon(Icon::Check, px(16.), t.accent)),
                                    (_, Some(ic)) => d.child(icon(*ic, px(16.), color)),
                                    _ => d,
                                }))
                            })
                            .child(div().flex_1().truncate().child(label.clone()))
                            .when_some(shortcut.clone(), |d, s| d.child(div().pl(px(16.)).text_size(px(12.)).text_color(t.text3).child(s)))
                            .on_hover(cx.listener(move |m, hovered: &bool, _, cx| {
                                if *hovered {
                                    m.highlighted = Some(i);
                                    if m.open_sub.as_ref().is_some_and(|(j, _)| *j != i) {
                                        m.open_sub = None;
                                    }
                                    cx.notify();
                                }
                            }))
                            .on_click(cx.listener(move |m, _, w, cx| m.activate(i, w, cx)))
                            .into_any_element()
                    }
                    MenuItem::Submenu { label, icon: ic, .. } => {
                        let is_open = open_sub.as_ref().is_some_and(|(j, _)| *j == i);
                        div()
                            .id(ElementId::Integer(i as u64))
                            .relative()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .h(px(30.))
                            .px(px(10.))
                            .rounded(px(5.))
                            .cursor_pointer()
                            .when(hl || is_open, |d| d.bg(t.hover))
                            .hover(|s| s.bg(t.hover))
                            .when(any_icon, |d| d.child(div().size(px(16.)).flex_none().when_some(*ic, |d, ic| d.child(icon(ic, px(16.), t.text)))))
                            .child(div().flex_1().child(label.clone()))
                            .child(icon(Icon::ChevronRight, px(14.), t.text3))
                            .on_hover(cx.listener(move |m, hovered: &bool, w, cx| {
                                if *hovered {
                                    m.highlighted = Some(i);
                                    if !m.open_sub.as_ref().is_some_and(|(j, _)| *j == i) {
                                        m.activate(i, w, cx);
                                    }
                                }
                            }))
                            .on_click(cx.listener(move |m, _, w, cx| m.activate(i, w, cx)))
                            .when_some(open_sub.clone().filter(|(j, _)| *j == i), |d, (_, sub)| {
                                d.child(deferred(anchored().anchor(Anchor::TopLeft).snap_to_window_with_margin(px(8.)).child(div().ml(px(200.)).mt(px(-4.)).child(sub))).with_priority(3))
                            })
                            .into_any_element()
                    }
                }
            }))
    }
}

/// The open menu as an overlay at its position (rendered by the root view).
pub fn overlay(view: Entity<MenuView>, position: Point<Pixels>) -> impl IntoElement {
    deferred(
        anchored()
            .position(position)
            .anchor(Anchor::TopLeft)
            .snap_to_window_with_margin(px(8.))
            .child(div().mt(px(2.)).child(view)),
    )
    .with_priority(2)
}

impl MenuView {
    pub fn focus_handle_ref(&self) -> FocusHandle {
        self.focus.clone()
    }
}
