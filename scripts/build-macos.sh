#!/usr/bin/env bash
# Build Funnel.app for any Mac (Apple Silicon + Intel, macOS 11+) and zip it.
#
#   ./scripts/build-macos.sh          → dist/Funnel.app + dist/Funnel-<version>-macos.zip
#                                       (Funnel/Funnel.app and Funnel/Read me first.txt)
#
# The app is signed ad-hoc (no Apple Developer account needed). On another
# Mac, the first launch needs Privacy & Security › Open Anyway (see "Read me first.txt").
set -euo pipefail

cd "$(dirname "$0")/.."
VERSION=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)
APP=dist/Funnel.app
TARGETS=(aarch64-apple-darwin x86_64-apple-darwin)

echo "› Funnel $VERSION · universal macOS build"
rustup target add "${TARGETS[@]}" >/dev/null

# 11.0 matches LSMinimumSystemVersion in Info.plist.
export MACOSX_DEPLOYMENT_TARGET=11.0
for t in "${TARGETS[@]}"; do
  echo "› cargo build --release ($t)"
  cargo build --release -p funnel-desktop --target "$t"
done

echo "› Assembling $APP"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp packaging/macos/Funnel.icns "$APP/Contents/Resources/Funnel.icns"
lipo -create -output "$APP/Contents/MacOS/funnel" \
  target/aarch64-apple-darwin/release/funnel \
  target/x86_64-apple-darwin/release/funnel
sed "s|<key>CFBundleShortVersionString</key><string>[^<]*</string>|<key>CFBundleShortVersionString</key><string>$VERSION</string>|" \
  packaging/macos/Info.plist > "$APP/Contents/Info.plist"

# Ad-hoc signature: Apple Silicon refuses to run unsigned code at all.
codesign --force --deep --sign - "$APP"
codesign --verify --deep --strict "$APP"

ZIP="dist/Funnel-$VERSION-macos.zip"
STAGE=dist/macos/Funnel
rm -rf "$ZIP" dist/macos
mkdir -p "$STAGE"
# ditto keeps the bundle's permissions and signature intact (cp -R / plain zip can break them).
ditto "$APP" "$STAGE/Funnel.app"
sed "s/{{VERSION}}/$VERSION/g" packaging/macos/README.txt > "$STAGE/Read me first.txt"
codesign --verify --deep --strict "$STAGE/Funnel.app"
# No ._ metadata files: they only clutter the zip on other systems.
ditto -c -k --norsrc --noextattr --keepParent "$STAGE" "$ZIP"

echo
lipo -info "$APP/Contents/MacOS/funnel"
echo "✓ $APP"
echo "✓ $ZIP ($(du -h "$ZIP" | cut -f1)) — copy this to the other Mac"
