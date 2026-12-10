//! Popup menus (context menus, toolbar dropdowns) with submenus, checks,
//! shortcuts and keyboard navigation.

use crate::icons::{icon, Icon};
use crate::state::{AppState, MenuItem};
use crate::theme::{with_alpha, Theme};
use gpui::{AnimationExt, 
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
    /// The menu's right edge last frame: a submenu opens to the left when
    /// there's no room on the right, like a native menu.
    right_edge: Pixels,
}

impl MenuView {
    pub fn new(items: Rc<Vec<MenuItem>>, is_sub: bool, cx: &mut Context<Self>) -> MenuView {
        MenuView { items, highlighted: None, open_sub: None, focus: cx.focus_handle(), is_sub, right_edge: px(0.) }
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *Theme::get(cx);
        let flip = self.right_edge + px(240.) > window.viewport_size().width;
        let me = cx.entity().downgrade();
        let any_icon = self.items.iter().any(|i| matches!(i, MenuItem::Action { icon: Some(_), .. } | MenuItem::Action { checked: Some(_), .. } | MenuItem::Submenu { icon: Some(_), .. }));
        let open_sub = self.open_sub.clone();
        div()
            .key_context("Menu")
            .track_focus(&self.focus)
            .relative()
            .child(
                gpui::canvas(
                    move |b, _, cx| {
                        if let Some(m) = me.upgrade() {
                            m.update(cx, |m, _| m.right_edge = b.right());
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .on_action(cx.listener(Self::up))
            .on_action(cx.listener(Self::down))
            .on_action(cx.listener(Self::confirm))
            .on_action(cx.listener(Self::cancel))
            .on_action(cx.listener(Self::open_sub_key))
            .on_action(cx.listener(Self::close_sub_key))
            .occlude()
            .flex()
            .flex_col()
            .min_w(px(200.))
            .max_w(px(420.))
            .p(px(5.))
            .rounded(px(9.))
            .bg(t.flyout)
            .border_1()
            .border_color(t.stroke_strong)
            .shadow_lg()
            .text_size(px(13.))
            .text_color(t.text)
            .children(self.items.iter().enumerate().map(|(i, item)| {
                let hl = self.highlighted == Some(i);
                match item {
                    MenuItem::Separator => div().my(px(5.)).mx(px(9.)).h(px(1.)).bg(t.stroke_strong).into_any_element(),
                    MenuItem::Action { label, icon: ic, shortcut, enabled, checked, danger, .. } => {
                        // Like a native menu: the highlighted item fills with the accent.
                        let lit = hl && *enabled;
                        let color = if !*enabled { t.text3 } else if lit { t.accent_text } else if *danger { t.danger } else { t.text };
                        let icon_color = if lit || !*enabled || *danger { color } else { t.text2 };
                        div()
                            .id(ElementId::Integer(i as u64))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .h(px(26.))
                            .px(px(9.))
                            .rounded(px(5.))
                            .text_color(color)
                            .when(lit, |d| d.bg(t.accent))
                            .when(*enabled, |d| d.cursor_pointer())
                            .when(any_icon, |d| {
                                d.child(div().size(px(15.)).flex_none().flex().items_center().justify_center().map(|d| match (checked, ic) {
                                    (Some(true), _) => d.child(icon(Icon::Check, px(14.), if lit { color } else { t.accent })),
                                    (_, Some(ic)) => d.child(icon(*ic, px(14.), icon_color)),
                                    _ => d,
                                }))
                            })
                            .child(div().flex_1().truncate().child(label.clone()))
                            .when_some(shortcut.clone(), |d, s| {
                                d.child(div().pl(px(20.)).text_size(px(12.)).text_color(if lit { with_alpha(t.accent_text, 0.8) } else { t.text3 }).child(s))
                            })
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
                        let lit = hl || is_open;
                        let color = if lit { t.accent_text } else { t.text };
                        div()
                            .id(ElementId::Integer(i as u64))
                            .relative()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .h(px(26.))
                            .px(px(9.))
                            .rounded(px(5.))
                            .cursor_pointer()
                            .text_color(color)
                            .when(lit, |d| d.bg(t.accent))
                            .when(any_icon, |d| {
                                d.child(div().size(px(15.)).flex_none().flex().items_center().justify_center().when_some(*ic, |d, ic| d.child(icon(ic, px(14.), if lit { color } else { t.text2 }))))
                            })
                            .child(div().flex_1().child(label.clone()))
                            .child(icon(Icon::ChevronRight, px(12.), if lit { color } else { t.text3 }))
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
                                // Opens beside the item, flush with the parent menu's right edge.
                                d.child(if flip {
                                    div()
                                        .absolute()
                                        .top(px(-6.))
                                        .left_0()
                                        .child(deferred(anchored().anchor(Anchor::TopRight).snap_to_window_with_margin(px(8.)).child(div().mr(px(14.)).child(sub))).with_priority(3))
                                } else {
                                    div()
                                        .absolute()
                                        .top(px(-6.))
                                        .left(gpui::relative(1.))
                                        .child(deferred(anchored().anchor(Anchor::TopLeft).snap_to_window_with_margin(px(8.)).child(div().ml(px(6.)).child(sub))).with_priority(3))
                                })
                            })
                            .into_any_element()
                    }
                }
            }))
    }
}

/// The open menu as an overlay at its position (rendered by the root view).
pub fn overlay(view: Entity<MenuView>, position: Point<Pixels>) -> impl IntoElement {
    let id = view.entity_id().as_u64();
    deferred(
        anchored()
            .position(position)
            .anchor(Anchor::TopLeft)
            .snap_to_window_with_margin(px(8.))
            .child(div().mt(px(2.)).child(view).with_animation(("menu-pop", id), crate::ui::pop_in(), |el, d| el.opacity(d))),
    )
    .with_priority(2)
}

impl MenuView {
    pub fn focus_handle_ref(&self) -> FocusHandle {
        self.focus.clone()
    }
}
