//! "Compare files": a side-by-side line diff of two text files read through
//! the engine's text preview. A port of DiffDialog.svelte and diff.ts
//! (Myers' O(ND) diff).

use crate::backend::{self, error_text};
use crate::format::uri_name;
use crate::state::{self, close_dialog};
use crate::theme::{hex, with_alpha, Theme};
use crate::ui::modal::{modal_frame, ModalConfirm};
use crate::ui::{button, ButtonKind};
use gpui::{div, prelude::*, px, uniform_list, App, Context, FocusHandle, SharedString, UniformListScrollHandle, Window};
use std::rc::Rc;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Same,
    Add,
    Del,
}

#[derive(Clone, Debug)]
pub struct DiffLine {
    pub kind: Kind,
    /// Line index in the left file.
    pub a: Option<usize>,
    /// Line index in the right file.
    pub b: Option<usize>,
    pub text: String,
}

/// Give up on a minimal diff past this many edits (pathological inputs).
const MAX_D: usize = 4000;

/// Myers' diff of two line lists, as an edit script in file order.
pub fn diff_lines(a: &[&str], b: &[&str]) -> Vec<DiffLine> {
    let (n, m) = (a.len() as isize, b.len() as isize);
    let max = (n + m) as usize;
    let off = max as isize + 1;
    let mut v = vec![0isize; 2 * max + 3];
    // trace[d] holds v[-d..=d] (as it was before step d).
    let mut trace: Vec<Vec<isize>> = Vec::new();
    let mut found = false;
    'outer: for d in 0..=max as isize {
        let lo = (off - d).max(0) as usize;
        let hi = ((off + d) as usize).min(v.len() - 1);
        trace.push(v[lo..=hi].to_vec());
        let mut k = -d;
        while k <= d {
            let idx = (off + k) as usize;
            let mut x = if k == -d || (k != d && v[idx - 1] < v[idx + 1]) { v[idx + 1] } else { v[idx - 1] + 1 };
            let mut y = x - k;
            while x < n && y < m && a[x as usize] == b[y as usize] {
                x += 1;
                y += 1;
            }
            v[idx] = x;
            if x >= n && y >= m {
                found = true;
                break 'outer;
            }
            k += 2;
        }
        if d as usize > MAX_D {
            break;
        }
    }
    if !found {
        // Too different to diff line by line in reasonable time: all out, all in.
        let mut out: Vec<DiffLine> = a.iter().enumerate().map(|(i, t)| DiffLine { kind: Kind::Del, a: Some(i), b: None, text: t.to_string() }).collect();
        out.extend(b.iter().enumerate().map(|(i, t)| DiffLine { kind: Kind::Add, a: None, b: Some(i), text: t.to_string() }));
        return out;
    }
    let get = |vv: &Vec<isize>, d: isize, k: isize| -> isize {
        // vv covers v[off-d ..= off+d] (clamped at 0).
        let lo = (off - d).max(0);
        vv[(off + k - lo) as usize]
    };
    let mut out = Vec::new();
    let (mut x, mut y) = (n, m);
    let mut d = trace.len() as isize - 1;
    while d >= 0 && (x > 0 || y > 0) {
        let vv = &trace[d as usize];
        let k = x - y;
        let prev_k = if k == -d || (k != d && get(vv, d, k - 1) < get(vv, d, k + 1)) { k + 1 } else { k - 1 };
        let prev_x = if d == 0 { 0 } else { get(vv, d, prev_k) };
        let prev_y = prev_x - prev_k;
        while x > prev_x && y > prev_y {
            x -= 1;
            y -= 1;
            out.push(DiffLine { kind: Kind::Same, a: Some(x as usize), b: Some(y as usize), text: a[x as usize].to_string() });
        }
        if d > 0 {
            if x == prev_x {
                y -= 1;
                out.push(DiffLine { kind: Kind::Add, a: None, b: Some(y as usize), text: b[y as usize].to_string() });
            } else {
                x -= 1;
                out.push(DiffLine { kind: Kind::Del, a: Some(x as usize), b: None, text: a[x as usize].to_string() });
            }
        }
        d -= 1;
    }
    while x > 0 && y > 0 {
        x -= 1;
        y -= 1;
        out.push(DiffLine { kind: Kind::Same, a: Some(x as usize), b: Some(y as usize), text: a[x as usize].to_string() });
    }
    out.reverse();
    out
}

pub struct DiffDialog {
    left: String,
    right: String,
    lines: Option<Rc<Vec<DiffLine>>>,
    error: Option<String>,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
    focused: bool,
}

impl Render for DiffDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.focused {
            self.focused = true;
            window.focus(&self.focus, cx);
        }
        let t = *Theme::get(cx);
        let heads = div()
            .flex()
            .mb(px(6.))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .child(div().flex_1().min_w_0().truncate().child(uri_name(&self.left)))
            .child(div().flex_1().min_w_0().truncate().child(uri_name(&self.right)));
        let mut body = div().flex().flex_col().child(heads);
        if let Some(e) = &self.error {
            body = body.child(div().text_color(t.danger).child(e.clone()));
        } else if let Some(lines) = &self.lines {
            let add = lines.iter().filter(|l| l.kind == Kind::Add).count();
            let del = lines.iter().filter(|l| l.kind == Kind::Del).count();
            body = body.child(div().mb(px(8.)).text_color(t.text3).child(format!(
                "{del} removed · {add} added{}",
                if add + del == 0 { " — the files are identical" } else { "" }
            )));
            let rows = lines.clone();
            let del_bg = with_alpha(hex("#ff3b30"), 0.16);
            let add_bg = with_alpha(hex("#34c759"), 0.18);
            let list = uniform_list("diff-lines", rows.len(), move |range: std::ops::Range<usize>, _, cx: &mut App| {
                let t = *Theme::get(cx);
                let no = |n: Option<usize>| {
                    div()
                        .w(px(44.))
                        .flex_none()
                        .h_full()
                        .px(px(8.))
                        .flex()
                        .justify_end()
                        .text_color(t.text3)
                        .bg(t.hover)
                        .child(n.map(|n| (n + 1).to_string()).unwrap_or_default())
                };
                let txt = |s: Option<&str>, bg: Option<gpui::Hsla>| {
                    div()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .px(px(8.))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .when_some(bg, |d, bg| d.bg(bg))
                        .child(SharedString::from(s.map(|s| s.replace('\t', "    ")).unwrap_or_default()))
                };
                range
                    .map(|i| {
                        let l = &rows[i];
                        div()
                            .flex()
                            .w_full()
                            .h(px(19.))
                            .child(no(l.a))
                            .child(txt((l.kind != Kind::Add).then_some(l.text.as_str()), (l.kind == Kind::Del).then_some(del_bg)))
                            .child(no(l.b))
                            .child(txt((l.kind != Kind::Del).then_some(l.text.as_str()), (l.kind == Kind::Add).then_some(add_bg)))
                            .into_any_element()
                    })
                    .collect()
            })
            .track_scroll(&self.scroll)
            .size_full();
            body = body.child(
                div()
                    .h(px(520.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(t.stroke)
                    .overflow_hidden()
                    .font_family(crate::theme::mono_font())
                    .text_size(px(12.))
                    .child(list),
            );
        } else {
            body = body.child(div().text_color(t.text3).child("Comparing…"));
        }
        let footer = button("close", "Close", ButtonKind::Primary, cx).on_click(|_, _, cx| close_dialog(cx)).into_any_element();
        modal_frame("Compare files", 980., &self.focus, body, Some(footer), cx).on_action(|_: &ModalConfirm, _, cx| close_dialog(cx))
    }
}

/// Compare two text files line by line.
pub fn show(a: String, b: String, _: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| {
        let (l, r) = (a.clone(), b.clone());
        let fut = backend::run(cx, move |e| async move {
            let x = e.preview_text(&l, 4 << 20).await?;
            let y = e.preview_text(&r, 4 << 20).await?;
            Ok::<_, cx_core::CxError>((x.text, y.text))
        });
        cx.spawn(async move |this, cx| {
            let res = fut.await;
            // Diff off the UI thread: big files take a moment.
            let diffed = cx
                .background_executor()
                .spawn(async move {
                    res.map(|(x, y)| {
                        let xa: Vec<&str> = x.split('\n').collect();
                        let ya: Vec<&str> = y.split('\n').collect();
                        diff_lines(&xa, &ya)
                    })
                })
                .await;
            let _ = this.update(cx, |d: &mut DiffDialog, cx| {
                match diffed {
                    Ok(lines) => d.lines = Some(Rc::new(lines)),
                    Err(e) => d.error = Some(format!("{} — only text files can be compared line by line.", error_text(&e))),
                }
                cx.notify();
            });
        })
        .detach();
        DiffDialog { left: a, right: b, lines: None, error: None, scroll: UniformListScrollHandle::new(), focus: cx.focus_handle(), focused: false }
    });
    state::open_dialog(cx, view.into());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn script(a: &str, b: &str) -> String {
        let xa: Vec<&str> = a.split('\n').collect();
        let ya: Vec<&str> = b.split('\n').collect();
        diff_lines(&xa, &ya)
            .iter()
            .map(|l| format!("{}{}", match l.kind { Kind::Same => ' ', Kind::Add => '+', Kind::Del => '-' }, l.text))
            .collect::<Vec<_>>()
            .join("|")
    }

    #[test]
    fn diffs() {
        assert_eq!(script("a\nb\nc", "a\nb\nc"), " a| b| c");
        assert_eq!(script("a\nb\nc", "a\nc"), " a|-b| c");
        assert_eq!(script("a\nc", "a\nb\nc"), " a|+b| c");
        assert_eq!(script("", "x"), "-|+x");
        let s = script("one\ntwo\nthree\nfour", "zero\none\nthree\nfour\nfive");
        assert_eq!(s.matches('+').count(), 2);
        assert_eq!(s.matches('-').count(), 1);
        assert!(s.contains(" one") && s.contains(" three") && s.contains(" four"));
    }
}
