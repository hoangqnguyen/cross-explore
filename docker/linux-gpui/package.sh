#!/usr/bin/env bash
# Runs inside the cx-gpui-release container: build, smoke-test under Xvfb,
# then package /out/cross-explore_<v>_amd64.deb and Cross.Explore_<v>_amd64.AppImage.
set -euo pipefail

VERSION="$(sed -n 's/^ *"version": *"\([^"]*\)".*/\1/p' /src/app/src-tauri/tauri.conf.json | head -n1)"
BIN=/cache/target/release/cross-explore-gpui
ICONS=/src/app/src-tauri/icons

(cd /src/crates/cx-gpui && cargo build --release --bin cross-explore-gpui)

# Every view and dialog, on a virtual display with software Vulkan.
mkdir -p /tmp/iso
CX_ISOLATED=/tmp/iso CX_GPUI_SMOKE=1 timeout 300 xvfb-run -a -s "-screen 0 1600x1000x24" "$BIN" /src | tail -n 1 | grep -qx "smoke: ok" \
  || { echo "smoke test failed" >&2; exit 1; }

desktop() {
  cat <<DESKTOP
[Desktop Entry]
Type=Application
Name=Cross Explore
GenericName=File Manager
Comment=Browse your computer, network and cloud
Exec=$1 %F
Icon=cross-explore
Terminal=false
Categories=System;FileTools;FileManager;
MimeType=inode/directory;
StartupWMClass=cross-explore
DESKTOP
}

# .deb
PKG=/tmp/deb
rm -rf "$PKG"
install -Dm755 "$BIN" "$PKG/usr/bin/cross-explore"
desktop cross-explore | install -Dm644 /dev/stdin "$PKG/usr/share/applications/cross-explore.desktop"
install -Dm644 "$ICONS/32x32.png" "$PKG/usr/share/icons/hicolor/32x32/apps/cross-explore.png"
install -Dm644 "$ICONS/128x128.png" "$PKG/usr/share/icons/hicolor/128x128/apps/cross-explore.png"
install -Dm644 "$ICONS/128x128@2x.png" "$PKG/usr/share/icons/hicolor/256x256/apps/cross-explore.png"
mkdir -p "$PKG/DEBIAN"
cat > "$PKG/DEBIAN/control" <<CONTROL
Package: cross-explore
Version: $VERSION
Architecture: amd64
Maintainer: crossexplore
Section: utils
Priority: optional
Installed-Size: $(du -sk "$PKG/usr" | cut -f1)
Depends: libc6 (>= 2.35), libxkbcommon0, libxkbcommon-x11-0, libxcb1, libxcb-xkb1, libdbus-1-3, libvulkan1, libwayland-client0, libfontconfig1, libfreetype6
Recommends: mesa-vulkan-drivers | vulkan-icd, xdg-utils
Homepage: https://github.com/hoangqnguyen/cross-explore
Description: Fast, live file explorer for your computer, network and cloud
 Browse local disks, SMB, SFTP, FTP, WebDAV, S3 and cloud drives, find shares
 on your LAN and tailnet, and let your own devices browse each other.
CONTROL
dpkg-deb --root-owner-group --build "$PKG" "/out/cross-explore_${VERSION}_amd64.deb"

# AppImage
TOOLS=/cache/tools
mkdir -p "$TOOLS"
[[ -x "$TOOLS/linuxdeploy" ]] || {
  curl -fsSL -o "$TOOLS/linuxdeploy" https://github.com/linuxdeploy/linuxdeploy/releases/download/continuous/linuxdeploy-x86_64.AppImage
  chmod +x "$TOOLS/linuxdeploy"
}
APPDIR=/tmp/AppDir
rm -rf "$APPDIR"
install -Dm755 "$BIN" "$APPDIR/usr/bin/cross-explore"
desktop cross-explore > /tmp/cross-explore.desktop
cp "$ICONS/128x128@2x.png" /tmp/cross-explore.png
cd /tmp
OUTPUT="/out/Cross.Explore_${VERSION}_amd64.AppImage" "$TOOLS/linuxdeploy" --appdir "$APPDIR" \
  -e "$APPDIR/usr/bin/cross-explore" -d /tmp/cross-explore.desktop -i /tmp/cross-explore.png --output appimage

chown "${HOST_UID:-0}:${HOST_GID:-0}" /out/*
