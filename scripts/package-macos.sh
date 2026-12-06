#!/usr/bin/env bash
# Build a double-clickable Syncraft.app and a DMG from target/release/syncraft-app.
set -euo pipefail
cd "$(dirname "$0")/.."

VERSION="${1:?usage: package-macos.sh <version> [arch]}"
ARCH="${2:-$(uname -m)}"
APP="dist/Syncraft.app"
# The app icon ships prebuilt in the repo: reuse it instead of regenerating it from a PNG.
ICON_SOURCE="crates/syncraft-app/logo/icon-dark/macos/AppIcon.icns"

if [[ ! -f "$ICON_SOURCE" ]]; then
  echo "package-macos.sh: missing app icon at $ICON_SOURCE" >&2
  exit 1
fi

rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources" dist

cp target/release/syncraft-app "$APP/Contents/MacOS/Syncraft"
chmod +x "$APP/Contents/MacOS/Syncraft"
cp "$ICON_SOURCE" "$APP/Contents/Resources/Syncraft.icns"

VERSION_NO_V="${VERSION#v}"
cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDisplayName</key><string>Syncraft</string>
  <key>CFBundleName</key><string>Syncraft</string>
  <key>CFBundleIdentifier</key><string>app.syncraft.desktop</string>
  <key>CFBundleVersion</key><string>${VERSION_NO_V}</string>
  <key>CFBundleShortVersionString</key><string>${VERSION_NO_V}</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleExecutable</key><string>Syncraft</string>
  <key>CFBundleIconFile</key><string>Syncraft</string>
  <key>LSMinimumSystemVersion</key><string>12.0</string>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST

codesign --force --deep --sign - "$APP" >/dev/null 2>&1 || true
hdiutil create -volname "Syncraft" -srcfolder "$APP" -ov -format UDZO \
  "dist/Syncraft-${VERSION}-macos-${ARCH}.dmg" >/dev/null
rm -rf "$APP"
echo "dist/Syncraft-${VERSION}-macos-${ARCH}.dmg"
