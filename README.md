# Cross Explore

A fast, **live**, cross-platform file explorer for your computer, your network and your
tailnet. It has the look of Windows 11 Explorer, the live updates and Quick Look of the
macOS Finder, and the power tools of Total Commander and Commander One. It speaks
SMB, SFTP, FTP/FTPS, WebDAV, S3, Google Drive, Dropbox and OneDrive, finds shares
on your LAN and Tailscale tailnet by itself, and lets your own devices browse each
other directly (peer mode).

The desktop app is native Rust on [GPUI](https://gpui.rs), the GPU-drawn UI framework
behind the Zed editor, so lists of tens of thousands of files scroll at full frame rate and
previews show in a frame. The earlier Tauri 2 + Svelte 5 app is still in `app/`, used for
the mobile builds and Windows until the native app ships there.

![Details view](docs/screenshots/details.png)

| | |
|---|---|
| ![Dual pane](docs/screenshots/dual-pane.png) | ![Home](docs/screenshots/home.png) |
| ![Quick Look](docs/screenshots/quicklook.png) | ![Command palette](docs/screenshots/palette.png) |
| ![Columns](docs/screenshots/columns.png) | ![Conflict](docs/screenshots/conflict.png) |

<p align="center">
  <img src="docs/screenshots/ios.png" width="220" alt="iOS"> &nbsp;
  <img src="docs/screenshots/android.png" width="220" alt="Android">
</p>

## Features

**Live by default.** Folders never need refreshing:
- Local changes (FSEvents, ReadDirectoryChangesW, inotify) reach the screen in about 40 ms.
- SMB shares and paired Cross Explore devices push their changes too.
- SFTP, FTP, WebDAV and S3 folders re-check themselves (fast when active, backing off when
  idle) and refresh immediately after your own operations.
- New files glow briefly as they appear.

**Explorer-style chrome**
- Tabs in the title bar, a breadcrumb that turns into an editable path, and chevron menus for subfolders.
- A command bar, a navigation pane, and a Home page with pinned and recent folders,
  drives, nearby devices and recent transfers.
- Mica on Windows 11 and vibrancy on macOS.

**Finder niceties**
- Quick Look with the space bar: images, video, audio, PDF, code with highlighting,
  Markdown, fonts, archive contents, folders, and Office documents (Word, Excel,
  PowerPoint, OpenDocument, RTF, CSV — as sanitized HTML, or a PDF when LibreOffice
  is installed). Arrow keys flip through items while it's open.
- Column (Miller) view and gallery view with a filmstrip.
- A preview/info pane, colored tags (real Finder tags on macOS) and spring-loaded folders.

**Commander power**
- Dual pane with its own tabs per pane. F5/F6 copy or move to the other pane.
- An optional "Commander keys" preset: F3 view, F7 new folder, F8 delete, Tab to switch panes, Insert to select.
- Type-to-filter, select and deselect by pattern, and invert selection.
- Multi-rename with a live preview: tokens, counter, regex, case changes.
- Compare & sync folders across any two locations, and a side-by-side file diff.
- Archives as folders (zip, tar.*, 7z) plus compress and extract.
- Folder sizes, recursive name and content search, and a hotlist plus saved workspaces.
- An embedded terminal (Ctrl+\`) that opens in the current folder, or as SSH for SFTP folders.
  The first SSH login asks for the remote user name — it does not assume your local account —
  remembers it after a successful login, and if you signed in with a password offers to copy
  your SSH key so later sessions don't ask.

**Transfers**
- A job queue with progress, speed sparkline, ETA, and pause/resume/cancel.
- Parallel streams per server, and resume after network hiccups.
- Server-side copies where possible: APFS/Btrfs clones, SMB copy-chunk, SFTP copy-data, WebDAV/S3 COPY.
- A visual conflict resolver: Replace, Skip, Keep both or Keep newer, optionally applied to all.
- Undo (Ctrl/⌘+Z) for copy, move, rename, new folder and move to Trash, including restoring from the real Trash.
- Interrupted jobs come back, paused, after a restart.

**Network**
- A Connect dialog for SMB, SFTP (password, key file, ssh-agent or `~/.ssh` keys), FTP/FTPS,
  WebDAV (Basic/Digest) and S3-compatible storage (AWS, R2, B2, Wasabi, MinIO).
- Passwords are stored in the OS keychain. SSH host keys, and FTPS certificates that aren't publicly trusted, are shown for review before you trust them.
- Google Drive, Dropbox and OneDrive, spoken to directly over their HTTP APIs (OAuth with PKCE, tokens in the keychain). You supply the OAuth client id (`CX_GDRIVE_CLIENT_ID` / `CX_GDRIVE_CLIENT_SECRET`, `CX_DROPBOX_APP_KEY`, `CX_ONEDRIVE_CLIENT_ID`, or the in-app settings). Changes on those drives are found by polling.
- **Nearby** devices appear on their own via mDNS, Tailscale, SSDP, WS-Discovery, NetBIOS and port probes, with
  one-click shares. Nothing connects without you.

**Peer mode (your devices, directly)**
- Turn on sharing and pick folders.
- Pairing uses a 6-digit code over a password-authenticated key exchange (SPAKE2). Your own devices on your tailnet can trust each other automatically.
- Remote folders are live, transfers run over QUIC at about 230 MB/s on loopback, and "Send to device…" works like AirDrop.
- `cx serve` runs the same thing headless on a NAS or server.

**Everywhere**
- macOS, Windows 11 and Linux desktops.
- iOS and Android apps with a touch layout: a bottom bar, a drawer, long-press to select, and 48 px rows.

**Keyboard and mouse are equal**
- Every action is a command with platform-appropriate shortcuts.
- A command palette (⌘P / Ctrl+P) fuzzy-searches commands, tabs, folders, devices and paths.
- Drag and drop works within the app, from other apps, and out to other apps. The system clipboard carries files both ways.

## Layout

```
crates/
  cx-core       Locations (URIs), entries, Provider trait, Vfs connection registry, polling
  cx-local      Local provider, live watcher, restorable trash
  cx-smb        SMB2/3 (pure Rust, CHANGE_NOTIFY live watch, server-side copy)
  cx-sftp       SFTP over SSH (russh), known_hosts, agent/keys, copy-data
  cx-ftp        FTP / FTPS with a connection pool, MLSD and LIST fallback
  cx-webdav     WebDAV (streamed PROPFIND, Basic/Digest)
  cx-s3         S3-compatible object storage (own SigV4, multipart)
  cx-peer       Peer mode: QUIC, pairing, shares, live watch, send-to-device
  cx-discovery  mDNS, Tailscale, SSDP, WS-Discovery, NetBIOS, port probes
  cx-transfer   Job engine: copy/move/delete/trash, conflicts, resume, undo, compare/sync
  cx-archive    Archives as folders, compress/extract
  cx-search     Name and content search, fuzzy ranking
  cx-thumbs     Thumbnails (image crate + QuickLook / shell / CLI), text previews
  cx-term       PTY sessions for the embedded terminal. SSH asks for the remote user, remembers it after a successful login, and can install a public key
  cx-cloud      Google Drive, Dropbox, OneDrive (HTTP APIs, OAuth + PKCE browser sign-in)
  cx-office     Word/Excel/PowerPoint/OpenDocument/RTF/CSV previews as safe HTML (LibreOffice PDF optional)
  cx-engine     Backend the terminal UI runs (connectors including cloud, transfers, search, discovery, peer). The desktop app wires the same crates itself in app/src-tauri and does not call this crate.
  cx-tui        Terminal UI on cx-engine: panes, tabs, transfers, palette, Explorer/Commander keys
  cx-cli        `cx` headless peer server and client
  cx-testkit    In-memory provider for tests
  cx-bench      Performance budget checks
  cx-gpui       The desktop app: native GPUI UI on the same crates (bundle.sh builds the macOS .app and .dmg)
app/
  src-tauri     Tauri shell: IPC commands, cxfile:// + cxthumb:// streaming, setup
  src           Svelte 5 UI (views, panes, dialogs, command registry, stores)
  tests         UI smoke, screenshot and performance tests (Chrome DevTools protocol)
docker/         Real test servers: SFTP, FTP, SMB, WebDAV, S3; Linux build image
docs/PLAN.md    The design and roadmap this was built from
```

## Build and run

### Desktop app (native)

Requirements: Rust 1.100+ (`crates/cx-gpui/rust-toolchain.toml` pins it).

```sh
cd crates/cx-gpui
cargo run --release -- ~/Downloads     # run it
./bundle.sh --install                  # macOS: build Cross Explore.app into /Applications
./bundle.sh --dmg                      # macOS: …and a drag-to-Applications DMG
CX_GPUI_SMOKE=1 cargo run              # open every view and dialog, then quit
```

Linux release (.deb + AppImage, in Docker): `docker/linux-gpui/build.sh` → `dist/linux/`.
Build dependencies are listed in `docker/linux-gpui/Dockerfile`.

`CX_ISOLATED=<dir>` keeps all data and settings in `<dir>`, apart from your real ones.

### Tauri app, mobile, terminal UI and headless server

Requirements: Rust 1.92+, Node 20+. On Linux you also need `libwebkit2gtk-4.1-dev libgtk-3-dev librsvg2-dev libssl-dev libdbus-1-dev libxdo-dev`
(see `docker/linux-build/Dockerfile`).

```sh
cd app
npm install
npx tauri dev                   # desktop app with hot reload
npx tauri build                 # release bundle (.app/.dmg, .msi/.exe, .deb/.AppImage)
npm run dev                     # UI only, in a browser, against an in-memory mock backend
                                #   http://localhost:1420/?path=~/Downloads

# Mobile (needs Xcode / Android SDK + NDK; set NDK_HOME)
npx tauri ios build --debug --target aarch64-sim
npx tauri android build --debug --target aarch64 --apk

# Terminal UI (same features, keyboard and mouse; F1 lists every key)
cargo run -p cx-tui --release -- ~/Downloads
cargo install --path crates/cx-tui          # then just: cx-tui [folder or URI]

# Headless peer server for a NAS or server
cargo run -p cx-cli --release -- serve --share Media=/srv/media:ro
```

### macOS privacy prompts

macOS asks separately before any app reads Desktop, Documents, Downloads, or removable and network
drives. The app offers a one-time **Full Disk Access** grant (a banner that opens the right
System Settings pane), which ends those prompts.

macOS remembers the grant per code signature. Sign your builds with a stable identity so a rebuild
isn't treated as a new app:

```sh
APPLE_SIGNING_IDENTITY="Developer ID Application: Your Name (TEAMID)" crates/cx-gpui/bundle.sh --dmg
```

### Building on Windows (x64)

1. Install **Visual Studio 2022 Build Tools** with the *Desktop development with C++*
   workload (MSVC and the Windows 11 SDK).
2. Install **Rust** with rustup, using the default `x86_64-pc-windows-msvc` toolchain.
3. Install **Node.js 20+**. The WebView2 runtime is already part of Windows 11.
4. Build:

   ```powershell
   git clone https://github.com/hoangqnguyen/cross-explore
   cd cross-explore\app
   npm ci
   npx tauri build          # → target\release\bundle\msi\*.msi and bundle\nsis\*-setup.exe
   ```

5. Optional: run the end-to-end self test on Windows:

   ```powershell
   npx tauri build --debug
   $env:CX_SELFTEST=1; ..\target\debug\cross-explore.exe
   ```

   The test prints its results to the console.

The first `tauri build` downloads the WiX and NSIS installer tools on its own.

## Tests

| What | Command |
|---|---|
| All unit and integration tests (252) | `cargo test --workspace` |
| Live protocol tests against real servers in Docker | `docker/test-remote.sh sftp\|ftp`, `docker/test-remote-2.sh smb\|webdav`, `docker/test-s3.sh` |
| **End to end in the real app** (real webview + real backend) | `CX_SELFTEST=1 target/debug/cross-explore` |
| … plus every protocol (servers from `docker/` running) | `CX_SELFTEST=1 CX_SELFTEST_REMOTE=1 target/debug/cross-explore` |
| UI smoke test (browser preview) | `npm run dev & node app/tests/ui-smoke.mjs` |
| UI performance budgets (100k-item folder) | `node app/tests/ui-perf.mjs --check` |
| Backend performance budgets | `cargo run -p cx-bench --release -- --check` |
| Linux build + tests | `docker build -f docker/linux-build/Dockerfile -t cx-linux . && docker run --rm cx-linux` |
| Windows compile check (from macOS) | `cargo xwin check --target x86_64-pc-windows-msvc -p cross-explore` |

The in-app self test covers:
- Browsing, and live updates from outside the app.
- New folder, rename and undo; copy and duplicate; trash and restore.
- Previews, streamed bytes with ranges, and thumbnails.
- Search, zip compress/browse/extract, tags, compare, folder sizes and all four views.
- The embedded terminal, peer mode and discovery.
- Sign-in, browse, upload, preview, rename and delete on SFTP, SMB, WebDAV, FTP, FTPS and S3.

### Measured (Apple silicon, release)

| | Result |
|---|---|
| First rows of a 100k-item folder on screen | 39 ms (backend first batch: 0.5 ms) |
| 100k items listed / sorted / filtered | 257 ms / 36 ms / 21 ms |
| Scrolling 100k rows | 60 fps (37 rows in the DOM) |
| File changed on disk → row updated | ~40–50 ms |
| Peer transfer (QUIC, loopback) | ~230 MB/s |
| Installer / app size (macOS) | 8.7 MB / 17 MB |

## Keys

Every shortcut can be changed in Settings → Shortcuts (or "Customize keyboard shortcuts…" in the
command palette): click + next to a command and press the keys. A key taken from another command moves
over, changed commands keep their keys in every keyboard style, and the macOS menu bar follows along.
The defaults:

| | macOS | Windows / Linux |
|---|---|---|
| Command palette | ⌘P | Ctrl+P |
| Quick Look | Space | Space |
| Open / rename | ⌘O / ↩ | Enter / F2 |
| Enclosing folder, back, forward | ⌘↑, ⌘[, ⌘] | Alt+↑, Alt+←, Alt+→ |
| Filter / search subfolders | type, ⌘F / ⌘⌥F | type, Ctrl+F / Ctrl+Shift+F |
| Copy, cut, paste, duplicate, undo | ⌘C ⌘X ⌘V ⌘D ⌘Z | Ctrl+C X V, Ctrl+Shift+D, Ctrl+Z |
| Move to Trash / delete permanently | ⌘⌫ / ⌘⌥⌫ | Del / Shift+Del |
| New folder, new tab, close tab | ⌘⇧N, ⌘T, ⌘W | Ctrl+Shift+N, Ctrl+T, Ctrl+W |
| Views: icons, details, columns, gallery | ⌘1 ⌘2 ⌘3 ⌘4 | Ctrl+Shift+2 6 5 8 |
| Dual pane / preview pane / terminal | F9 / ⌘⇧P / ⌃\` | F9 / Alt+P / Ctrl+\` |
| Connect to server / settings | ⌘K / ⌘, | Ctrl+K / Ctrl+, |
| Explorer keys on a Mac | macOS keeps ⌘\` ⌘Tab ⌘H ⌘M ⌘⇧5 for itself, so those commands also answer to ⌃\` (terminal), ⌃⇧\` (Terminal app), ⌃Tab (next tab), ⌘⇧. (hidden items), ⌃M (rename multiple), ⌃⇧5 (columns) | — |
| Commander preset | F3 view · F5 copy · F6 move · F7 new folder · F8 delete · Tab switch pane · Insert select · Num+ / Num- / Num* select | same |

## Known limitations

- **Windows:** the desktop build compiles for Windows (checked with `cargo xwin`), but hasn't been run
  on Windows. The custom caption buttons replace Windows 11's snap-layout flyout.
- **Linux:** the Linux build and its tests pass in Docker, but the UI hasn't been run on a Linux desktop.
- **Phones:** the apps are mainly network and peer clients. They browse their own app storage only
  (no system-wide file access), and there's no trash, terminal or drag-out.
- **Remote watching:** SFTP, FTP, WebDAV, S3, Google Drive, Dropbox and OneDrive update by polling; only SMB and peers push changes.
- **Speed:** FTP and FTPS transfers set up a data connection each time, so they are slower than the other protocols for small files.
- **Not built yet:** rsync-style delta sync, a plugin API and an auto-updater.
- **Untested:** native drag-out to other apps and the OS-clipboard file exchange have only been
  checked to compile; they need a real mouse and clipboard.
