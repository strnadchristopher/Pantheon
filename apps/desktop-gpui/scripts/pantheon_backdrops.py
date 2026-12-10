"""Derive the window backdrops the native app ships from Pantheon's paintings.

Reads assets/pantheon/<name>.webp at the repository root and writes, under
apps/desktop-gpui/assets/backdrops/:

  <name>.webp        1280px on the long edge, softened (Gaussian blur), for
                     the full-window background. Blurring here keeps the
                     app's frame cost to one image quad, and a soft image
                     upscales cleanly on wide or HiDPI windows.
  <name>-thumb.webp  240x150 (2x of the 120x75 Settings tile), cover-cropped
                     and sharp, for the Background picker.

Needs Pillow with WebP. Run after changing a painting:

    python apps/desktop-gpui/scripts/pantheon_backdrops.py
"""
from pathlib import Path
import sys

from PIL import Image, ImageFilter, ImageOps

ROOT = Path(__file__).resolve().parents[3]
SOURCE = ROOT / "assets" / "pantheon"
OUT = ROOT / "apps" / "desktop-gpui" / "assets" / "backdrops"
NAMES = ("hero", "conclave", "liveness", "janitor", "talk-like-me", "measured")
LONG_EDGE = 1280
BLUR = 3.0
THUMB = (240, 150)
# The hero painting carries its typeset title; behind the UI it would compete
# with real text, so the backdrop (and its preview) starts below it.
CROPS = {"hero": (0, 300, 1600, 900)}


def main():
    OUT.mkdir(parents=True, exist_ok=True)
    total = 0
    for name in NAMES:
        art = Image.open(SOURCE / f"{name}.webp").convert("RGB")
        if name in CROPS:
            art = art.crop(CROPS[name])
        scale = LONG_EDGE / max(art.size)
        backdrop = art.resize((round(art.width * scale), round(art.height * scale)), Image.LANCZOS)
        backdrop = backdrop.filter(ImageFilter.GaussianBlur(BLUR))
        backdrop.save(OUT / f"{name}.webp", "WEBP", quality=70, method=6)
        thumb = ImageOps.fit(art, THUMB, Image.LANCZOS, centering=(0.5, 0.45))
        thumb.save(OUT / f"{name}-thumb.webp", "WEBP", quality=82, method=6)
        total += (OUT / f"{name}.webp").stat().st_size + (OUT / f"{name}-thumb.webp").stat().st_size
    print(f"{len(NAMES)} backdrops, {total / 1024:.0f} KiB", file=sys.stderr)


if __name__ == "__main__":
    main()
