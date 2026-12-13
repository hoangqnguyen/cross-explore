//! The status bar: item and selection counts, clipboard, path bar, keymap
//! badge, free space.

use crate::backend;
use crate::format::{format_size, group_thousands, plural};
use crate::settings::{Keymap, Settings};
use crate::theme::Theme;
use crate::ui::tooltip;
use crate::workspace::ws;
use gpui::{div, prelude::*, px, Context, Subscription, Task, Window};

pub const HEIGHT: f32 = 26.;

pub struct StatusBar {
    space_for: String,
    space: Option<(u64, u64)>,
    task: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

impl StatusBar {
    pub fn new(cx: &mut Context<Self>) -> StatusBar {
        // Drawn cached by the root: redraw on whatever it shows.
        let subs = vec![cx.observe(&ws(cx), |_, _, cx| cx.notify()), cx.observe(&Settings::entity(cx), |_, _, cx| cx.notify())];
        StatusBar { space_for: String::new(), space: None, task: None, _subs: subs }
    }
}

impl Render for StatusBar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *Theme::get(cx);
        let s = Settings::get(cx).clone();
        let w = ws(cx).read(cx);
        let tab = w.active_tab(cx);
        let src = tab.source(cx);
        let dir = tab.dir_uri(cx);
        let rows = tab.visible(cx);
        let count = rows.len();
        let sel = tab.selected_entries(cx);
        let sel_bytes: u64 = sel.iter().filter(|e| !e.entry.is_dir).map(|e| e.entry.size).sum();
        let filtered = (!tab.filter.is_empty()).then(|| src.items.len());
        let searching = src.kind == crate::folder::SourceKind::Search && src.refreshing;
        let timing = src.timing.map(|tm| {
            let mut s = format!("First rows on screen in {:.0} ms", tm.first_rows_ms);
            if tm.total_ms > 0. {
                s += &format!(" · {} items listed in {:.0} ms", group_thousands(tm.count as u64), tm.total_ms);
            }
            s
        });
        let clip = (!w.clipboard.is_empty()).then(|| (w.clipboard.len(), w.clipboard_cut));
        let remote = src.info.as_ref().filter(|i| !i.local).map(|i| i.scheme.to_uppercase());
        let crumbs = src.info.as_ref().map(|i| i.crumbs.clone()).unwrap_or_default();
        let default_keymap = if cfg!(target_os = "macos") { Keymap::Finder } else { Keymap::Explorer };
        let is_folder = src.kind == crate::folder::SourceKind::Folder;

        // Free space of the folder shown (refetched when the folder changes).
        if dir != self.space_for {
            self.space_for = dir.clone();
            self.space = None;
            if is_folder {
                let fut = backend::run(cx, move |e| async move { e.free_space(&dir).await });
                self.task = Some(cx.spawn(async move |this, cx| {
                    if let Ok(Some(sp)) = fut.await {
                        let _ = this.update(cx, |this, cx| {
                            this.space = Some((sp.free, sp.total));
                            cx.notify()
                        });
                    }
                }));
            }
        }
        let sep = || div().w(px(1.)).h(px(12.)).bg(t.stroke_strong);
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(10.))
            .w_full()
            .h(px(HEIGHT))
            .px(px(12.))
            .bg(t.layer)
            .border_t_1()
            .border_color(t.stroke)
            .text_size(px(11.5))
            .text_color(t.text2)
            .child(
                div()
                    .id("count")
                    .when_some(timing, |d, tm| d.tooltip(tooltip(tm)))
                    .child(format!("{} {}", group_thousands(count as u64), if count == 1 { "item" } else { "items" })),
            )
            .when_some(filtered, |d, n| d.child(div().text_color(t.text3).child(format!("filtered from {}", group_thousands(n as u64)))))
            .when(searching, |d| d.child(div().text_color(t.text3).child("searching…")))
            .when(!sel.is_empty(), |d| {
                d.child(sep()).child(format!(
                    "{} selected{}",
                    group_thousands(sel.len() as u64),
                    if sel_bytes > 0 { format!(" · {}", format_size(sel_bytes)) } else { String::new() }
                ))
            })
            .when_some(clip, |d, (n, cut)| {
                d.child(sep()).child(div().text_color(t.text3).child(format!(
                    "{} {} — paste to {}",
                    plural(n, "item", "items"),
                    if cut { "cut" } else { "copied" },
                    if cut { "move" } else { "copy" }
                )))
            })
            .child(div().flex_1())
            .when(s.path_bar && crumbs.len() > 1, |d| {
                d.child(div().flex().items_center().gap(px(4.)).overflow_hidden().children(crumbs.iter().enumerate().map(|(i, c)| {
                    let uri = c.uri.clone();
                    div()
                        .id(("pb", i))
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .when(i > 0, |d| d.child("›"))
                        .child(div().px(px(3.)).rounded(px(3.)).hover(|s| s.bg(t.hover)).cursor_pointer().child(c.label.clone()))
                        .on_click(move |_, _, cx| {
                            let u = uri.clone();
                            ws(cx).update(cx, |w, cx| w.navigate_active(&u, cx))
                        })
                })))
                .child(div().flex_1())
            })
            .when(s.keymap != default_keymap, |d| {
                d.child(div().px(px(6.)).py(px(1.)).rounded(px(4.)).border_1().border_color(t.stroke_strong).text_size(px(11.)).child(format!("{} keys", s.keymap.label())))
            })
            .when_some(remote, |d, r| d.child(div().text_color(t.text3).child(r)))
            .when_some(self.space, |d, (free, _)| d.child(div().text_color(t.text3).child(format!("{} free", format_size(free)))))
    }
}
