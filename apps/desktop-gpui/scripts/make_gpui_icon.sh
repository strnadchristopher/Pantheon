#!/usr/bin/env bash
# Run scripts/generate_icons.py first to refresh the shared Home eye.
set -euo pipefail
cd "$(dirname "$0")/../assets/brand"
magick icon.png -resize 512x512 -strip PNG32:pantheon-gpui.png
magick pantheon-gpui.png -define icon:auto-resize=256,64,48,32,16 pantheon-gpui.ico
magick ../../../../website/static/img/logo.png -gravity center -extent 1799x1799 -resize 64x64 -strip PNG32:pantheon-ink.png
magick pantheon-ink.png -channel RGB -negate +channel -strip PNG32:pantheon-light.png
magick pantheon-ink.png -resize 24x24 -strip PNG32:tray-ink.png
magick icon.png -resize 64x64 -strip PNG32:pantheon-mark.png
for tone in light dark; do
  magick "pantheon-wordmark-on-$tone-master.png" -resize x56 -strip "pantheon-wordmark-on-$tone.png"
done
