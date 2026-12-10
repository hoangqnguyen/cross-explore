//! The side-by-side "which one do you keep?" card for copy/move conflicts
//! (ConflictDialog.svelte). It opens by itself, once per conflict, when a
//! job stops to ask; `sync` is called whenever the transfer jobs change.

use crate::file_icon::{file_icon, icon_image};
use crate::format::{category_of, format_date, format_date_full, format_size, now_ms, uri_name, uri_parent, uri_to_path, Category};
use crate::state::{self, AppState};
use crate::theme::Theme;
use crate::ui::modal::ModalCancel;
use crate::ui::{button, checkbox, tooltip, ButtonKind};
use cx_core::Entry;
use cx_engine::JobConflict;
use cx_transfer::Resolution;
use gpui::{div, img, prelude::*, px, AnyElement, AnyView, App, Context, FocusHandle, FontWeight, Global, ImageSource, ObjectFit, SharedString, Window};
use std::collections::HashSet;
use std::path::PathBuf;

/// Which conflicts were already put in front of the user, and the dialog
/// that is up (job id, conflict id, view).
#[derive(Default)]
struct Watch {
    shown: HashSet<(u64, u64)>,
    open: Option<(u64, u64, AnyView)>,
}

impl Global for Watch {}

/// Open the dialog for the first conflict not asked about yet, and close the
/// one that is up when its conflict went away (resolved, or the job stopped).
pub fn sync(cx: &mut App) {
    let pending: Vec<(u64, JobConflict)> = AppState::get(cx)
        .transfers
        .read(cx)
        .conflicts()
        .filter_map(|j| j.conflict.clone().map(|c| (j.id, c)))
        .collect();
    if let Some((job, cid, view)) = cx.default_global::<Watch>().open.clone() {
        if !is_up(&view, cx) {
            // Dismissed some other way: don't ask again for this one.
            cx.global_mut::<Watch>().open = None;
        } else if pending.iter().any(|(j, c)| *j == job && c.id == cid) {
            return;
        } else {
            dismiss(cx);
        }
    }
    let next = pending.into_iter().find(|(j, c)| !cx.global::<Watch>().shown.contains(&(*j, c.id)));
    if let Some((job, conflict)) = next {
        show(job, conflict, cx);
    }
}

/// Bring the dialog back for a job that is still waiting (from the flyout).
pub fn reopen(job_id: u64, cx: &mut App) {
    if let Some((_, _, view)) = cx.default_global::<Watch>().open.clone() {
        if is_up(&view, cx) {
            // One conflict dialog at a time; the next one opens after it.
            return;
        }
        cx.global_mut::<Watch>().open = None;
    }
    let conflict = AppState::get(cx).transfers.read(cx).conflicts().find(|j| j.id == job_id).and_then(|j| j.conflict.clone());
    if let Some(c) = conflict {
        show(job_id, c, cx);
    }
}

fn show(job: u64, conflict: JobConflict, cx: &mut App) {
    let cid = conflict.id;
    let view = cx.new(|cx| ConflictDialog { job, conflict, all: false, focus: cx.focus_handle(), focused: false });
    let any: AnyView = view.into();
    let w = cx.global_mut::<Watch>();
    w.shown.insert((job, cid));
    w.open = Some((job, cid, any.clone()));
    state::open_dialog(cx, any);
}

/// Is this dialog showing or waiting in the dialog queue?
fn is_up(view: &AnyView, cx: &App) -> bool {
    let ui = state::ui(cx);
    let id = view.entity_id();
    ui.dialog.as_ref().is_some_and(|d| d.entity_id() == id) || ui.dialog_queue.iter().any(|d| d.entity_id() == id)
}

/// Take our dialog down (only ours, even when another dialog is in front).
fn dismiss(cx: &mut App) {
    let Some((_, _, view)) = cx.default_global::<Watch>().open.take() else { return };
    let id = view.entity_id();
    if state::ui(cx).dialog.as_ref().is_some_and(|d| d.entity_id() == id) {
        state::close_dialog(cx);
    } else {
        state::update_ui(cx, |u| u.dialog_queue.retain(|d| d.entity_id() != id));
    }
}

pub struct ConflictDialog {
    job: u64,
    conflict: JobConflict,
    all: bool,
    focus: FocusHandle,
    focused: bool,
}

impl ConflictDialog {
    fn pick(&mut self, r: Resolution, cx: &mut Context<Self>) {
        let (job, cid, all) = (self.job, self.conflict.id, self.all);
        AppState::get(cx).transfers.read(cx).resolve(job, cid, r, all, cx);
        dismiss(cx);
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        AppState::get(cx).transfers.read(cx).cancel(self.job, cx);
        dismiss(cx);
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Side {
    Source,
    Dest,
}

impl Render for ConflictDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.focused {
            self.focused = true;
            window.focus(&self.focus, cx);
        }
        let t = *Theme::get(cx);
        let c = &self.conflict;
        let (sm, dm) = (c.source.modified.unwrap_or(0), c.dest.modified.unwrap_or(0));
        let newer = if sm > dm {
            Some(Side::Source)
        } else if dm > sm {
            Some(Side::Dest)
        } else {
            None
        };
        let bigger = if c.source.size > c.dest.size {
            Some(Side::Source)
        } else if c.dest.size > c.source.size {
            Some(Side::Dest)
        } else {
            None
        };
        // Same size and the same modified time (to the second): almost surely the same file.
        let same = !c.dest.is_dir && c.source.size == c.dest.size && sm.div_euclid(1000) == dm.div_euclid(1000);
        let sub = if c.dest.is_dir {
            "Folders are merged: files inside are compared one by one."
        } else if same {
            "Both have the same size and date, so they're most likely the same file."
        } else {
            "Choose which file to keep."
        };
        let folder_of = |uri: &str| {
            let n = uri_name(&uri_parent(uri));
            if n.is_empty() {
                uri.to_string()
            } else {
                n
            }
        };
        let now = now_ms();
        let cards = [
            (Side::Source, c.source.clone(), c.source_uri.clone(), "Keep the new one", format!("from {}", folder_of(&c.source_uri)), Resolution::Replace),
            (Side::Dest, c.dest.clone(), c.dest_uri.clone(), "Keep the existing one", format!("in {}", folder_of(&c.dest_uri)), Resolution::Skip),
        ];
        let badge = |text: &'static str| {
            div()
                .px(px(6.))
                .py(px(1.))
                .rounded_full()
                .text_size(px(10.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.accent)
                .bg(t.accent_soft)
                .child(text)
        };
        let card_els: Vec<AnyElement> = cards
            .into_iter()
            .map(|(side, e, uri, label, where_, r)| {
                let id = if side == Side::Source { "conflict-source" } else { "conflict-dest" };
                div()
                    .id(id)
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(6.))
                    .p(px(14.))
                    .rounded(px(10.))
                    .bg(t.layer2)
                    .border_1()
                    .border_color(t.stroke_strong)
                    .cursor_pointer()
                    .hover(|s| s.border_color(t.accent))
                    .on_click(cx.listener(move |d, _, _, cx| d.pick(r, cx)))
                    .child(div().mb(px(4.)).font_weight(FontWeight::SEMIBOLD).child(label))
                    .child(thumb(&e, &uri, 72., cx))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .text_size(px(12.))
                            .text_color(t.text2)
                            .child(if e.is_dir { "Folder".to_string() } else { format_size(e.size) })
                            .when(bigger == Some(side), |d| d.child(badge("Larger"))),
                    )
                    .child(
                        div()
                            .id(if side == Side::Source { "conflict-source-date" } else { "conflict-dest-date" })
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .text_size(px(12.))
                            .text_color(t.text2)
                            .tooltip(tooltip(format_date_full(e.modified)))
                            .child(format_date(e.modified, now, false))
                            .when(newer == Some(side), |d| d.child(badge("Newer"))),
                    )
                    .child(
                        div()
                            .id(if side == Side::Source { "conflict-source-where" } else { "conflict-dest-where" })
                            .max_w_full()
                            .text_size(px(12.))
                            .text_color(t.text3)
                            .truncate()
                            .tooltip(tooltip(uri.clone()))
                            .child(where_),
                    )
                    .into_any_element()
            })
            .collect();

        let all = self.all;
        let title: SharedString = format!("“{}” already exists", c.dest.name).into();
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui::hsla(0., 0., 0., 0.25))
            .occlude()
            .key_context("Modal")
            .track_focus(&self.focus)
            .on_action(cx.listener(|d, _: &ModalCancel, _, cx| d.stop(cx)))
            .child(
                div()
                    .id("conflict-dialog")
                    .occlude()
                    .flex()
                    .flex_col()
                    .w(px(560.))
                    .max_w(gpui::relative(0.92))
                    .p(px(22.))
                    .rounded(px(12.))
                    .bg(t.flyout)
                    .border_1()
                    .border_color(t.stroke_strong)
                    .shadow_2xl()
                    .text_size(px(13.))
                    .text_color(t.text)
                    .child(div().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).child(title))
                    .child(div().mt(px(4.)).mb(px(16.)).text_color(t.text2).child(sub))
                    .child(div().flex().gap(px(12.)).children(card_els))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .mt(px(16.))
                            .child(
                                checkbox("conflict-all", all, "Do this for all conflicts", cx, cx.listener(|d, _, _, cx| {
                                    d.all = !d.all;
                                    cx.notify();
                                }))
                                .text_size(px(12.))
                                .text_color(t.text2),
                            )
                            .child(div().flex_1())
                            .child(small_button("conflict-newer", "Keep newer", t.text, cx).on_click(cx.listener(|d, _, _, cx| d.pick(Resolution::ReplaceIfNewer, cx))))
                            .child(small_button("conflict-both", "Keep both", t.text, cx).on_click(cx.listener(|d, _, _, cx| d.pick(Resolution::KeepBoth, cx))))
                            .child(small_button("conflict-stop", "Stop", t.danger, cx).on_click(cx.listener(|d, _, _, cx| d.stop(cx)))),
                    ),
            )
    }
}

fn small_button(id: &'static str, label: &'static str, color: gpui::Hsla, cx: &App) -> gpui::Stateful<gpui::Div> {
    let t = *Theme::get(cx);
    button(id, label, ButtonKind::Secondary, cx).h(px(30.)).min_w(px(0.)).px(px(12.)).text_color(color).hover(move |s| s.bg(t.hover))
}

/// A picture of the file: the image itself for local pictures, else its icon.
fn thumb(e: &Entry, uri: &str, size: f32, cx: &App) -> AnyElement {
    let local_image = !e.is_dir && uri.starts_with("file://") && category_of(&e.name, false) == Category::Image && e.size < 64 * 1024 * 1024;
    if local_image {
        let fallback = icon_image(&e.name, false, e.executable, size, Theme::get(cx));
        return div()
            .size(px(size))
            .flex()
            .items_center()
            .justify_center()
            .child(
                img(ImageSource::from(PathBuf::from(uri_to_path(uri))))
                    .size(px(size))
                    .object_fit(ObjectFit::Contain)
                    .rounded(px(4.))
                    .with_fallback(move || img(ImageSource::Image(fallback.clone())).size(px(size)).into_any_element()),
            )
            .into_any_element();
    }
    file_icon(&e.name, e.is_dir, e.executable, size, cx)
}
