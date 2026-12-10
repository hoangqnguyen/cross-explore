//! Toast notifications, bottom center.

use crate::icons::{icon, Icon};
use crate::state::{AppState, ToastTone};
use crate::theme::Theme;
use gpui::{div, prelude::*, px, AnyElement, App};

pub fn render(cx: &mut App) -> AnyElement {
    let t = *Theme::get(cx);
    let toasts = AppState::get(cx).toasts.clone();
    let list = toasts.read(cx).list.clone();
    // A file from a server downloads before it opens: show it's happening.
    let openings = crate::opening::Openings::entity(cx).read(cx).list.clone();
    div()
        .absolute()
        .bottom(px(44.))
        .left_0()
        .right_0()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(6.))
        .children(openings.into_iter().map(|o| {
            div()
                .id(("opening", o.id))
                .occlude()
                .flex()
                .items_center()
                .gap(px(10.))
                .max_w(px(560.))
                .px(px(14.))
                .py(px(8.))
                .rounded(px(8.))
                .bg(t.flyout)
                .border_1()
                .border_color(t.stroke_strong)
                .shadow_lg()
                .text_size(px(13.))
                .text_color(t.text)
                .child(crate::file_icon::file_icon(&o.name, false, false, 20., cx))
                .child(div().flex_1().child(format!("Downloading {} to open it…", o.name)))
                .child(crate::ui::spinner(14., cx))
        }))
        .children(list.into_iter().map(|toast| {
            let id = toast.id;
            let tt = toasts.clone();
            let err = toast.tone == ToastTone::Error;
            div()
                .id(("toast", id))
                .occlude()
                .flex()
                .items_center()
                .gap(px(10.))
                .max_w(px(560.))
                .pl(px(14.))
                .pr(px(6.))
                .py(px(8.))
                .rounded(px(8.))
                .bg(t.flyout)
                .border_1()
                .border_color(if err { t.danger } else { t.stroke_strong })
                .shadow_lg()
                .text_size(px(13.))
                .text_color(t.text)
                .child(icon(if err { Icon::Warning } else { Icon::Info }, px(16.), if err { t.danger } else { t.accent }))
                .child(div().flex_1().child(toast.text.clone()))
                .child(
                    div()
                        .id(("toast-x", id))
                        .p(px(4.))
                        .rounded(px(4.))
                        .hover(|s| s.bg(t.hover))
                        .cursor_pointer()
                        .child(icon(Icon::Close, px(12.), t.text2))
                        .on_click(move |_, _, cx| tt.update(cx, |t, cx| t.dismiss(id, cx))),
                )
        }))
        .into_any_element()
}
