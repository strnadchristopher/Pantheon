#!/usr/bin/env bash
# Draws a small GPU chip badge on the Pantheon icon, so the GPUI build is
# distinguishable from the stock Hermes icon in the taskbar.
set -euo pipefail
cd "$(dirname "$0")/.."
src=assets/brand/icon.png
out=assets/brand; mkdir -p "$out"
magick "$src" -resize 512x512 \
  \( -size 512x512 xc:none -fill '#0c0f10' -draw 'roundrectangle 292,292 500,500 28,28' \
     -fill '#f4f2ec' -draw 'roundrectangle 330,330 462,462 14,14' \
     -fill '#0c0f10' -draw 'rectangle 362,362 430,430' \
     -stroke '#f4f2ec' -strokewidth 10 \
     -draw 'line 352,300 352,322' -draw 'line 396,300 396,322' -draw 'line 440,300 440,322' \
     -draw 'line 352,470 352,492' -draw 'line 396,470 396,492' -draw 'line 440,470 440,492' \
     -draw 'line 300,352 322,352' -draw 'line 300,396 322,396' -draw 'line 300,440 322,440' \
     -draw 'line 470,352 492,352' -draw 'line 470,396 492,396' -draw 'line 470,440 492,440' \) \
  -composite "$out/pantheon-gpui.png"
magick "$out/pantheon-gpui.png" -define icon:auto-resize=256,64,48,32,16 "$out/pantheon-gpui.ico"
