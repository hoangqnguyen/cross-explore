#!/usr/bin/env bash
# Build "Cross Explore (GPUI).app": a release build of cross-explore-gpui in a
# macOS app bundle that declares folders as documents, so it can open folders
# macOS hands it and become the default file browser (Settings → General →
# Default file browser). macOS only finds an app by its bundle id (needed for
# that) when it's in an Applications folder, so use --install for that.
#
#   crates/cx-gpui/bundle.sh             build into <target>/release/bundle/macos/
#   crates/cx-gpui/bundle.sh --install   …then copy to /Applications (or
#                                        ~/Applications) and register it
#   crates/cx-gpui/bundle.sh --no-build  bundle the existing release binary
#
# Needs only the Rust toolchain and the tools every Mac has (codesign,
# plutil). The bundle is signed ad hoc, which Launch Services accepts locally;
# shipping it to other Macs needs a Developer ID signature and notarization.
set -euo pipefail

if [[ "$(uname -s)" != "Darwin" ]]; then
  echo "bundle.sh builds a macOS app bundle; run it on a Mac." >&2
  exit 1
fi

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"
TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"
# The file name sets it apart from the Tauri app; macOS shows DISPLAY_NAME
# (menu bar, "Open With", its own confirmation prompts).
NAME="Cross Explore (GPUI)"
DISPLAY_NAME="Cross Explore"
BIN="cross-explore-gpui"
# The Tauri app is dev.crossexplore.explorer; this one sits beside it.
BUNDLE_ID="dev.crossexplore.explorer.gpui"
MIN_MACOS="11.0"

install=0
build=1
for arg in "$@"; do
  case "$arg" in
    --install) install=1 ;;
    --no-build) build=0 ;;
    -h|--help) awk 'NR > 1 && /^#/ { sub(/^# ?/, ""); print; next } NR > 1 { exit }' "$0"; exit 0 ;;
    *) echo "unknown option: $arg" >&2; exit 2 ;;
  esac
done

# The shipped app's version (the Tauri app's), not the crates'.
VERSION="$(sed -n 's/^ *"version": *"\([^"]*\)".*/\1/p' "$ROOT/app/src-tauri/tauri.conf.json" | head -n1)"
VERSION="${VERSION:-0.0.0}"

if [[ $build == 1 ]]; then
  (cd "$HERE" && cargo build --release --bin "$BIN")
fi
EXE="$TARGET_DIR/release/$BIN"
[[ -x "$EXE" ]] || { echo "no release binary at $EXE" >&2; exit 1; }

OUT="$TARGET_DIR/release/bundle/macos"
APP="$OUT/$NAME.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$EXE" "$APP/Contents/MacOS/$BIN"
cp "$ROOT/app/src-tauri/icons/icon.icns" "$APP/Contents/Resources/icon.icns"

# Usage descriptions shared with the Tauri app (folder access prompts, local network).
usage_keys="$(plutil -convert xml1 -o - "$ROOT/app/src-tauri/Info.plist" | sed -e '1,/<dict>/d' -e '/<\/dict>/,$d')"

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key>
  <string>en</string>
  <key>CFBundleExecutable</key>
  <string>$BIN</string>
  <key>CFBundleIdentifier</key>
  <string>$BUNDLE_ID</string>
  <key>CFBundleName</key>
  <string>$DISPLAY_NAME</string>
  <key>CFBundleDisplayName</key>
  <string>$DISPLAY_NAME</string>
  <key>CFBundleIconFile</key>
  <string>icon</string>
  <key>CFBundleInfoDictionaryVersion</key>
  <string>6.0</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>CFBundleShortVersionString</key>
  <string>$VERSION</string>
  <key>CFBundleVersion</key>
  <string>$VERSION</string>
  <key>LSApplicationCategoryType</key>
  <string>public.app-category.productivity</string>
  <key>LSMinimumSystemVersion</key>
  <string>$MIN_MACOS</string>
  <key>NSHighResolutionCapable</key>
  <true/>
  <key>NSSupportsAutomaticGraphicsSwitching</key>
  <true/>
  <key>NSPrincipalClass</key>
  <string>NSApplication</string>
  <!-- Folders, disks and (for "Open With") packages. Rank Alternate: listed
       as a choice, never picked on its own; the user makes it the default. -->
  <key>CFBundleDocumentTypes</key>
  <array>
    <dict>
      <key>CFBundleTypeName</key>
      <string>Folder</string>
      <key>CFBundleTypeRole</key>
      <string>Editor</string>
      <key>LSHandlerRank</key>
      <string>Alternate</string>
      <key>LSItemContentTypes</key>
      <array>
        <string>public.folder</string>
      </array>
    </dict>
    <dict>
      <key>CFBundleTypeName</key>
      <string>Volume</string>
      <key>CFBundleTypeRole</key>
      <string>Editor</string>
      <key>LSHandlerRank</key>
      <string>Alternate</string>
      <key>LSItemContentTypes</key>
      <array>
        <string>public.volume</string>
      </array>
    </dict>
    <dict>
      <key>CFBundleTypeName</key>
      <string>Directory</string>
      <key>CFBundleTypeRole</key>
      <string>Viewer</string>
      <key>LSHandlerRank</key>
      <string>Alternate</string>
      <key>LSItemContentTypes</key>
      <array>
        <string>public.directory</string>
      </array>
    </dict>
  </array>
$usage_keys
</dict>
</plist>
PLIST
plutil -lint -s "$APP/Contents/Info.plist"
printf 'APPL????' > "$APP/Contents/PkgInfo"

codesign --force --sign - --timestamp=none "$APP"
codesign --verify --strict "$APP"

LSREGISTER=/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister
if [[ $install == 1 ]]; then
  DEST=/Applications
  [[ -w "$DEST" ]] || { DEST="$HOME/Applications"; mkdir -p "$DEST"; }
  rm -rf "$DEST/$NAME.app"
  cp -R "$APP" "$DEST/"
  APP="$DEST/$NAME.app"
fi
"$LSREGISTER" -f "$APP"

echo "Built $APP ($BUNDLE_ID $VERSION)"
if [[ $install == 1 ]]; then
  echo "Open it, then Settings → General → Default file browser → Make default."
else
  echo "To make it the default file browser, run again with --install and open it from Applications."
fi
