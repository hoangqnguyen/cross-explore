//! Folder sizes, computed on request ("Calculate folder sizes") and shown
//! in the Size column while they count up.

use crate::backend;
use cx_engine::SizeProgress;
use futures::channel::mpsc;
use futures::StreamExt;
use gpui::{App, AppContext, Context, Entity, Global, Task};
use std::collections::HashMap;

#[derive(Default)]
pub struct Sizes {
    pub map: HashMap<String, SizeProgress>,
    tasks: HashMap<String, Task<()>>,
}

#[derive(Clone)]
pub struct GlobalSizes(pub Entity<Sizes>);
impl Global for GlobalSizes {}

impl Sizes {
    pub fn init(cx: &mut App) {
        let e = cx.new(|_| Sizes::default());
        cx.set_global(GlobalSizes(e));
    }

    pub fn entity(cx: &App) -> Entity<Sizes> {
        cx.global::<GlobalSizes>().0.clone()
    }

    pub fn get(uri: &str, cx: &App) -> Option<SizeProgress> {
        Sizes::entity(cx).read(cx).map.get(uri).copied()
    }

    fn start(&mut self, uri: String, cx: &mut Context<Self>) {
        if self.tasks.contains_key(&uri) && !self.map.get(&uri).is_some_and(|p| p.done) {
            return;
        }
        let (tx, mut rx) = mpsc::unbounded::<SizeProgress>();
        let u = uri.clone();
        let fut = backend::run(cx, move |e| async move { e.dir_size(&u, move |p| tx.unbounded_send(p).is_ok()).await });
        self.map.insert(uri.clone(), SizeProgress::default());
        let key = uri.clone();
        self.tasks.insert(
            uri,
            cx.spawn(async move |this, cx| {
                while let Some(p) = rx.next().await {
                    let _ = this.update(cx, |s, cx| {
                        s.map.insert(key.clone(), p);
                        cx.notify();
                    });
                }
                let r = fut.await;
                let _ = this.update(cx, |s, cx| {
                    match r {
                        Ok(bytes) => {
                            let e = s.map.entry(key.clone()).or_default();
                            e.bytes = bytes;
                            e.done = true;
                        }
                        Err(_) => {
                            s.map.remove(&key);
                        }
                    }
                    cx.notify();
                });
            }),
        );
        cx.notify();
    }
}

pub fn compute(uri: String, cx: &mut App) {
    let s = Sizes::entity(cx);
    s.update(cx, |s, cx| s.start(uri, cx));
}
