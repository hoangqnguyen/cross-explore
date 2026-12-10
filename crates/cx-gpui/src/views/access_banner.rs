//! macOS asks separately for Desktop, Documents, Downloads, drives… A file
//! manager is expected to have Full Disk Access instead: one grant, no more
//! prompts. This banner offers it until granted (or dismissed).

use crate::icons::{icon, Icon};
use crate::settings::Settings;
use crate::theme::Theme;
use crate::ui::{button, tooltip, ButtonKind};
use gpui::{div, prelude::*, px, AnyElement, App, Context, FontWeight};

#[derive(Default)]
pub struct AccessBanner {
    pub needed: bool,
    pub waiting: bool,
}

impl AccessBanner {
    /// Re-check (at start and whenever the window is activated).
    pub fn check<V: 'static>(&mut self, cx: &mut Context<V>) {
        let needed = cfg!(target_os = "macos") && !Settings::get(cx).fda_dismissed && !cx_engine::system::full_disk_access();
        if needed != self.needed {
            self.needed = needed;
            cx.notify();
        }
    }

    pub fn render(&self, on_grant: impl Fn(&mut App) + 'static, cx: &App) -> Option<AnyElement> {
        if !self.needed || Settings::get(cx).fda_dismissed {
            return None;
        }
        let t = *Theme::get(cx);
        let text = if self.waiting {
            div()
                .child("In System Settings, turn on ")
                .child(div().font_weight(FontWeight::SEMIBOLD).child("Cross Explore"))
                .child(" under Full Disk Access (use + if it isn't listed), then come back. Restart the app if macOS asks.")
        } else {
            div()
                .child(div().font_weight(FontWeight::SEMIBOLD).child("Stop the “would like to access” prompts."))
                .child(" Give Cross Explore Full Disk Access once, like other file managers.")
        };
        Some(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(10.))
                .px(px(12.))
                .py(px(8.))
                .bg(t.accent_soft)
                .border_b_1()
                .border_color(t.stroke)
                .text_size(px(12.5))
                .text_color(t.text)
                .child(icon(Icon::Lock, px(16.), t.accent))
                .child(text.flex().flex_wrap().flex_1())
                .child(
                    button("fda-grant", if self.waiting { "Open Settings again" } else { "Allow access…" }, ButtonKind::Primary, cx)
                        .h(px(28.))
                        .on_click(move |_, _, cx| on_grant(cx)),
                )
                .child(
                    div()
                        .id("fda-dismiss")
                        .p(px(5.))
                        .rounded(px(4.))
                        .hover(|s| s.bg(t.hover))
                        .cursor_pointer()
                        .tooltip(tooltip("Don't show again"))
                        .child(icon(Icon::Close, px(12.), t.text2))
                        .on_click(|_, _, cx| Settings::update(cx, |d| d.fda_dismissed = true)),
                )
                .into_any_element(),
        )
    }
}
