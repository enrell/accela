#!/usr/bin/env bash
# Regenerate every raster icon from assets/icon.svg and assets/icon-small.svg.
#
# The outputs are committed, so this only has to run after an SVG changes.
# Needs rsvg-convert (librsvg2-bin) and ImageMagick (6 or 7).
set -euo pipefail
cd "$(dirname "$0")/../assets"

magick=$(command -v magick || command -v convert) || { echo "ImageMagick not found" >&2; exit 1; }
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

# Up to 40 px the drawing fitted to the pixel grid is sharper than the full one scaled down.
render() { # <size> <output.png>
    local src=icon.svg
    (($1 <= 40)) && src=icon-small.svg
    rsvg-convert -w "$1" -h "$1" "$src" -o "$2"
}

for s in 16 24 32 48 64 128 256 512; do
    dir=icons/hicolor/${s}x$s/apps
    mkdir -p "$dir"
    render "$s" "$dir/accela.png"
done
install -Dm644 icon.svg icons/hicolor/scalable/apps/accela.svg

# Windows picks an entry by DPI: 16/20/24/32 are the title bar and 24/32/40/48 the taskbar at
# 100-200 %. ImageMagick stores the 256 px entry as PNG and the others as 32-bit bitmaps, the
# layout every Windows version reads.
entries=()
for s in 16 20 24 32 40 48 64 128 256; do
    render "$s" "$tmp/$s.png"
    entries+=("$tmp/$s.png")
done
"$magick" "${entries[@]}" accela.ico
