#!/usr/bin/env bash
# Regenerate the app icons from the mark in crates/funnel-desktop/src/ui/brand.rs:
#   packaging/macos/Funnel.icns   (macOS app bundle)
#   packaging/windows/funnel.ico  (embedded in Funnel.exe)
#   packaging/linux/funnel.png    (Linux desktop icon)
# Needs macOS (iconutil) and Python with Pillow. The results are committed,
# so building the app doesn't need either.
set -euo pipefail
cd "$(dirname "$0")/.."

TMP=$(mktemp -d -t funnel-icons)
trap 'rm -rf -- "$TMP"' EXIT

cargo build -q -p funnel-desktop --features screenshot
FUNNEL_HOME="$TMP/home" FUNNEL_SECRETS=memory FUNNEL_SCREENSHOT="$TMP/shot.png" \
  FUNNEL_SCRIPT="icons:$TMP/png" FUNNEL_WAIT=200 ./target/debug/funnel >/dev/null 2>&1

# macOS: an .iconset with the standard names, then iconutil.
SET="$TMP/Funnel.iconset"
mkdir -p "$SET"
for s in 16 32 128 256 512; do
  cp "$TMP/png/mac-$s.png" "$SET/icon_${s}x${s}.png"
  cp "$TMP/png/mac-$((s * 2)).png" "$SET/icon_${s}x${s}@2x.png"
done
iconutil -c icns "$SET" -o packaging/macos/Funnel.icns

# Windows: one .ico holding each size drawn at that size (crisper than scaling).
python3 - "$TMP/png" packaging/windows/funnel.ico <<'PY'
import sys
from PIL import Image
src, out = sys.argv[1], sys.argv[2]
sizes = [256, 128, 64, 48, 32, 24, 16]
imgs = [Image.open(f"{src}/win-{s}.png") for s in sizes]
imgs[0].save(out, sizes=[(s, s) for s in sizes], append_images=imgs[1:])
PY

# Linux: desktop icon (256x256).
mkdir -p packaging/linux
cp "$TMP/png/win-256.png" packaging/linux/funnel.png

echo "✓ packaging/macos/Funnel.icns"
echo "✓ packaging/windows/funnel.ico"
echo "✓ packaging/linux/funnel.png"
