//! The window's root view: lays out the bars, sidebar and panes, and hosts
//! the overlays (menus, dialogs, toasts, Quick Look, palette, transfers).

use crate::commands::{self, RunCommand};
use crate::settings::Settings;
use crate::state::{self, AppState};
use crate::theme::Theme;
use crate::views::pane::PaneView;
use crate::views::status_bar::StatusBar;
use crate::views::{command_bar, preview, quicklook, sidebar, terminal, titlebar, toasts, transfers};
use crate::workspace::ws;
use gpui::{div, prelude::*, px, Context, Entity, FocusHandle, MouseButton, Subscription, Window};

pub struct Root {
    panes: [Entity<PaneView>; 2],
    status: Entity<StatusBar>,
    banner: crate::views::access_banner::AccessBanner,
    focus: FocusHandle,
    /// Where focus was before a menu opened (restored when it closes).
    before_menu: Option<FocusHandle>,
    _subs: Vec<Subscription>,
}

impl Root {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Root {
        let panes = [cx.new(|cx| PaneView::new(0, window, cx)), cx.new(|cx| PaneView::new(1, window, cx))];
        let status = cx.new(StatusBar::new);
        let st = AppState::get(cx).clone();
        let subs = vec![
            cx.observe(&st.workspace, |_, _, cx| cx.notify()),
            cx.observe(&st.ui, |_, _, cx| cx.notify()),
            cx.observe(&st.toasts, |_, _, cx| cx.notify()),
            cx.observe(&crate::opening::Openings::entity(cx), |_, _, cx| cx.notify()),
            cx.observe(&st.transfers, |_, _, cx| cx.notify()),
            cx.observe(&st.devices, |_, _, cx| cx.notify()),
            cx.observe(&Settings::entity(cx), |_, _, cx| cx.notify()),
            cx.observe_window_activation(window, |this: &mut Root, window, cx| {
                if window.is_window_active() {
                    this.banner.check(cx);
                }
            }),
            cx.observe_window_appearance(window, |_, window, cx| {
                let s = Settings::get(cx);
                let t = Theme::for_appearance(&s.theme, window.appearance(), s.compact);
                cx.set_global(t);
                cx.notify();
            }),
        ];
        let focus = cx.focus_handle();
        state::update_ui(cx, |u| u.focus_list_request = true);
        let mut banner = crate::views::access_banner::AccessBanner::default();
        banner.check(cx);
        Root { panes, status, banner, focus, before_menu: None, _subs: subs }
    }
}

impl Render for Root {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        {
            // Keep the theme in step with the window and settings.
            let s = Settings::get(cx);
            let want = Theme::for_appearance(&s.theme, window.appearance(), s.compact);
            if want.dark != Theme::get(cx).dark || want.compact != Theme::get(cx).compact {
                cx.set_global(want);
            }
        }
        let t = *Theme::get(cx);
        let dual = Settings::get(cx).dual;
        let preview_on = Settings::get(cx).preview_pane;
        let active_pane = ws(cx).read(cx).pane_index(cx);

        // Requests that need the window.
        if state::ui(cx).focus_list_request && state::ui(cx).dialog.is_none() {
            state::update_ui(cx, |u| u.focus_list_request = false);
            let list = self.panes[active_pane].read(cx).list.clone();
            let fh = list.read(cx).focus.clone();
            window.focus(&fh, cx);
        }
        let menu = state::ui(cx).menu.as_ref().map(|m| (m.view.clone(), m.position, m.focus_pending));
        if menu.is_none() {
            if let Some(prev) = self.before_menu.take() {
                window.focus(&prev, cx);
            }
        }
        if let Some((view, _, true)) = &menu {
            if self.before_menu.is_none() {
                self.before_menu = window.focused(cx);
            }
            let fh = view.read(cx).focus_handle_ref();
            window.focus(&fh, cx);
            let ui = AppState::get(cx).ui.clone();
            ui.update(cx, |u, _| {
                if let Some(m) = u.menu.as_mut() {
                    m.focus_pending = false
                }
            });
        }
        let dialog = state::ui(cx).dialog.clone();
        let palette = state::ui(cx).palette.clone();

        let panes_el = div()
            .flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(self.panes[0].clone())
            .when(dual, |d| d.child(div().w(px(1.)).h_full().bg(t.stroke_strong)).child(self.panes[1].clone()));

        let terminal_el = terminal::render(window, cx);
        let this = cx.entity();
        let banner = self.banner.render(
            move |cx| {
                this.update(cx, |r, cx| {
                    r.banner.waiting = true;
                    cx.notify()
                });
                let _ = cx_engine::system::open_full_disk_access_settings();
            },
            cx,
        );
        let dock_right = Settings::get(cx).terminal_dock == "right";

        div()
            .id("root")
            .key_context("Workspace")
            .track_focus(&self.focus)
            .on_action(|a: &RunCommand, w, cx| commands::run(a.0, w, cx))
            .on_mouse_down(MouseButton::Navigate(gpui::NavigationDirection::Back), |_, w, cx| commands::run("nav.back", w, cx))
            .on_mouse_down(MouseButton::Navigate(gpui::NavigationDirection::Forward), |_, w, cx| commands::run("nav.forward", w, cx))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(t.window)
            .text_color(t.text)
            .font_family(crate::theme::ui_font())
            .text_size(px(13.))
            .child(titlebar::render(window, cx))
            .child(command_bar::render(window, cx))
            .children(banner)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(sidebar::render(window, cx))
                    .child(div().w(px(1.)).h_full().bg(t.stroke))
                    .child(
                        div()
                            .flex()
                            .when(!dock_right, |d| d.flex_col())
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .child(
                                div()
                                    .flex()
                                    .flex_1()
                                    .min_h_0()
                                    .min_w_0()
                                    .child(panes_el)
                                    .when(preview_on, |d| d.child(div().w(px(1.)).h_full().bg(t.stroke)).child(preview::render(window, cx))),
                            )
                            .children(terminal_el),
                    ),
            )
            .child(self.status.clone())
            .child(toasts::render(cx))
            .children(transfers::render(window, cx))
            .children(quicklook::render(window, cx))
            .children(palette)
            .children(dialog.map(|d| div().absolute().inset_0().child(d)))
            .when_some(menu, |d, (view, pos, _)| {
                d.child(
                    div()
                        .id("menu-backdrop")
                        .absolute()
                        .inset_0()
                        .occlude()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| AppState::get(cx).ui.clone().update(cx, |u, cx| u.close_menu(cx)))
                        .on_mouse_down(MouseButton::Right, |_, _, cx| AppState::get(cx).ui.clone().update(cx, |u, cx| u.close_menu(cx))),
                )
                .child(crate::ui::menu::overlay(view, pos))
            })
    }
}
