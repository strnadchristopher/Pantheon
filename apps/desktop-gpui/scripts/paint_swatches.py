"""Generate and measure the control-free Portal background swatches."""
import argparse
from collections import Counter
import json
from pathlib import Path
import subprocess
import tempfile

from frame_capture import CaptureError, png_format, screenshot
from parity_driver import X11, Unavailable, eventually

CELL_WIDTH, CELL_HEIGHT = 272, 160
VIEWPORT = (4 * CELL_WIDTH, 2 * CELL_HEIGHT)


def reference_html(source, path):
    source = source.resolve(strict=True)
    styles = (
        "app/redesign/tokens/raw.css",
        "app/redesign/tokens/color.css",
        "app/redesign/portal-artwork.css",
        "app/chat/sidebar/portal/portal-sidebar.css",
    )
    # The shipped CSS has its asset URLs rebased by Vite. Rebase them here
    # too: file:// custom-property URLs must not point into the fixture dir.
    artwork = source / styles[2]
    prefix = (source / 'assets').as_uri() + '/'
    bundled_artwork = path.with_name('portal-artwork-rebased.css')
    bundled_artwork.write_text(artwork.read_text().replace("url('../../assets/", "url('" + prefix))
    sheets = [bundled_artwork if css == styles[2] else (source / css).resolve(strict=True) for css in styles]
    links = ''.join(f'<link rel="stylesheet" href="{sheet.as_uri()}">' for sheet in sheets)
    theme = '<html data-shell="portal" data-artwork-dark="none" data-artwork-light="none"'
    # Put the two themes in separate documents so the real :root selectors resolve.
    for mode in ("dark", "light"):
        path.with_name(f"{mode}.html").write_text(f"""<!doctype html>
{theme} class="{mode}"><meta charset="utf-8">{links}
<style>
  html, body {{ margin: 0; overflow: hidden; }}
  [data-contrib-shell] {{ display: flex; }}
  [data-contrib-shell] > div {{ width: {CELL_WIDTH}px; height: {CELL_HEIGHT}px; }}
  .veil {{ --artwork-panel-noise: linear-gradient(transparent); }}
  .control {{ display: flex; background: black; }}
  .control div {{ width: 50%; background: rgb(255 255 255 / 50%); }}
  .control div + div {{ background: #808080; }}
</style>
<div data-contrib-shell>
  <div></div><div class="portal-sidebar veil"></div><div class="portal-sidebar"></div>
  <div class="control"><div></div><div></div></div>
</div>
""", encoding="utf-8")
    width, height = VIEWPORT
    path.write_text(f"""<!doctype html>
<meta charset="utf-8">
<style>body {{margin:0}} iframe {{display:block;border:0}}</style>
<iframe src="dark.html" width="{width}" height="{height // 2}"></iframe>
<iframe src="light.html" width="{width}" height="{height // 2}"></iframe>
""", encoding="utf-8")


def native_capture(binary, output, compositor):
    x11 = X11()
    try:
        with subprocess.Popen([str(binary.resolve(strict=True)), "--paint-swatches"]) as app:
            try:
                window = eventually(lambda: x11.find(app.pid, "Hermes · Paint swatches"),
                                    bool, "paint swatches window did not open")
                x11.resize(window, *VIEWPORT)
                geometry = lambda: x11.client_geometry(window)
                with tempfile.TemporaryDirectory(dir=output) as temp:
                    for name, argv in [("x11", None), ("compositor", compositor)]:
                        if name == "compositor" and not argv:
                            continue
                        path = Path(temp) / f"{name}.png"
                        previous = None

                        def stable_capture():
                            nonlocal previous
                            try:
                                screenshot(path, VIEWPORT, window, geometry, argv)
                                pixels = read_rgba(path)
                            except (CaptureError, subprocess.SubprocessError, ValueError) as error:
                                return str(error)
                            same = pixels == previous
                            previous = pixels
                            return same

                        try:
                            eventually(stable_capture, lambda result: result is True,
                                       f"no stable {name} swatches", seconds=4)
                        except Unavailable as error:
                            if name == "x11" and compositor:
                                print(error)
                                continue
                            raise
                        path.rename(output / f"{name}.png")
            finally:
                app.terminate()
                app.wait(timeout=5)
    finally:
        x11.close()


def read_rgba(path):
    size, depth, mode = png_format(path.read_bytes())
    if size != VIEWPORT or depth != 8 or mode not in (2, 6):
        raise ValueError(f"{path} must be an RGB8 or RGBA8 {VIEWPORT[0]}x{VIEWPORT[1]} PNG")
    pixels = subprocess.check_output(["magick", str(path), "-depth", "8", "RGBA:-"], timeout=10)
    if len(pixels) != size[0] * size[1] * 4 or set(pixels[3::4]) != {255}:
        raise ValueError(f"{path} must have the expected pixel count and opaque alpha")
    return pixels


def sample(pixels, left, top, width=128, height=128):
    rows = (4 * (y * VIEWPORT[0] + left) for y in range(top, top + height))
    return [tuple(pixels[i:i + 3]) for row in rows for i in range(row, row + 4 * width, 4)]


def mean_delta(patch, baseline):
    return [sum(a[channel] - b[channel] for a, b in zip(patch, baseline)) / len(patch)
            for channel in range(3)]


def measurements(pixels, reference):
    result = {}
    for row, theme in enumerate(("dark", "light")):
        top = row * CELL_HEIGHT + 4
        swatches = {}
        for left, name in ((4, "canvas"), (CELL_WIDTH + 4, "veil"), (2 * CELL_WIDTH + 4, "grain"),
                           (3 * CELL_WIDTH + 4, "half_white_on_black"),
                           (3 * CELL_WIDTH + CELL_WIDTH // 2 + 4, "opaque_gray")):
            patch = sample(pixels, left, top, width=120)
            center = sample(pixels, left + 64, top + 64, 1, 1)[0]
            measurement = {"center_rgb": center, "common_rgb": Counter(patch).most_common(4)}
            if name in ("veil", "grain"):
                underlay = sample(pixels, left - CELL_WIDTH, top, width=120)
                measurement["mean_layer_delta_rgb"] = mean_delta(patch, underlay)
            if name == "grain":
                repeated = sample(pixels, left + 128, top, width=120)
                measurement["repeat_128_changed"] = sum(a != b for a, b in zip(patch, repeated))
            if reference is not None:
                expected = sample(reference, left, top, width=120)
                measurement["changed"] = sum(a != b for a, b in zip(patch, expected))
                measurement["mean_signed_rgb"] = mean_delta(patch, expected)
            swatches[name] = measurement
        result[theme] = swatches
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    reference = commands.add_parser("reference")
    reference.add_argument("desktop_src", type=Path)
    reference.add_argument("output_dir", type=Path)
    capture = commands.add_parser("native")
    capture.add_argument("binary", type=Path)
    capture.add_argument("output_dir", type=Path)
    capture.add_argument("--compositor", nargs=argparse.REMAINDER, help="full-output PNG command")
    report = commands.add_parser("measure")
    report.add_argument("--reference", type=Path)
    report.add_argument("captures", nargs="+", type=Path)
    args = parser.parse_args()
    if args.command == "reference":
        args.output_dir.mkdir()
        reference_html(args.desktop_src, args.output_dir / "swatches.html")
    elif args.command == "native":
        args.output_dir.mkdir()
        native_capture(args.binary, args.output_dir, args.compositor)
    else:
        baseline = read_rgba(args.reference) if args.reference else None
        print(json.dumps({str(path): measurements(read_rgba(path), baseline)
                          for path in args.captures}, indent=2))


if __name__ == "__main__":
    main()
