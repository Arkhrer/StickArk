#!/usr/bin/env bash
# Makes the other versions of the icon after a change in assets/icon.svg.
# Needs rsvg-convert and ImageMagick.
set -euo pipefail
cd "$(dirname "$0")/../assets"
sizes=$(mktemp -d)
trap 'rm -r "$sizes"' EXIT

rsvg-convert --width 256 icon.svg --output icon.png # the windows
for size in 16 24 32 48 64 256; do
    rsvg-convert --width $size icon.svg --output "$sizes/$size.png"
done
magick "$sizes"/{16,24,32,48,64,256}.png icon.ico # the .exe
