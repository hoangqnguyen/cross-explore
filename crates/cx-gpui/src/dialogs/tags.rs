//! Tags: a port of TagsDialog.svelte. Toggle Finder's colored tags (or any
//! other name) on one or more items; items that differ show a tag as mixed.

use crate::backend::{self, error_text};
use crate::folder::SourceKind;
use crate::state::{close_dialog, toast_error};
use crate::theme::{hex, Theme};
use crate::ui::modal::{modal_frame, ModalConfirm};
use crate::ui::text_input::{field, TextInput, TextInputEvent};
use crate::ui::{button, ButtonKind};
use crate::views::sidebar::TAG_COLORS;
use crate::workspace::ws;
use gpui::{div, prelude::*, px, App, Context, Entity, FocusHandle, SharedString, Subscription, Window};
use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq, Eq)]
enum TagState {
    Off,
    On,
    Mixed,
}

pub struct TagsDialog {
    uris: Vec<String>,
    current: HashMap<String, Vec<String>>,
    custom: Entity<TextInput>,
    focus: FocusHandle,
    focused: bool,
    saving: bool,
    _subs: Vec<Subscription>,
}

pub fn show(uris: Vec<String>, _: &mut Window, cx: &mut App) {
    if uris.is_empty() {
        return;
    }
    let view = cx.new(|cx: &mut Context<TagsDialog>| {
        let custom = cx.new(|cx| TextInput::new(cx).with_placeholder("New tag"));
        let sub = cx.subscribe(&custom, |d: &mut TagsDialog, input, e: &TextInputEvent, cx| match e {
            TextInputEvent::Submit => {
                let t = input.read(cx).text().trim().to_string();
                if t.is_empty() {
                    // An empty field: Enter saves, like the form's submit.
                    d.save(cx);
                } else {
                    d.toggle(&t);
                    input.update(cx, |i, cx| i.set_text("", cx));
                    cx.notify();
                }
            }
            TextInputEvent::Cancel => close_dialog(cx),
            _ => cx.notify(),
        });
        let list = uris.clone();
        let load = backend::blocking(cx, move |e| e.tags.get_many(list));
        cx.spawn(async move |this, cx| {
            let m = load.await;
            let _ = this.update(cx, |d: &mut TagsDialog, cx| {
                d.current = m;
                cx.notify();
            });
        })
        .detach();
        TagsDialog { uris, current: HashMap::new(), custom, focus: cx.focus_handle(), focused: false, saving: false, _subs: vec![sub] }
    });
    crate::state::open_dialog(cx, view.into());
}

impl TagsDialog {
    /// Finder's colors first, then any other tag the items carry.
    fn all(&self) -> Vec<String> {
        let mut out: Vec<String> = TAG_COLORS.iter().map(|(n, _)| n.to_string()).collect();
        for u in &self.uris {
            for t in self.current.get(u).into_iter().flatten() {
                if !out.contains(t) {
                    out.push(t.clone());
                }
            }
        }
        out
    }

    fn state(&self, tag: &str) -> TagState {
        let n = self.uris.iter().filter(|u| self.current.get(*u).is_some_and(|ts| ts.iter().any(|t| t == tag))).count();
        if n == 0 {
            TagState::Off
        } else if n == self.uris.len() {
            TagState::On
        } else {
            TagState::Mixed
        }
    }

    fn toggle(&mut self, tag: &str) {
        let on = self.state(tag) != TagState::On;
        for u in &self.uris {
            let ts = self.current.entry(u.clone()).or_default();
            if on {
                if !ts.iter().any(|t| t == tag) {
                    ts.push(tag.to_string());
                }
            } else {
                ts.retain(|t| t != tag);
            }
        }
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        self.saving = true;
        let pairs: Vec<(String, Vec<String>)> = self.uris.iter().map(|u| (u.clone(), self.current.get(u).cloned().unwrap_or_default())).collect();
        let job = backend::blocking(cx, move |e| {
            for (u, ts) in pairs {
                e.tags.set(&u, ts)?;
            }
            Ok::<_, cx_core::CxError>(())
        });
        cx.spawn(async move |this, cx| {
            let r = job.await;
            let _ = this.update(cx, |d: &mut TagsDialog, cx| match r {
                Ok(()) => {
                    // A tag page lists by tag: show the change there.
                    let w = ws(cx);
                    let tab = w.read(cx).active_tab(cx);
                    if tab.source(cx).kind == SourceKind::Tag {
                        let id = tab.id;
                        w.update(cx, |w, cx| w.reload(id, cx));
                    }
                    close_dialog(cx);
                }
                Err(e) => {
                    d.saving = false;
                    toast_error(cx, error_text(&e));
                }
            });
        })
        .detach();
    }
}

impl Render for TagsDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.focused {
            self.focused = true;
            window.focus(&self.focus, cx);
        }
        let t = *Theme::get(cx);
        let tags = div().flex().flex_wrap().gap(px(6.)).mb(px(12.)).children(self.all().into_iter().map(|tag| {
            let s = self.state(&tag);
            let color = TAG_COLORS.iter().find(|(n, _)| *n == tag).map(|(_, c)| hex(c)).unwrap_or(t.text3);
            let name = tag.clone();
            div()
                .id(SharedString::from(format!("tag-{tag}")))
                .flex()
                .items_center()
                .gap(px(6.))
                .h(px(28.))
                .pl(px(10.))
                .pr(px(12.))
                .rounded(px(14.))
                .bg(t.layer2)
                .when(s == TagState::On, |d| d.border_2().border_color(t.accent))
                .when(s != TagState::On, |d| d.border_1().border_color(t.stroke_strong))
                .cursor_pointer()
                .hover(|st| st.bg(t.hover))
                .child(div().size(px(10.)).rounded_full().bg(color))
                .child(tag)
                .when(s == TagState::Mixed, |d| d.child(div().text_color(t.text3).child("–")))
                .on_click(cx.listener(move |d, _, _, cx| {
                    d.toggle(&name);
                    cx.notify();
                }))
        }));
        let body = div().flex().flex_col().child(tags).child(field(&self.custom, window, cx));
        let footer = div()
            .flex()
            .gap(px(8.))
            .child(button("cancel", "Cancel", ButtonKind::Secondary, cx).on_click(|_, _, cx| close_dialog(cx)))
            .child(button("save", "Save", ButtonKind::Primary, cx).on_click(cx.listener(|d, _, _, cx| d.save(cx))))
            .into_any_element();
        let title: SharedString = if self.uris.len() == 1 { "Tags".into() } else { format!("Tags for {} items", self.uris.len()).into() };
        modal_frame(title, 440., &self.focus, body, Some(footer), cx).on_action(cx.listener(|d, _: &ModalConfirm, _, cx| d.save(cx)))
    }
}
