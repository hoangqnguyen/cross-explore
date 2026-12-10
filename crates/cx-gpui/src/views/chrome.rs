//! The window's fixed parts (title bar, command bar, sidebar) as views of
//! their own, so the root can embed them cached: scrolling a list, hovering
//! a row or a thumbnail arriving then redraws the list alone instead of the
//! whole window. Each part redraws when the app state it shows changes.

use crate::settings::Settings;
use crate::state::AppState;
use gpui::{AnyElement, App, Context, IntoElement, Render, Subscription, Window};

pub type RenderFn = fn(&mut Window, &mut App) -> AnyElement;

pub struct Chrome {
    render: RenderFn,
    _subs: Vec<Subscription>,
}

impl Chrome {
    pub fn new(render: RenderFn, cx: &mut Context<Self>) -> Chrome {
        let st = AppState::get(cx).clone();
        let subs = vec![
            cx.observe(&st.workspace, |_, _, cx| cx.notify()),
            cx.observe(&st.transfers, |_, _, cx| cx.notify()),
            cx.observe(&st.devices, |_, _, cx| cx.notify()),
            cx.observe(&st.ui, |_, _, cx| cx.notify()),
            cx.observe(&Settings::entity(cx), |_, _, cx| cx.notify()),
        ];
        Chrome { render, _subs: subs }
    }
}

impl Render for Chrome {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        (self.render)(window, cx)
    }
}
