#!/usr/bin/env bash
# Build a double-clickable Syncraft.app and a DMG from target/release/syncraft-app.
set -euo pipefail
cd "$(dirname "$0")/.."

VERSION="${1:?usage: package-macos.sh <version> [arch]}"
ARCH="${2:-$(uname -m)}"
APP="dist/Syncraft.app"
ICONSET="dist/Syncraft.iconset"
ICON_SOURCE="crates/syncraft-app/logo-light.png"

rm -rf "$APP" "$ICONSET"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources" "$ICONSET" dist

cp target/release/syncraft-app "$APP/Contents/MacOS/Syncraft"
chmod +x "$APP/Contents/MacOS/Syncraft"

for size in 16 32 64 128 256 512 1024; do
  sips -z "$size" "$size" "$ICON_SOURCE" --out "$ICONSET/icon-${size}.png" >/dev/null
done
cp "$ICONSET/icon-16.png" "$ICONSET/icon_16x16.png"
cp "$ICONSET/icon-32.png" "$ICONSET/icon_16x16@2x.png"
cp "$ICONSET/icon-32.png" "$ICONSET/icon_32x32.png"
cp "$ICONSET/icon-64.png" "$ICONSET/icon_32x32@2x.png"
cp "$ICONSET/icon-128.png" "$ICONSET/icon_128x128.png"
cp "$ICONSET/icon-256.png" "$ICONSET/icon_128x128@2x.png"
cp "$ICONSET/icon-256.png" "$ICONSET/icon_256x256.png"
cp "$ICONSET/icon-512.png" "$ICONSET/icon_256x256@2x.png"
cp "$ICONSET/icon-512.png" "$ICONSET/icon_512x512.png"
cp "$ICONSET/icon-1024.png" "$ICONSET/icon_512x512@2x.png"
rm -f "$ICONSET"/icon-[0-9]*.png
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/Syncraft.icns"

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
rm -rf "$APP" "$ICONSET"
echo "dist/Syncraft-${VERSION}-macos-${ARCH}.dmg"
