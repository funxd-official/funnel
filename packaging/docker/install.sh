#!/bin/sh
# Funnel installers from Docker Hub.
#
#   docker run --rm -v "$PWD:/out" <repo>:stable           # both installers into this folder
#   docker run --rm -v "$PWD:/out" <repo>:stable macos     # only the Mac zip
#   docker run --rm -v "$PWD:/out" <repo>:beta windows     # only the Windows zip (Beta)
#   docker run --rm <repo>:stable list                     # what this image holds
set -eu

FILES="${FUNNEL_FILES:-/funnel}"
OUT="${FUNNEL_OUT:-/out}"
WHAT="${1:-all}"

show_help() {
    echo "Funnel ${FUNNEL_VERSION:-?} (${FUNNEL_CHANNEL:-stable})"
    echo
    echo "Copy the installers into the current folder:"
    echo "  docker run --rm -v \"\$PWD:/out\" <image> [macos|windows|all]"
    echo
    echo "In this image:"
    ls -1 "$FILES"
}

case "$WHAT" in
    list | help | -h | --help)
        show_help
        exit 0
        ;;
    all) PATTERN="*" ;;
    mac | macos) PATTERN="*-macos.zip" ;;
    win | windows) PATTERN="*-windows-x64.zip" ;;
    *)
        echo "Unknown choice: $WHAT (use macos, windows or all)" >&2
        exit 2
        ;;
esac

# Without a folder mounted at /out there is nowhere to copy to.
if ! [ -d "$OUT" ] || ! touch "$OUT/.funnel-write-test" 2>/dev/null; then
    echo "Mount a folder at /out to receive the installers." >&2
    echo >&2
    show_help >&2
    exit 1
fi
rm -f "$OUT/.funnel-write-test"

copied=0
for f in "$FILES"/$PATTERN; do
    [ -f "$f" ] || continue
    cp "$f" "$OUT/"
    echo "  $(basename "$f")"
    copied=$((copied + 1))
done
if [ "$copied" -eq 0 ]; then
    echo "No installer matches \"$WHAT\" in this image." >&2
    exit 1
fi
echo
echo "Funnel ${FUNNEL_VERSION:-?} (${FUNNEL_CHANNEL:-stable}): $copied file(s) copied."
echo "Mac: unzip, move Funnel.app to Applications. Windows: unzip, run Funnel.exe."
echo "See \"Read me first.txt\" inside each zip for the first launch."
