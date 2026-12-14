//! Video playback inside the preview pane and Quick Look.
//!
//! On macOS the player is AVKit's `AVPlayerView` (the one Quick Look and
//! QuickTime use: hardware decoding, sound, scrubbing, full screen) laid over
//! the preview's bounds as a native subview of the window. GPUI draws below
//! native subviews, so each frame:
//!
//! - `surface` paints nothing itself; it reports where the video goes, and
//! - `sweep`, painted last, removes players whose surface wasn't drawn this
//!   frame and hides the rest while something GPUI draws (a menu, a dialog,
//!   Quick Look over the pane) would be covered by them.
//!
//! Remote files play through `stream` (a local HTTP server with byte ranges).
//! Elsewhere `supported()` is false and the preview keeps its poster.

use gpui::{canvas, App, IntoElement, Styled};
use std::path::PathBuf;

/// What a player plays: a local file, or a stream of a remote one.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Source {
    Path(PathBuf),
    Url(String),
}

impl Source {
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    fn label(&self) -> String {
        match self {
            Source::Path(p) => p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            Source::Url(u) => u.rsplit('/').next().unwrap_or("").to_string(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Slot {
    Pane,
    QuickLook,
}

pub fn supported() -> bool {
    cfg!(target_os = "macos")
}

/// Where the video for `slot` plays this frame. Fills its parent.
pub fn surface(slot: Slot, src: Source, autoplay: bool) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _cx| {
            let mask = window.content_mask().bounds;
            // Only when wholly in view: a native view can't be clipped by GPUI.
            let inside = mask.intersect(&bounds).size.width >= bounds.size.width - gpui::px(1.) && mask.intersect(&bounds).size.height >= bounds.size.height - gpui::px(1.);
            imp::place(slot, window, &src, bounds, inside, autoplay);
        },
    )
    .size_full()
}

/// Painted after everything else: drops players not drawn this frame and
/// hides the ones in `covered` (something GPUI draws is over them).
pub fn sweep(covered: Vec<Slot>) -> impl IntoElement {
    canvas(|_, _, _| {}, move |_, _, window, _cx| imp::sweep(window, &covered)).size_full()
}

/// See `imp::selftest`; false where there's no player.
pub fn selftest(src: Source) -> bool {
    imp::selftest(src)
}

/// Stops every player (the window is closing, say).
#[allow(dead_code)]
pub fn stop_all(_cx: &mut App) {
    imp::stop_all();
}

#[cfg(target_os = "macos")]
mod imp {
    use super::{Slot, Source};
    use gpui::{Bounds, Pixels, Window};
    use objc2::rc::Retained;
    use objc2::runtime::NSObjectProtocol;
    use objc2::{define_class, msg_send, ClassType, MainThreadMarker, MainThreadOnly};
    use objc2_app_kit::{NSResponder, NSView};
    use objc2_av_foundation::AVPlayer;
    use objc2_av_kit::{AVPlayerView, AVPlayerViewControlsStyle};
    use objc2_foundation::{NSObject, NSPoint, NSRect, NSSize, NSString, NSURL};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use std::cell::RefCell;
    use std::collections::{HashMap, HashSet};

    define_class!(
        // A player view that never takes the keyboard: keys stay with the
        // app (Space closes Quick Look, arrows move the selection).
        #[unsafe(super(AVPlayerView, NSView, NSResponder, NSObject))]
        #[thread_kind = MainThreadOnly]
        #[name = "CXPreviewPlayerView"]
        struct PlayerView;

        unsafe impl NSObjectProtocol for PlayerView {}

        impl PlayerView {
            #[unsafe(method(acceptsFirstResponder))]
            fn accepts_first_responder(&self) -> bool {
                false
            }
        }
    );

    struct Player {
        view: Retained<PlayerView>,
        player: Retained<AVPlayer>,
        src: Source,
        parent: *const NSView,
    }

    impl Player {
        fn stop(&self) {
            unsafe {
                self.player.pause();
                self.view.setPlayer(None);
            }
            self.view.removeFromSuperview();
        }
    }

    #[derive(Default)]
    struct State {
        players: HashMap<Slot, Player>,
        seen: HashSet<Slot>,
    }

    thread_local! {
        static STATE: RefCell<State> = RefCell::new(State::default());
    }

    fn parent_view(window: &Window) -> Option<&NSView> {
        let handle = HasWindowHandle::window_handle(window).ok()?;
        match handle.as_raw() {
            RawWindowHandle::AppKit(h) => Some(unsafe { &*(h.ns_view.as_ptr() as *const NSView) }),
            _ => None,
        }
    }

    fn frame_in(parent: &NSView, b: Bounds<Pixels>) -> NSRect {
        let (x, y, w, h) = (f32::from(b.origin.x) as f64, f32::from(b.origin.y) as f64, f32::from(b.size.width) as f64, f32::from(b.size.height) as f64);
        let y = if parent.isFlipped() { y } else { parent.bounds().size.height - y - h };
        NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
    }

    fn make(slot: Slot, parent: &NSView, src: &Source, frame: NSRect, autoplay: bool, mtm: MainThreadMarker) -> Option<Player> {
        let url = match src {
            Source::Path(p) => NSURL::fileURLWithPath(&NSString::from_str(&p.to_string_lossy())),
            Source::Url(u) => NSURL::URLWithString(&NSString::from_str(u))?,
        };
        let player = unsafe { AVPlayer::playerWithURL(&url, mtm) };
        let view: Retained<PlayerView> = unsafe { msg_send![PlayerView::alloc(mtm), initWithFrame: frame] };
        unsafe {
            view.setControlsStyle(match slot {
                Slot::Pane => AVPlayerViewControlsStyle::Inline,
                Slot::QuickLook => AVPlayerViewControlsStyle::Floating,
            });
            view.setShowsFullScreenToggleButton(slot == Slot::QuickLook);
            view.setPlayer(Some(&player));
        }
        // Rounded like the rest of the preview.
        view.setWantsLayer(true);
        unsafe {
            let layer: *mut objc2::runtime::AnyObject = msg_send![&*view, layer];
            if !layer.is_null() {
                let _: () = msg_send![layer, setCornerRadius: 6.0f64];
                let _: () = msg_send![layer, setMasksToBounds: true];
            }
        }
        parent.addSubview(&view);
        if autoplay {
            unsafe { player.play() };
        }
        Some(Player { view, player, src: src.clone(), parent: parent as *const NSView })
    }

    pub fn place(slot: Slot, window: &mut Window, src: &Source, bounds: Bounds<Pixels>, visible: bool, autoplay: bool) {
        let Some(mtm) = MainThreadMarker::new() else { return };
        let Some(parent) = parent_view(window) else { return };
        place_in(slot, parent, src, bounds, visible, autoplay, mtm);
    }

    fn place_in(slot: Slot, parent: &NSView, src: &Source, bounds: Bounds<Pixels>, visible: bool, autoplay: bool, mtm: MainThreadMarker) {
        let frame = frame_in(parent, bounds);
        STATE.with_borrow_mut(|s| {
            s.seen.insert(slot);
            let stale = s.players.get(&slot).is_some_and(|p| p.src != *src || p.parent != parent as *const NSView);
            if stale {
                if let Some(p) = s.players.remove(&slot) {
                    p.stop();
                }
            }
            if !s.players.contains_key(&slot) {
                let Some(p) = make(slot, parent, src, frame, autoplay, mtm) else { return };
                s.players.insert(slot, p);
            }
            let Some(p) = s.players.get(&slot) else { return };
            if p.view.frame() != frame {
                p.view.setFrame(frame);
            }
            if p.view.isHidden() == visible {
                p.view.setHidden(!visible);
            }
        });
    }

    pub fn sweep(window: &mut Window, covered: &[Slot]) {
        STATE.with_borrow_mut(|s| {
            let seen = std::mem::take(&mut s.seen);
            s.players.retain(|slot, p| {
                if !seen.contains(slot) {
                    p.stop();
                    return false;
                }
                if covered.contains(slot) && !p.view.isHidden() {
                    p.view.setHidden(true);
                }
                true
            });
            if s.players.is_empty() {
                return;
            }
            // Clicking the player's controls can still hand them the keyboard;
            // give it back to the app's view.
            let Some(parent) = parent_view(window) else { return };
            let Some(win) = parent.window() else { return };
            if let Some(first) = win.firstResponder() {
                let inside = s.players.values().any(|p| {
                    let v: &NSView = &p.view;
                    first.isKindOfClass(NSView::class()) && {
                        let fv: &NSView = unsafe { &*(Retained::as_ptr(&first) as *const NSView) };
                        fv.isDescendantOf(v)
                    }
                });
                if inside {
                    win.makeFirstResponder(Some(parent));
                }
            }
        });
    }

    fn describe() -> String {
        STATE.with_borrow(|s| {
            let mut v: Vec<String> = s
                .players
                .iter()
                .map(|(slot, p)| {
                    let f = p.view.frame();
                    let rate = unsafe { p.player.rate() };
                    format!(
                        "{slot:?} {} at ({:.0},{:.0} {:.0}x{:.0}){} rate {rate}",
                        p.src.label(),
                        f.origin.x,
                        f.origin.y,
                        f.size.width,
                        f.size.height,
                        if p.view.isHidden() { " hidden" } else { "" }
                    )
                })
                .collect();
            v.sort();
            if v.is_empty() {
                "no players".into()
            } else {
                v.join("; ")
            }
        })
    }

    /// Seconds into the current item.
    fn played(player: &AVPlayer) -> f64 {
        // CMTimeGetSeconds without linking CoreMedia: value / timescale.
        #[repr(C)]
        struct CMTime {
            value: i64,
            timescale: i32,
            flags: u32,
            epoch: i64,
        }
        unsafe impl objc2::Encode for CMTime {
            const ENCODING: objc2::Encoding = objc2::Encoding::Struct("?", &[i64::ENCODING, i32::ENCODING, u32::ENCODING, i64::ENCODING]);
        }
        unsafe {
            let item: *mut objc2::runtime::AnyObject = msg_send![player, currentItem];
            if item.is_null() {
                return -1.;
            }
            let t: CMTime = msg_send![item, currentTime];
            let _ = (t.flags, t.epoch);
            if t.timescale > 0 {
                t.value as f64 / t.timescale as f64
            } else {
                0.
            }
        }
    }

    /// `CX_GPUI_VIDEO_SELFTEST=<file or URI>`: play `file` in a player on a window
    /// that is never shown, and check where it went and that it plays.
    pub fn selftest(src: Source) -> bool {
        use gpui::{point, px, size};
        let Some(mtm) = MainThreadMarker::new() else { return false };
        let _app = objc2_app_kit::NSApplication::sharedApplication(mtm);
        let rect = NSRect::new(NSPoint::new(-20000., -20000.), NSSize::new(800., 600.));
        // Borderless (0), buffered (2), never ordered in.
        let win: Retained<objc2_app_kit::NSWindow> = unsafe { msg_send![objc2_app_kit::NSWindow::alloc(mtm), initWithContentRect: rect, styleMask: 0usize, backing: 2usize, defer: false] };
        unsafe { win.setReleasedWhenClosed(false) };
        let Some(parent) = win.contentView() else { return false };
        let bounds = Bounds { origin: point(px(10.), px(20.)), size: size(px(320.), px(180.)) };
        place_in(Slot::QuickLook, &parent, &src, bounds, true, true, mtm);
        STATE.with_borrow_mut(|s| s.seen.clear());
        let run = |secs: f64| unsafe {
            let date: Retained<NSObject> = msg_send![objc2::class!(NSDate), dateWithTimeIntervalSinceNow: secs];
            let rl: Retained<NSObject> = msg_send![objc2::class!(NSRunLoop), currentRunLoop];
            let _: () = msg_send![&*rl, runUntilDate: &*date];
        };
        // A stream needs longer to start than a local file.
        let started = std::time::Instant::now();
        loop {
            run(0.25);
            let secs = STATE.with_borrow(|s| s.players.get(&Slot::QuickLook).map(|p| played(&p.player)).unwrap_or(0.));
            if secs > 0.5 || started.elapsed().as_secs() >= 15 {
                break;
            }
        }
        eprintln!("video selftest: started in {:.2}s", started.elapsed().as_secs_f64());
        let ok = STATE.with_borrow(|s| {
            let Some(p) = s.players.get(&Slot::QuickLook) else {
                eprintln!("video selftest: no player");
                return false;
            };
            let f = p.view.frame();
            let flipped = parent.isFlipped();
            let want_y = if flipped { 20. } else { 600. - 20. - 180. };
            let status: isize = unsafe { msg_send![&*p.player, status] };
            let item_status: isize = unsafe {
                let item: *mut objc2::runtime::AnyObject = msg_send![&*p.player, currentItem];
                if item.is_null() { -1 } else { msg_send![item, status] }
            };
            let secs = played(&p.player);
            let in_parent = unsafe { p.view.superview() }.is_some_and(|sv| std::ptr::eq(&*sv, &*parent));
            eprintln!("video selftest: {} | flipped {flipped} want y {want_y} | in parent {in_parent} | player status {status} item status {item_status} | {secs:.2}s played | first responder ok {}", describe(), !p.view.acceptsFirstResponder());
            f.origin.x == 10. && f.origin.y == want_y && f.size.width == 320. && f.size.height == 180. && in_parent && status == 1 && item_status == 1 && secs > 0.3
        });
        stop_all();
        let gone = parent.subviews().len() == 0;
        eprintln!("video selftest: removed after stop {gone}");
        win.close();
        ok && gone
    }

    pub fn stop_all() {
        STATE.with_borrow_mut(|s| {
            for (_, p) in s.players.drain() {
                p.stop();
            }
            s.seen.clear();
        });
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    use super::{Slot, Source};
    use gpui::{Bounds, Pixels, Window};

    pub fn place(_: Slot, _: &mut Window, _: &Source, _: Bounds<Pixels>, _: bool, _: bool) {}
    pub fn sweep(_: &mut Window, _: &[Slot]) {}
    pub fn selftest(_: Source) -> bool {
        false
    }
    pub fn stop_all() {}
}
