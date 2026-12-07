#!/usr/bin/env bash
# Build target/release/zipix.app with its icon.
#   scripts/bundle-macos.sh
# Set CARGO_BUILD_TARGET (e.g. x86_64-apple-darwin) to build for another Mac;
# the app then lands in target/<target>/release/zipix.app.
# Regenerate the icon artwork first with:
#   cargo run --release --example icon -- assets/icon.png
set -euo pipefail
cd "$(dirname "$0")/.."

# 1. assets/icon.png -> assets/zipix.icns (all sizes macOS expects).
iconset=target/zipix.iconset
rm -rf "$iconset"
mkdir -p "$iconset"
for s in 16 32 128 256 512; do
  sips -z "$s" "$s" assets/icon.png --out "$iconset/icon_${s}x${s}.png" >/dev/null
  sips -z $((s * 2)) $((s * 2)) assets/icon.png --out "$iconset/icon_${s}x${s}@2x.png" >/dev/null
done
iconutil -c icns "$iconset" -o assets/zipix.icns

# 2. Release binary.
cargo build --release

# 3. The .app bundle.
release=target/${CARGO_BUILD_TARGET:+$CARGO_BUILD_TARGET/}release
app=$release/zipix.app
version=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$release/zipix" "$app/Contents/MacOS/zipix"
cp assets/zipix.icns "$app/Contents/Resources/zipix.icns"
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>zipix</string>
  <key>CFBundleDisplayName</key><string>zipix</string>
  <key>CFBundleIdentifier</key><string>dev.zipix.app</string>
  <key>CFBundleExecutable</key><string>zipix</string>
  <key>CFBundleIconFile</key><string>zipix</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>${version}</string>
  <key>CFBundleVersion</key><string>${version}</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>CFBundleDocumentTypes</key>
  <array>
    <dict>
      <key>CFBundleTypeName</key><string>Image</string>
      <key>CFBundleTypeRole</key><string>Editor</string>
      <!-- Listed in "Open With" without becoming the default app. -->
      <key>LSHandlerRank</key><string>Alternate</string>
      <key>LSItemContentTypes</key>
      <array>
        <string>public.jpeg</string>
        <string>public.png</string>
        <string>org.webmproject.webp</string>
        <string>com.compuserve.gif</string>
        <string>com.microsoft.bmp</string>
      </array>
    </dict>
  </array>
</dict>
</plist>
PLIST

# Let Finder know about the app (and its "Open With" entries) right away.
lsregister=/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister
[ -x "$lsregister" ] && "$lsregister" -f "$app"

echo "Built $app"
