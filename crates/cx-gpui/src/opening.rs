//! Opening files in their apps. Remote files are downloaded to the cache
//! first; the status bar shows those downloads while they take a while.

use crate::backend::{self, error_text};
use crate::format::uri_name;
use crate::state::toast_error;
use gpui::{App, AppContext, Context, Entity, Global};
use std::time::Duration;

#[derive(Clone)]
pub struct Opening {
    pub id: u64,
    pub name: String,
}

#[derive(Default)]
pub struct Openings {
    pub list: Vec<Opening>,
    next: u64,
}

#[derive(Clone)]
pub struct GlobalOpenings(pub Entity<Openings>);
impl Global for GlobalOpenings {}

impl Openings {
    pub fn init(cx: &mut App) {
        let e = cx.new(|_| Openings::default());
        cx.set_global(GlobalOpenings(e));
    }

    pub fn entity(cx: &App) -> Entity<Openings> {
        cx.global::<GlobalOpenings>().0.clone()
    }

    fn open(&mut self, uri: String, with_app: Option<String>, cx: &mut Context<Self>) {
        self.next += 1;
        let id = self.next;
        let name = uri_name(&uri);
        let is_local = uri.starts_with("file:");
        let fut = backend::run(cx, move |e| async move {
            let path = e.local_copy(&uri).await?;
            match with_app {
                Some(app) => cx_engine::system::open_with(&app, &path),
                None => cx_engine::system::open_path(&path),
            }
        });
        cx.spawn(async move |this, cx| {
            // Quick opens (small files, already downloaded) show nothing at all.
            if !is_local {
                let shown = this.clone();
                cx.background_executor().timer(Duration::from_millis(300)).await;
                let _ = shown.update(cx, |o, cx| {
                    o.list.push(Opening { id, name: name.clone() });
                    cx.notify();
                });
            }
            let r = fut.await;
            let _ = this.update(cx, |o, cx| {
                o.list.retain(|x| x.id != id);
                cx.notify();
            });
            if let Err(e) = r {
                if !matches!(e, cx_core::CxError::Cancelled) {
                    cx.update(|cx| toast_error(cx, error_text(&e)));
                }
            }
        })
        .detach();
        cx.notify();
    }
}

/// Open `uri` with its default app.
pub fn open_uri(uri: String, cx: &mut App) {
    let o = Openings::entity(cx);
    o.update(cx, |o, cx| o.open(uri, None, cx));
}

/// Open `uri` with a named app.
pub fn open_with(uri: String, app: String, cx: &mut App) {
    let o = Openings::entity(cx);
    o.update(cx, |o, cx| o.open(uri, Some(app), cx));
}
