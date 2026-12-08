#!/bin/sh
# Builds the Mac app, target/mac/lan-remote.app: it connects to another
# computer, or shares this Mac (then it runs from the menu bar). Zips it
# with the first-run guide as target/mac/lan-remote-mac.zip.
# No admin needed. Run from the repository root:
#   sh macos/make-app.sh              # this Mac's chip only (quick)
#   sh macos/make-app.sh --universal  # Intel + Apple Silicon (for sharing)
#
# Signing: if a "Developer ID Application" certificate is in the keychain,
# the apps are signed with it (hardened runtime). If LANR_NOTARY_PROFILE
# names a notarytool keychain profile, the zip is also notarized by Apple
# and stapled, so it opens on any Mac without warnings. Otherwise the apps
# are signed ad-hoc (fine on this Mac; others must click "Open Anyway").
set -e
cd "$(dirname "$0")/.."
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
OUT=target/mac
rm -rf "$OUT"
mkdir -p "$OUT"

if [ "$1" = "--universal" ]; then
  rustup target add x86_64-apple-darwin aarch64-apple-darwin >/dev/null
  cargo build --release -p lanr-client --target x86_64-apple-darwin
  cargo build --release -p lanr-client --target aarch64-apple-darwin
  lipo -create -output "$OUT/lan-remote" \
    target/x86_64-apple-darwin/release/lan-remote target/aarch64-apple-darwin/release/lan-remote
else
  cargo build --release -p lanr-client
  cp target/release/lan-remote "$OUT/"
fi

APP="$OUT/lan-remote.app"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
mv "$OUT/lan-remote" "$APP/Contents/MacOS/lan-remote"
cp assets/lan-remote.icns "$APP/Contents/Resources/lan-remote.icns"
cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>lan-remote</string>
  <key>CFBundleDisplayName</key><string>lan-remote</string>
  <key>CFBundleIdentifier</key><string>local.lan-remote</string>
  <key>CFBundleExecutable</key><string>lan-remote</string>
  <key>CFBundleIconFile</key><string>lan-remote</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$VERSION</string>
  <key>CFBundleVersion</key><string>$VERSION</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <!-- Starts as a menu-bar app; the start window and the viewer turn the
       Dock icon on while they are open. A Dock app turned into a menu-bar
       app later can't reliably show its menus and windows. -->
  <key>LSUIElement</key><true/>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST

ID=$(security find-identity -v -p codesigning 2>/dev/null \
  | sed -n 's/.*"\(Developer ID Application: [^"]*\)".*/\1/p' | head -1)
if [ -n "$ID" ]; then
  codesign --force --options runtime --timestamp --sign "$ID" "$APP"
else
  codesign --force --sign - "$APP"
fi
if [ -n "$ID" ]; then
  echo "Signed with: $ID"
else
  echo "No Developer ID certificate found: signed ad-hoc (other Macs will warn)."
fi

cp macos/FIRST-RUN.txt "$OUT/"
(cd "$OUT" && zip -qry lan-remote-mac.zip lan-remote.app FIRST-RUN.txt)

if [ -n "$ID" ] && [ -n "$LANR_NOTARY_PROFILE" ]; then
  echo "Sending to Apple for notarization (a few minutes)..."
  xcrun notarytool submit "$OUT/lan-remote-mac.zip" \
    --keychain-profile "$LANR_NOTARY_PROFILE" --wait
  xcrun stapler staple "$APP"
  rm "$OUT/lan-remote-mac.zip"
  (cd "$OUT" && zip -qry lan-remote-mac.zip lan-remote.app FIRST-RUN.txt)
  echo "Notarized."
fi
echo "Built: $OUT/lan-remote.app, $OUT/lan-remote-mac.zip"
