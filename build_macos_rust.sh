#!/usr/bin/env bash
# Build the Rust app as dist/rust/AetherHE.app (ad-hoc signed, this Mac's architecture).
#   ./build_macos_rust.sh
#   CODESIGN_IDENTITY="Developer ID Application: ..." ./build_macos_rust.sh
# The Python app's build is build_macos.sh. Bundled files: the same list as installer-rust.iss.
set -euo pipefail
cd "$(dirname "$0")"

BUNDLE_ID="io.github.mrwhosnexus.AetherHE"
APP="dist/rust/AetherHE.app"
C="$APP/Contents"

cargo build --locked --release --manifest-path rust/Cargo.toml -p aether-app
VERSION="$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' rust/Cargo.toml)"
[ -n "$VERSION" ] || { echo "error: no version in rust/Cargo.toml" >&2; exit 1; }

rm -rf "$APP"
mkdir -p "$C/MacOS" "$C/Resources/ui/layouts" "$C/Resources/data" "$C/Resources/legal"
cp rust/target/release/aether-he "$C/MacOS/AetherHE"
cp ui/index_runtime.html ui/tray_panel.html ui/keymap.json "$C/Resources/ui/"
cp ui/layouts/*.json "$C/Resources/ui/layouts/"
cp -R ui/assets "$C/Resources/ui/assets"
cp data/board_registry.json "$C/Resources/data/"
cp LICENSE NOTICE.md PRIVACY.md AI_DISCLOSURE.md THIRD_PARTY_NOTICES.md "$C/Resources/legal/"

SET="$(mktemp -d "${TMPDIR:-/tmp}/aetherhe.XXXXXX")/AetherHE.iconset"
mkdir -p "$SET"
for size in 16 32 128 256 512; do
  sips -z $size $size packaging/macos/icon.png --out "$SET/icon_${size}x${size}.png" >/dev/null
  sips -z $((size*2)) $((size*2)) packaging/macos/icon.png --out "$SET/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$SET" -o "$C/Resources/AetherHE.icns"
rm -rf "$(dirname "$SET")"

cat > "$C/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key><string>$BUNDLE_ID</string>
  <key>CFBundleName</key><string>AETHER HE</string>
  <key>CFBundleDisplayName</key><string>AETHER HE</string>
  <key>CFBundleExecutable</key><string>AetherHE</string>
  <key>CFBundleIconFile</key><string>AetherHE</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
  <key>CFBundleShortVersionString</key><string>$VERSION</string>
  <key>CFBundleVersion</key><string>$VERSION</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.utilities</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSAudioCaptureUsageDescription</key><string>AETHER HE listens to the sound your Mac plays so the keyboard lights can follow the music. The sound is not recorded, and the microphone is not used.</string>
</dict>
</plist>
PLIST
plutil -lint "$C/Info.plist" >/dev/null

codesign --force --timestamp=none -s "${CODESIGN_IDENTITY:--}" -i "$BUNDLE_ID" "$APP"
codesign --verify --deep --strict "$APP"
echo "built $APP ($VERSION)"
