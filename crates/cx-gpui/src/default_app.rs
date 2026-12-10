//! "Make Cross Explore the default file browser".
//!
//! - macOS: the `NSFileViewer` user default, which every app's "Show in
//!   Finder" (NSWorkspace's reveal) honors: the item then shows selected in
//!   Cross Explore. Where macOS allows it we also ask Launch Services to make
//!   us the handler for `public.folder` (so `open <folder>` comes here too),
//!   but recent macOS refuses that for every app (paramErr), so it's a bonus.
//!   Both need the app bundle (`bundle.sh`), found by its bundle id, which
//!   macOS only does for an app in an Applications folder.
//! - Windows: the default verb of `Directory` and `Drive` in the user's own
//!   registry classes (HKCU), so double-clicked folders open here.
//! - Linux: `xdg-mime default <desktop file> inode/directory`.
//!
//! Every call is quick (no network), but Linux spawns `xdg-mime`, so callers
//! cache the [`State`] rather than asking on every frame.

/// Whether this app is the file browser, as the system sees it right now.
#[derive(Clone, Debug, Default)]
pub struct State {
    /// The system sends folders (or reveal requests) to this app.
    pub is_default: bool,
    /// Nothing points away from the system's own file browser.
    pub system_is_default: bool,
    /// One or two sentences for Settings: what goes where now.
    pub summary: String,
    /// Why this copy of the app can't become the default (e.g. not bundled).
    pub unavailable: Option<String>,
}

/// The system's own file browser, for "Restore …".
pub const SYSTEM_BROWSER: &str = if cfg!(target_os = "macos") {
    "Finder"
} else if cfg!(windows) {
    "File Explorer"
} else {
    "the previous file manager"
};

/// What doesn't change, so nobody expects more than the system allows.
#[cfg(target_os = "macos")]
pub const LIMITS: &str = "Finder stays where macOS draws it: the Desktop, the Dock, and folders double-clicked in Finder. Apps that script Finder directly, rather than asking macOS to reveal a file, still open Finder too.";
#[cfg(windows)]
pub const LIMITS: &str = "File Explorer still draws the desktop and taskbar, and Win+E and \"Show in folder\" from some apps still open it.";
#[cfg(not(any(target_os = "macos", windows)))]
pub const LIMITS: &str = "Your desktop environment may still open its own file manager from its panels and desktop icons.";

pub fn state() -> State {
    imp::state()
}

/// Make this app the default. `Ok` is a sentence for a toast, as is the error.
pub fn make_default() -> Result<String, String> {
    imp::make_default()
}

/// Give everything back to the system's file browser.
pub fn restore_system() -> Result<String, String> {
    imp::restore_system()
}

// ---- macOS ----

#[cfg(target_os = "macos")]
mod imp {
    use super::State;
    use std::ffi::c_void;

    type CFTypeRef = *const c_void;
    type CFStringRef = *const c_void;
    type CFAllocatorRef = *const c_void;
    type CFArrayRef = *const c_void;
    type CFURLRef = *const c_void;
    type CFIndex = isize;

    const UTF8: u32 = 0x0800_0100; // kCFStringEncodingUTF8
    const POSIX_PATH: CFIndex = 0; // kCFURLPOSIXPathStyle
    const ROLES_ALL: u32 = 0xFFFF_FFFF; // kLSRolesAll
    const PARAM_ERR: i32 = -50;

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        static kCFPreferencesAnyApplication: CFStringRef;
        static kCFPreferencesCurrentUser: CFStringRef;
        static kCFPreferencesAnyHost: CFStringRef;
        fn CFStringCreateWithBytes(alloc: CFAllocatorRef, bytes: *const u8, len: CFIndex, encoding: u32, external: u8) -> CFStringRef;
        fn CFStringGetLength(s: CFStringRef) -> CFIndex;
        fn CFStringGetMaximumSizeForEncoding(len: CFIndex, encoding: u32) -> CFIndex;
        fn CFStringGetCString(s: CFStringRef, buf: *mut u8, size: CFIndex, encoding: u32) -> u8;
        fn CFStringGetTypeID() -> usize;
        fn CFGetTypeID(cf: CFTypeRef) -> usize;
        fn CFRelease(cf: CFTypeRef);
        fn CFBundleGetMainBundle() -> *const c_void;
        fn CFBundleGetIdentifier(bundle: *const c_void) -> CFStringRef;
        fn CFBundleCopyBundleURL(bundle: *const c_void) -> CFURLRef;
        fn CFArrayGetCount(a: CFArrayRef) -> CFIndex;
        fn CFArrayGetValueAtIndex(a: CFArrayRef, i: CFIndex) -> *const c_void;
        fn CFURLCopyFileSystemPath(url: CFURLRef, style: CFIndex) -> CFStringRef;
        fn CFPreferencesCopyValue(key: CFStringRef, app: CFStringRef, user: CFStringRef, host: CFStringRef) -> CFTypeRef;
        fn CFPreferencesSetValue(key: CFStringRef, value: CFTypeRef, app: CFStringRef, user: CFStringRef, host: CFStringRef);
        fn CFPreferencesSynchronize(app: CFStringRef, user: CFStringRef, host: CFStringRef) -> u8;
    }

    #[link(name = "CoreServices", kind = "framework")]
    unsafe extern "C" {
        fn LSCopyDefaultRoleHandlerForContentType(content_type: CFStringRef, role: u32) -> CFStringRef;
        fn LSSetDefaultRoleHandlerForContentType(content_type: CFStringRef, role: u32, handler: CFStringRef) -> i32;
        fn LSCopyApplicationURLsForBundleIdentifier(bundle_id: CFStringRef, error: *mut *const c_void) -> CFArrayRef;
        fn LSRegisterURL(url: CFURLRef, update: u8) -> i32;
    }

    /// An owned CF object.
    struct Cf(CFTypeRef);

    impl Cf {
        fn str(s: &str) -> Cf {
            Cf(unsafe { CFStringCreateWithBytes(std::ptr::null(), s.as_ptr(), s.len() as CFIndex, UTF8, 0) })
        }
    }

    impl Drop for Cf {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { CFRelease(self.0) }
            }
        }
    }

    fn to_string(s: CFStringRef) -> Option<String> {
        if s.is_null() || unsafe { CFGetTypeID(s) != CFStringGetTypeID() } {
            return None;
        }
        unsafe {
            let size = CFStringGetMaximumSizeForEncoding(CFStringGetLength(s), UTF8) + 1;
            let mut buf = vec![0u8; size.max(1) as usize];
            if CFStringGetCString(s, buf.as_mut_ptr(), size, UTF8) == 0 {
                return None;
            }
            let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
            buf.truncate(end);
            String::from_utf8(buf).ok()
        }
    }

    const FOLDER: &str = "public.folder";
    pub const FINDER: &str = "com.apple.finder";
    /// The global default naming the app that reveals files ("Show in Finder").
    const FILE_VIEWER_KEY: &str = "NSFileViewer";

    /// This process's bundle id; `None` for a bare `cargo run` binary.
    pub fn own_bundle_id() -> Option<String> {
        unsafe {
            let b = CFBundleGetMainBundle();
            if b.is_null() {
                return None;
            }
            to_string(CFBundleGetIdentifier(b))
        }
    }

    pub fn handler(content_type: &str) -> Option<String> {
        let t = Cf::str(content_type);
        let h = Cf(unsafe { LSCopyDefaultRoleHandlerForContentType(t.0, ROLES_ALL) });
        to_string(h.0)
    }

    fn set_handler(content_type: &str, bundle_id: &str) -> i32 {
        let t = Cf::str(content_type);
        let b = Cf::str(bundle_id);
        unsafe { LSSetDefaultRoleHandlerForContentType(t.0, ROLES_ALL, b.0) }
    }

    /// Where macOS finds the app with this id; empty if it can't (an app
    /// inside a hidden or build folder isn't looked up by id).
    fn app_paths(bundle_id: &str) -> Vec<String> {
        let id = Cf::str(bundle_id);
        let mut out = Vec::new();
        unsafe {
            let urls = Cf(LSCopyApplicationURLsForBundleIdentifier(id.0, std::ptr::null_mut()));
            if urls.0.is_null() {
                return out;
            }
            for i in 0..CFArrayGetCount(urls.0) {
                let path = Cf(CFURLCopyFileSystemPath(CFArrayGetValueAtIndex(urls.0, i), POSIX_PATH));
                out.extend(to_string(path.0));
            }
        }
        out
    }

    /// "Finder", "Path Finder"…: the app's name from where it's installed.
    fn app_name(bundle_id: &str) -> String {
        if bundle_id.eq_ignore_ascii_case(FINDER) {
            return "Finder".into();
        }
        app_paths(bundle_id)
            .first()
            .and_then(|p| std::path::Path::new(p).file_stem().map(|s| s.to_string_lossy().into_owned()))
            .unwrap_or_else(|| bundle_id.into())
    }

    fn file_viewer() -> Option<String> {
        let key = Cf::str(FILE_VIEWER_KEY);
        let v = Cf(unsafe { CFPreferencesCopyValue(key.0, kCFPreferencesAnyApplication, kCFPreferencesCurrentUser, kCFPreferencesAnyHost) });
        to_string(v.0).filter(|s| !s.is_empty())
    }

    /// Set (or with `None`, remove) the global `NSFileViewer` default.
    fn set_file_viewer(bundle_id: Option<&str>) -> Result<(), String> {
        let key = Cf::str(FILE_VIEWER_KEY);
        let value = bundle_id.map(Cf::str);
        unsafe {
            CFPreferencesSetValue(key.0, value.as_ref().map_or(std::ptr::null(), |v| v.0), kCFPreferencesAnyApplication, kCFPreferencesCurrentUser, kCFPreferencesAnyHost);
            if CFPreferencesSynchronize(kCFPreferencesAnyApplication, kCFPreferencesCurrentUser, kCFPreferencesAnyHost) == 0 {
                return Err("macOS didn't save the setting.".into());
            }
        }
        Ok(())
    }

    fn same(a: Option<&str>, b: &str) -> bool {
        a.is_some_and(|a| a.eq_ignore_ascii_case(b))
    }

    pub fn state() -> State {
        let folders = handler(FOLDER);
        let viewer = file_viewer();
        let Some(own) = own_bundle_id() else {
            return State {
                system_is_default: viewer.is_none() && folders.as_deref().is_none_or(|f| f.eq_ignore_ascii_case(FINDER)),
                unavailable: Some(
                    "This copy runs outside an app bundle, so macOS can't send it anything. Build the app with crates/cx-gpui/bundle.sh --install and open it from Applications."
                        .into(),
                ),
                ..Default::default()
            };
        };
        let reveals = same(viewer.as_deref(), &own);
        let opens = same(folders.as_deref(), &own);
        let folder_app = folders.as_deref().map(app_name).unwrap_or_else(|| "Finder".into());
        let summary = match (reveals, opens) {
            (true, true) => "\"Show in Finder\" in other apps and folders opened through macOS (`open`, apps that open a folder) come to Cross Explore.".to_string(),
            (true, false) => format!("\"Show in Finder\" in other apps shows the item in Cross Explore. Folders opened directly still open in {folder_app}: this version of macOS doesn't let apps change that."),
            (false, true) => "Folders opened through macOS come to Cross Explore; \"Show in Finder\" still opens Finder.".to_string(),
            (false, false) => match viewer.as_deref() {
                Some(v) if !v.eq_ignore_ascii_case(FINDER) => format!("\"Show in Finder\" goes to {} now; folders open in {folder_app}.", app_name(v)),
                _ => format!("\"Show in Finder\" and folders open in {folder_app} now."),
            },
        };
        let findable = !app_paths(&own).is_empty();
        State {
            is_default: reveals || opens,
            system_is_default: viewer.as_deref().is_none_or(|v| v.eq_ignore_ascii_case(FINDER)) && folders.as_deref().is_none_or(|f| f.eq_ignore_ascii_case(FINDER)),
            summary,
            unavailable: (!findable && !reveals).then(|| {
                "macOS can't find this copy by its id (it's in a build folder). Install it with crates/cx-gpui/bundle.sh --install and open it from Applications.".to_string()
            }),
        }
    }

    /// Make sure Launch Services knows this exact bundle before pointing at it.
    fn register_self() {
        unsafe {
            let url = Cf(CFBundleCopyBundleURL(CFBundleGetMainBundle()));
            if !url.0.is_null() {
                LSRegisterURL(url.0, 1);
            }
        }
    }

    pub fn make_default() -> Result<String, String> {
        let st = state();
        if let Some(why) = st.unavailable {
            return Err(why);
        }
        let own = own_bundle_id().unwrap_or_default();
        register_self();
        set_file_viewer(Some(&own))?;
        if !same(file_viewer().as_deref(), &own) {
            return Err("macOS didn't keep the setting.".into());
        }
        // Folders themselves: refused (paramErr) on recent macOS for every
        // app, Finder included; where it's allowed, macOS may ask to confirm.
        let folders = if same(handler(FOLDER).as_deref(), &own) { 0 } else { set_handler(FOLDER, &own) };
        Ok(match folders {
            0 if same(handler(FOLDER).as_deref(), &own) => "Cross Explore is now the default file browser".into(),
            0 => "\"Show in Finder\" now opens Cross Explore. If macOS asks whether folders should open with Cross Explore, confirm there for folders too.".into(),
            PARAM_ERR => "\"Show in Finder\" now opens Cross Explore. Folders opened directly stay with Finder: this macOS doesn't let apps change that.".into(),
            e => format!("\"Show in Finder\" now opens Cross Explore. macOS refused the folder handler (error {e})."),
        })
    }

    pub fn restore_system() -> Result<String, String> {
        set_file_viewer(None)?;
        let folders = handler(FOLDER);
        if folders.as_deref().is_some_and(|f| !f.eq_ignore_ascii_case(FINDER)) {
            // Non-fatal: "Show in Finder" is back either way.
            let e = set_handler(FOLDER, FINDER);
            if e != 0 {
                return Ok(format!("\"Show in Finder\" opens Finder again; macOS refused to give folders back to Finder (error {e})."));
            }
        }
        Ok("Finder is the file browser again".into())
    }
}

// ---- Windows ----

#[cfg(windows)]
mod imp {
    use super::State;
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    const NO_WINDOW: u32 = 0x0800_0000; // CREATE_NO_WINDOW
    const VERB: &str = "CrossExplore";
    /// Folders and drive roots.
    const CLASSES: [&str; 2] = [r"HKCU\Software\Classes\Directory\shell", r"HKCU\Software\Classes\Drive\shell"];

    fn reg(args: &[&str]) -> Result<String, String> {
        let out = Command::new("reg").args(args).creation_flags(NO_WINDOW).output().map_err(|e| e.to_string())?;
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).into_owned())
        } else {
            Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
        }
    }

    fn default_verb(key: &str) -> Option<String> {
        let out = reg(&["query", key, "/ve"]).ok()?;
        // "    (Default)    REG_SZ    CrossExplore"
        out.lines().find(|l| l.contains("REG_SZ")).and_then(|l| l.split("REG_SZ").nth(1)).map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
    }

    pub fn state() -> State {
        let is_default = CLASSES.iter().all(|k| default_verb(k).as_deref() == Some(VERB));
        let summary = if is_default {
            "Folders opened by double-click or by other apps open in Cross Explore."
        } else {
            "Folders open in File Explorer now."
        };
        State { is_default, system_is_default: !is_default, summary: summary.into(), unavailable: None }
    }

    pub fn make_default() -> Result<String, String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let command = format!("\"{}\" \"%1\"", exe.display());
        for k in CLASSES {
            let verb = format!(r"{k}\{VERB}");
            reg(&["add", &verb, "/ve", "/d", "Open in Cross Explore", "/f"])?;
            reg(&["add", &format!(r"{verb}\command"), "/ve", "/d", &command, "/f"])?;
            reg(&["add", k, "/ve", "/d", VERB, "/f"])?;
        }
        Ok("Folders now open in Cross Explore".into())
    }

    pub fn restore_system() -> Result<String, String> {
        for k in CLASSES {
            // Our verb and the default we set; the machine-wide "open" takes over again.
            let _ = reg(&["delete", &format!(r"{k}\{VERB}"), "/f"]);
            if default_verb(k).as_deref() == Some(VERB) {
                reg(&["delete", k, "/ve", "/f"])?;
            }
        }
        Ok("Folders open in File Explorer again".into())
    }
}

// ---- Linux and other Unix ----

#[cfg(not(any(target_os = "macos", windows)))]
mod imp {
    use super::State;
    use std::path::PathBuf;
    use std::process::Command;

    // The same id the .deb installs, so making it the default doesn't add a
    // second "Cross Explore" to the app menu (the user copy overrides it).
    const DESKTOP_ID: &str = "cross-explore.desktop";
    const MIME: &str = "inode/directory";

    fn query() -> Option<String> {
        let out = Command::new("xdg-mime").args(["query", "default", MIME]).output().ok()?;
        let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
        (!s.is_empty()).then_some(s)
    }

    fn data_dir() -> PathBuf {
        dirs::data_dir().unwrap_or_else(std::env::temp_dir)
    }

    /// Where the handler before us is remembered, for "Restore".
    fn previous_file() -> PathBuf {
        data_dir().join("cross-explore").join("previous-folder-handler")
    }

    pub fn state() -> State {
        if Command::new("xdg-mime").arg("--version").output().is_err() {
            return State { unavailable: Some("Needs xdg-mime (xdg-utils), which isn't installed.".into()), ..Default::default() };
        }
        let current = query();
        let is_default = current.as_deref() == Some(DESKTOP_ID);
        let summary = match &current {
            _ if is_default => "Apps that open folders through xdg-open open them in Cross Explore.".to_string(),
            Some(app) => format!("Folders open in {} now.", app.trim_end_matches(".desktop")),
            None => "No app is set to open folders.".to_string(),
        };
        State { is_default, system_is_default: !is_default, summary, unavailable: None }
    }

    pub fn make_default() -> Result<String, String> {
        // Inside an AppImage, current_exe is in a temporary mount: point at the AppImage.
        let exe = match std::env::var_os("APPIMAGE") {
            Some(p) => PathBuf::from(p),
            None => std::env::current_exe().map_err(|e| e.to_string())?,
        };
        let apps = data_dir().join("applications");
        std::fs::create_dir_all(&apps).map_err(|e| e.to_string())?;
        let entry = format!(
            "[Desktop Entry]\nType=Application\nName=Cross Explore\nComment=File explorer\nExec=\"{}\" %f\nIcon=cross-explore\nTerminal=false\nCategories=System;FileManager;\nMimeType={MIME};\n",
            exe.display()
        );
        std::fs::write(apps.join(DESKTOP_ID), entry).map_err(|e| e.to_string())?;
        if let Some(prev) = query().filter(|p| p != DESKTOP_ID) {
            let f = previous_file();
            let _ = std::fs::create_dir_all(f.parent().unwrap_or(&apps));
            let _ = std::fs::write(f, prev);
        }
        set(DESKTOP_ID).map(|_| "Folders now open in Cross Explore".into())
    }

    pub fn restore_system() -> Result<String, String> {
        let prev = std::fs::read_to_string(previous_file()).map(|s| s.trim().to_string()).unwrap_or_default();
        if prev.is_empty() {
            return Err("Cross Explore doesn't know which file manager was the default before. Pick one in your desktop's default-apps settings.".into());
        }
        set(&prev).map(|_| format!("Folders open in {} again", prev.trim_end_matches(".desktop")))
    }

    fn set(desktop_id: &str) -> Result<(), String> {
        let out = Command::new("xdg-mime").args(["default", desktop_id, MIME]).output().map_err(|e| e.to_string())?;
        if out.status.success() {
            Ok(())
        } else {
            Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
        }
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    #[test]
    fn reads_the_folder_handler() {
        // Some app always opens folders (Finder unless someone changed it).
        assert!(super::imp::handler("public.folder").is_some());
        // A test binary isn't an app bundle.
        let s = super::state();
        assert!(!s.is_default);
        assert!(s.unavailable.is_some());
    }
}
