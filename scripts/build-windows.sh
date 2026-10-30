#!/usr/bin/env bash
# Build Funnel for Windows (x64) from macOS or Linux and zip it, like build-macos.sh.
#
#   ./scripts/build-windows.sh   → dist/Funnel-<version>-windows-x64.zip
#
# Cross-compiles with the MinGW-w64 toolchain (`brew install mingw-w64` on
# macOS, `apt install mingw-w64` on Debian/Ubuntu). On Windows itself use
# scripts/build-windows.ps1 instead.
set -euo pipefail

cd "$(dirname "$0")/.."
VERSION=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)
TARGET=x86_64-pc-windows-gnu
STAGE=dist/windows/Funnel
ZIP="dist/Funnel-$VERSION-windows-x64.zip"

if ! command -v x86_64-w64-mingw32-gcc >/dev/null; then
  echo "MinGW-w64 is needed to build for Windows from here:" >&2
  echo "  macOS:  brew install mingw-w64" >&2
  echo "  Linux:  sudo apt install mingw-w64" >&2
  exit 1
fi

echo "› Funnel $VERSION · Windows x64"
rustup target add "$TARGET" >/dev/null
cargo build --release -p funnel-desktop --target "$TARGET"

echo "› Packaging $ZIP"
rm -rf dist/windows "$ZIP"
mkdir -p "$STAGE"
cp "target/$TARGET/release/funnel.exe" "$STAGE/Funnel.exe"
sed "s/{{VERSION}}/$VERSION/g" packaging/windows/README.txt > "$STAGE/Read me first.txt"
(cd dist/windows && zip -qr "../$(basename "$ZIP")" Funnel)

echo
echo "✓ $ZIP ($(du -h "$ZIP" | cut -f1)) — unzip on Windows 10/11 and run Funnel.exe"
