#!/usr/bin/env bash
# Build Funnel for Linux and package it (zip + tar.gz).
#
#   ./scripts/build-linux.sh   → dist/Funnel-<version>-linux-<arch>.zip
#                              → dist/Funnel-<version>-linux-<arch>.tar.gz
#
# By default, builds for the host architecture (e.g. x86_64 -> linux-x64,
# aarch64 -> linux-arm64). A specific Rust target can also be specified:
#   TARGET=x86_64-unknown-linux-gnu ./scripts/build-linux.sh
set -euo pipefail

cd "$(dirname "$0")/.."
VERSION=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)

ARCH=$(uname -m)
case "$ARCH" in
  x86_64|amd64)
    DEFAULT_TARGET="x86_64-unknown-linux-gnu"
    ARCH_LABEL="x64"
    ;;
  aarch64|arm64)
    DEFAULT_TARGET="aarch64-unknown-linux-gnu"
    ARCH_LABEL="arm64"
    ;;
  *)
    DEFAULT_TARGET=""
    ARCH_LABEL="$ARCH"
    ;;
esac

TARGET="${TARGET:-$DEFAULT_TARGET}"
if [ -n "$TARGET" ]; then
  case "$TARGET" in
    *x86_64*) ARCH_LABEL="x64" ;;
    *aarch64*) ARCH_LABEL="arm64" ;;
  esac
fi

STAGE=dist/linux/Funnel
ZIP="dist/Funnel-$VERSION-linux-$ARCH_LABEL.zip"
TAR="dist/Funnel-$VERSION-linux-$ARCH_LABEL.tar.gz"

echo "› Funnel $VERSION · Linux $ARCH_LABEL"

if [ -n "$TARGET" ]; then
  rustup target add "$TARGET" >/dev/null 2>&1 || true
  cargo build --release -p funnel-desktop --target "$TARGET"
  BIN="target/$TARGET/release/funnel"
else
  cargo build --release -p funnel-desktop
  BIN="target/release/funnel"
fi

echo "› Packaging $ZIP and $TAR"
rm -rf dist/linux "$ZIP" "$TAR"
mkdir -p "$STAGE"

cp "$BIN" "$STAGE/funnel"
chmod +x "$STAGE/funnel"
cp packaging/linux/funnel.desktop "$STAGE/funnel.desktop"
cp packaging/linux/funnel.png "$STAGE/funnel.png"
sed "s/{{VERSION}}/$VERSION/g" packaging/linux/README.txt > "$STAGE/Read me first.txt"

# Create .zip (matches Funnel's built-in updater and release workflow)
(cd dist/linux && zip -qr "../$(basename "$ZIP")" Funnel)

# Create .tar.gz (standard distribution format on Linux)
tar -czf "$TAR" -C dist/linux Funnel

echo
echo "✓ $STAGE/funnel"
echo "✓ $ZIP ($(du -h "$ZIP" | cut -f1))"
echo "✓ $TAR ($(du -h "$TAR" | cut -f1))"

