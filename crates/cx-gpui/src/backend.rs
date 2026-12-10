//! The bridge between GPUI's foreground thread and the engine's tokio
//! runtime. The engine (`cx-engine`) is the same backend the terminal UI
//! runs; here it lives on a multi-threaded tokio runtime of its own and the
//! UI talks to it through futures and channels, with no IPC in between.

use cx_engine::{Engine, EngineConfig, EngineEvent};
use futures::channel::{mpsc, oneshot};
use gpui::{App, Global};
use std::future::Future;
use std::sync::Arc;

pub struct Backend {
    pub engine: Arc<Engine>,
    pub rt: tokio::runtime::Handle,
    /// Kept alive for the app's lifetime.
    _runtime: Arc<tokio::runtime::Runtime>,
}

impl Global for Backend {}

impl Backend {
    /// Start the runtime and the engine. Returns the backend and the
    /// receiving end of the engine's event stream.
    pub fn start() -> anyhow::Result<(Backend, mpsc::UnboundedReceiver<EngineEvent>)> {
        let runtime = Arc::new(
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .thread_name("cx-engine")
                .build()?,
        );
        let config = match std::env::var_os("CX_ISOLATED") {
            Some(root) => EngineConfig::isolated(root),
            None => {
                let mut c = EngineConfig::standard().map_err(|e| anyhow::anyhow!("{e}"))?;
                // The Tauri app persists its own unfinished jobs; keep ours apart.
                c.transfers_dir = c.data_dir.join("transfers-gpui");
                c
            }
        };
        let engine = {
            let _guard = runtime.enter();
            Engine::new(config).map_err(|e| anyhow::anyhow!("{e}"))?
        };
        let (tx, rx) = mpsc::unbounded();
        engine.events.set(Arc::new(move |e| {
            let _ = tx.unbounded_send(e);
        }));
        {
            let _guard = runtime.enter();
            engine.start_background();
        }
        Ok((
            Backend {
                engine,
                rt: runtime.handle().clone(),
                _runtime: runtime,
            },
            rx,
        ))
    }

}

/// The engine, from any context.
pub fn engine(cx: &App) -> Arc<Engine> {
    cx.global::<Backend>().engine.clone()
}

/// Run a future on the engine's runtime and await its result from the UI
/// (a GPUI foreground task). If the UI side stops waiting, the work keeps
/// going to completion on the runtime; use a cancellation token for work
/// that should stop.
pub fn run<T, F, Fut>(cx: &App, f: F) -> impl Future<Output = T> + 'static
where
    T: Send + 'static,
    F: FnOnce(Arc<Engine>) -> Fut,
    Fut: Future<Output = T> + Send + 'static,
{
    let b = cx.global::<Backend>();
    let fut = f(b.engine.clone());
    let (tx, rx) = oneshot::channel();
    b.rt.spawn(async move {
        let _ = tx.send(fut.await);
    });
    async move { rx.await.expect("engine task dropped") }
}

/// Run a blocking closure on the runtime's blocking pool.
pub fn blocking<T, F>(cx: &App, f: F) -> impl Future<Output = T> + 'static
where
    T: Send + 'static,
    F: FnOnce(Arc<Engine>) -> T + Send + 'static,
{
    let b = cx.global::<Backend>();
    let engine = b.engine.clone();
    let (tx, rx) = oneshot::channel();
    b.rt.spawn_blocking(move || {
        let _ = tx.send(f(engine));
    });
    async move { rx.await.expect("engine task dropped") }
}

/// Spawn a future on the runtime without waiting for it.
pub fn spawn<F, Fut>(cx: &App, f: F)
where
    F: FnOnce(Arc<Engine>) -> Fut,
    Fut: Future<Output = ()> + Send + 'static,
{
    let b = cx.global::<Backend>();
    b.rt.spawn(f(b.engine.clone()));
}

/// Human text for an engine error, as the Svelte UI's `errorText` gave.
pub fn error_text(e: &cx_core::CxError) -> String {
    use cx_core::CxError::*;
    match e {
        NotFound(p) => format!("Not found: {p}"),
        PermissionDenied(p) => format!("No permission to access {p}"),
        AlreadyExists(p) => format!("Already exists: {p}"),
        InvalidLocation(p) => format!("Not a valid location: {p}"),
        InvalidName(p) => format!("Not a valid name: {p}"),
        Unsupported(p) => format!("Not supported here: {p}"),
        AuthRequired { uri, .. } => format!("Sign-in required for {uri}"),
        HostKeyUnknown { host, .. } => format!("Unknown host key for {host}"),
        Connection(m) => format!("Couldn't connect: {m}"),
        Cancelled => "Cancelled".into(),
        Io(m) => m.clone(),
    }
}
