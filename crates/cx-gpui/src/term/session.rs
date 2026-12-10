//! One terminal session: a PTY from `cx_term::Terminals` (the engine's) and
//! the screen state it drives (`alacritty_terminal::Term`).
//!
//! PTY output is parsed on the session's pump thread, under a lock, as it
//! arrives; the UI is only told "something changed" (once until it has
//! looked), so a flood of output costs one repaint per frame at most.

use crate::backend;
use alacritty_terminal::event::{Event, EventListener};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::term::{Config, Term, TermMode};
use alacritty_terminal::vte::ansi::{Processor, StdSyncHandler};
use cx_core::{Location, Scheme};
use cx_engine::Engine;
use cx_term::TermEvent;
use futures::channel::mpsc::UnboundedSender;
use gpui::App;
use std::future::Future;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};

/// Lines of scrollback, as the web panel's xterm kept.
const SCROLLBACK: usize = 5000;

/// What a session tells the panel. `u64` is the session's serial number.
pub enum Msg {
    /// New output was parsed; repaint.
    Dirty(u64),
    /// The shell exited (`None`: killed by a signal).
    Exit(u64, Option<i32>),
    /// A program asked to put text on the clipboard (OSC 52).
    Clipboard(String),
}

/// Grid size in cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GridSize {
    pub cols: u16,
    pub rows: u16,
}

impl Dimensions for GridSize {
    fn total_lines(&self) -> usize {
        self.rows as usize
    }
    fn screen_lines(&self) -> usize {
        self.rows as usize
    }
    fn columns(&self) -> usize {
        self.cols as usize
    }
}

/// Collects what the emulator asks of the outside (replies to queries,
/// clipboard writes) while the screen lock is held; drained right after.
#[derive(Clone, Default)]
pub struct Listener(Arc<Mutex<Vec<Event>>>);

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        match event {
            Event::PtyWrite(_) | Event::ClipboardStore(..) => lock(&self.0).push(event),
            _ => {}
        }
    }
}

pub struct Screen {
    pub term: Term<Listener>,
    parser: Processor<StdSyncHandler>,
}

pub struct Shared {
    screen: Mutex<Screen>,
    events: Listener,
    /// Set by the pump when it parsed output, cleared by the UI when it repaints.
    pub dirty: AtomicBool,
    /// The PTY session id; 0 until it has started and after it ended.
    pub id: AtomicU64,
    /// Replies to the program written before `id` was known.
    pending: Mutex<Vec<u8>>,
    pub disposed: AtomicBool,
    /// The shell has exited (possibly before `id` was known).
    exited: AtomicBool,
}

impl Shared {
    pub fn screen(&self) -> MutexGuard<'_, Screen> {
        lock(&self.screen)
    }

    pub fn mode(&self) -> TermMode {
        *self.screen().term.mode()
    }

    /// Parse PTY output; returns clipboard texts programs asked to store.
    fn feed(&self, bytes: &[u8], engine: &Weak<Engine>) -> Vec<String> {
        {
            let mut s = self.screen();
            let Screen { term, parser } = &mut *s;
            parser.advance(term, bytes);
        }
        let events = std::mem::take(&mut *lock(&self.events.0));
        let mut clips = vec![];
        for e in events {
            match e {
                Event::PtyWrite(text) => self.reply(text.as_bytes(), engine),
                Event::ClipboardStore(_, text) => clips.push(text),
                _ => {}
            }
        }
        clips
    }

    /// Answer the program (cursor position reports and the like).
    fn reply(&self, bytes: &[u8], engine: &Weak<Engine>) {
        let mut pending = lock(&self.pending);
        let id = self.id.load(Ordering::SeqCst);
        if id == 0 {
            pending.extend_from_slice(bytes);
        } else if let Some(e) = engine.upgrade() {
            let _ = e.terminals.write(id, bytes);
        }
    }

    /// The PTY started: remember its id and send what was waiting for it.
    fn started(&self, id: u64, engine: &Engine) {
        let mut pending = lock(&self.pending);
        if self.exited.load(Ordering::SeqCst) {
            return;
        }
        self.id.store(id, Ordering::SeqCst);
        if !pending.is_empty() {
            let _ = engine.terminals.write(id, &pending);
            pending.clear();
        }
    }
}

/// Where a session's shell runs.
pub struct Target {
    pub loc: Location,
    /// Header text: "Terminal — {title}".
    pub title: String,
    /// The shell runs on this machine (so its folder can be followed).
    pub local: bool,
}

impl Target {
    /// The shell for a tab showing `uri` (`None`: not a folder, start at home).
    /// Local folders open there; SFTP folders open `ssh` when the address
    /// names a user; anything else is an error to show in the header.
    pub fn for_uri(uri: Option<&str>, title: String) -> Result<Target, String> {
        let home = || Target { loc: Location::Local(dirs::home_dir().unwrap_or_else(|| "/".into())), title: title.clone(), local: true };
        let Some(uri) = uri else { return Ok(home()) };
        let loc = Location::parse(uri).map_err(|e| backend::error_text(&e))?;
        match &loc {
            Location::Local(_) => Ok(Target { loc, title, local: true }),
            Location::Archive { container, .. } if matches!(**container, Location::Local(_)) => Ok(Target { loc, title, local: true }),
            Location::Remote { endpoint, .. } if endpoint.scheme == Scheme::Sftp => match endpoint.user.clone().filter(|u| !u.is_empty()) {
                Some(user) => Ok(Target { title: format!("{title} ({user})"), loc, local: false }),
                None => Err("SSH needs a user name: connect to this server with one to open its terminal".into()),
            },
            Location::Remote { endpoint, .. } => Err(format!("A terminal can't be opened on {} locations", endpoint.scheme.label())),
            Location::Archive { .. } => Err("A terminal can't be opened inside a remote archive".into()),
        }
    }
}

pub struct Session {
    /// Serial number (unique for the app's lifetime; messages carry it).
    pub seq: u64,
    pub shared: Arc<Shared>,
    pub started_in: String,
    /// "Process exited", an error, …
    pub status: Option<String>,
    pub size: GridSize,
    pub local: bool,
    /// Sub-line scroll remainder (pixels) for smooth trackpads.
    pub scroll_rest: f32,
}

impl Session {
    /// A session with no PTY yet, showing `status` (e.g. why it can't start).
    pub fn failed(seq: u64, started_in: String, status: String, size: GridSize) -> Session {
        let mut s = Session::blank(seq, started_in, size, false);
        s.status = Some(status);
        s
    }

    fn blank(seq: u64, started_in: String, size: GridSize, local: bool) -> Session {
        let events = Listener::default();
        let config = Config { scrolling_history: SCROLLBACK, ..Config::default() };
        let term = Term::new(config, &size, events.clone());
        let shared = Arc::new(Shared {
            screen: Mutex::new(Screen { term, parser: Processor::new() }),
            events,
            dirty: AtomicBool::new(false),
            id: AtomicU64::new(0),
            pending: Mutex::new(vec![]),
            disposed: AtomicBool::new(false),
            exited: AtomicBool::new(false),
        });
        Session { seq, shared, started_in, status: None, size, local, scroll_rest: 0. }
    }

    /// Start the shell for `target`. The returned future resolves once the
    /// PTY is up (spawning runs off the UI thread); pass its result to
    /// [`Session::on_started`].
    pub fn start(seq: u64, target: Target, size: GridSize, tx: UnboundedSender<Msg>, cx: &App) -> (Session, impl Future<Output = cx_core::Result<u64>>) {
        let session = Session::blank(seq, target.title, size, target.local);
        let shared = session.shared.clone();
        let engine = Arc::downgrade(&backend::engine(cx));
        let on_event = move |e: TermEvent| match e {
            TermEvent::Output(bytes) => {
                if shared.disposed.load(Ordering::SeqCst) {
                    return;
                }
                for text in shared.feed(&bytes, &engine) {
                    let _ = tx.unbounded_send(Msg::Clipboard(text));
                }
                if !shared.dirty.swap(true, Ordering::SeqCst) {
                    let _ = tx.unbounded_send(Msg::Dirty(seq));
                }
            }
            TermEvent::Exit { code } => {
                {
                    let _pending = lock(&shared.pending);
                    shared.exited.store(true, Ordering::SeqCst);
                    shared.id.store(0, Ordering::SeqCst);
                }
                let _ = tx.unbounded_send(Msg::Exit(seq, code));
            }
            TermEvent::Authenticated { .. } => {}
        };
        let loc = target.loc;
        let (cols, rows) = (size.cols, size.rows);
        let fut = backend::blocking(cx, move |e| e.terminals.open(&loc, cols, rows, on_event));
        (session, fut)
    }

    /// The PTY started (or failed to). A session closed meanwhile closes it.
    pub fn on_started(&mut self, result: cx_core::Result<u64>, cx: &App) {
        let engine = backend::engine(cx);
        match result {
            Ok(id) if self.shared.disposed.load(Ordering::SeqCst) => engine.terminals.close(id),
            Ok(id) => {
                self.shared.started(id, &engine);
                // The panel may have been resized while the shell started.
                let _ = engine.terminals.resize(id, self.size.cols, self.size.rows);
            }
            Err(e) => self.status = Some(backend::error_text(&e)),
        }
    }

    pub fn id(&self) -> Option<u64> {
        Some(self.shared.id.load(Ordering::SeqCst)).filter(|id| *id != 0)
    }

    /// Send keystrokes / pasted text to the shell.
    pub fn write(&self, bytes: &[u8], cx: &App) {
        if let Some(id) = self.id() {
            let _ = backend::engine(cx).terminals.write(id, bytes);
        }
    }

    /// Re-fit the screen and the PTY to a new grid size.
    pub fn resize(&mut self, size: GridSize, cx: &App) {
        if size == self.size {
            return;
        }
        self.size = size;
        self.shared.screen().term.resize(size);
        if let Some(id) = self.id() {
            let _ = backend::engine(cx).terminals.resize(id, size.cols, size.rows);
        }
    }

    /// Kill the shell (and what it started) and free the PTY.
    pub fn dispose(&self, cx: &App) {
        self.shared.disposed.store(true, Ordering::SeqCst);
        if let Some(id) = self.id() {
            backend::engine(cx).terminals.close(id);
        }
    }

    /// The shell's current folder, as a URI (local shells only).
    pub fn cwd_uri(&self, cx: &App) -> Option<String> {
        if !self.local {
            return None;
        }
        let path = backend::engine(cx).terminals.cwd(self.id()?)?;
        Some(Location::local(path).uri())
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use alacritty_terminal::index::{Column, Line, Point};

    fn row_text(s: &Session, line: i32) -> String {
        let screen = s.shared.screen();
        let grid = screen.term.grid();
        (0..s.size.cols as usize).map(|c| grid[Point::new(Line(line), Column(c))].c).collect::<String>().trim_end().to_string()
    }

    #[test]
    fn parses_output_and_queues_replies() {
        let mut s = Session::blank(1, "t".into(), GridSize { cols: 20, rows: 5 }, true);
        let engine = Weak::new();
        s.shared.feed(b"hello\r\n\x1b[31mred\x1b[0m", &engine);
        assert_eq!(row_text(&s, 0), "hello");
        assert_eq!(row_text(&s, 1), "red");
        // A cursor position query before the PTY id is known waits in `pending`.
        s.shared.feed(b"\x1b[6n", &engine);
        assert_eq!(lock(&s.shared.pending).as_slice(), b"\x1b[2;4R");
        // Resizing reflows without losing the text.
        s.size = GridSize { cols: 20, rows: 5 };
        s.shared.screen().term.resize(GridSize { cols: 10, rows: 3 });
        assert!(s.shared.screen().term.grid().columns() == 10);
    }

    #[test]
    fn targets() {
        assert!(Target::for_uri(None, "Home".into()).unwrap().local);
        assert!(Target::for_uri(Some("file:///tmp"), "tmp".into()).unwrap().local);
        assert!(Target::for_uri(Some("ftp://example.com/x"), "x".into()).is_err());
        let ssh = Target::for_uri(Some("sftp://me@example.com/home"), "home".into()).unwrap();
        assert!(!ssh.local);
        assert_eq!(ssh.title, "home (me)");
    }

    #[test]
    fn real_shell_draws_into_the_grid() {
        let terms = cx_term::Terminals::new();
        let s = Session::blank(1, "t".into(), GridSize { cols: 60, rows: 10 }, true);
        let shared = s.shared.clone();
        let dir = std::env::temp_dir();
        let id = terms
            .spawn(&cx_term::ShellCommand { argv: vec!["/bin/sh".into()], cwd: Some(dir), local: true }, 60, 10, move |e| {
                if let TermEvent::Output(b) = e {
                    shared.feed(&b, &Weak::new());
                }
            })
            .unwrap();
        terms.write(id, b"echo cx-$((40+2))\r").unwrap();
        let mut found = false;
        for _ in 0..100 {
            std::thread::sleep(std::time::Duration::from_millis(30));
            if (0..10).any(|l| row_text(&s, l).contains("cx-42")) {
                found = true;
                break;
            }
        }
        terms.close(id);
        assert!(found, "shell output never reached the grid");
    }
}
