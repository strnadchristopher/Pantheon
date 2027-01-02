"""Pantheon's own 16px line icon set, as source.

Writes one SVG per icon to apps/desktop-gpui/assets/icons/pantheon/ (or OUTDIR):
16x16 viewBox, 1.5 stroke, round caps and joins, currentColor, no fills unless
the shape needs one. The Rust side embeds the files (src/icons.rs); add a name
there too when you add one here.

    python scripts/pantheon_icons.py [OUTDIR]
"""
import math
import sys
from pathlib import Path

HEAD = ('<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" '
        'fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round">')


def f(v):
    s = f"{v:.2f}".rstrip("0").rstrip(".")
    return "0" if s == "-0" else s


def gear():
    # Eight flat teeth on a 5.0 root circle and a 2.0 hub: a cog at a glance.
    cx = cy = 8.0
    root, tip = 5.0, 6.75
    teeth = 8
    base_half, top_half = math.radians(13), math.radians(8)
    parts = []
    for i in range(teeth):
        a = math.radians(i * 360 / teeth - 90)
        pts = [(root, a - base_half), (tip, a - top_half), (tip, a + top_half), (root, a + base_half)]
        xy = [(cx + r * math.cos(t), cy + r * math.sin(t)) for r, t in pts]
        if i == 0:
            parts.append(f"M{f(xy[0][0])} {f(xy[0][1])}")
        else:
            parts.append(f"A{f(root)} {f(root)} 0 0 1 {f(xy[0][0])} {f(xy[0][1])}")
        parts += [f"L{f(x)} {f(y)}" for x, y in xy[1:]]
    a0 = math.radians(-90) - base_half
    parts.append(f"A{f(root)} {f(root)} 0 0 1 {f(cx + root * math.cos(a0))} {f(cy + root * math.sin(a0))}Z")
    return f'<path d="{"".join(parts)}"/><circle cx="8" cy="8" r="2"/>'


def ticks(cx, cy, r_in, r_out, n=4, start=-90):
    out = []
    for i in range(n):
        a = math.radians(start + i * 360 / n)
        out.append(f"M{f(cx + r_in * math.cos(a))} {f(cy + r_in * math.sin(a))}"
                   f"L{f(cx + r_out * math.cos(a))} {f(cy + r_out * math.sin(a))}")
    return "".join(out)


# A pushpin: cap, tapered body, needle.
PIN = '<path d="M5.75 2.25h4.5M6.75 2.25v3.5L4.5 9.25h7L9.25 5.75v-3.5M8 9.25v4.5"/>'
FRAME = '<rect x="2" y="2.5" width="12" height="11" rx="2"/>'

ICONS = {
    # Shell
    "message": '<path d="M4 2.75h8a2 2 0 0 1 2 2v5a2 2 0 0 1-2 2H8.25L5 14v-2.25H4a2 2 0 0 1-2-2v-5a2 2 0 0 1 2-2z"/>'
               '<path d="M5.25 6h5.5M5.25 8.5h3"/>',
    "settings": gear(),
    "search": '<circle cx="7" cy="7" r="4.5"/><path d="M10.4 10.4l3.35 3.35"/><path d="M5 6.25a2.25 2.25 0 0 1 1.5-1.5"/>',
    "plus": '<path d="M8 3v10M3 8h10"/>',
    "minus": '<path d="M3 8h10"/>',
    "close": '<path d="M4 4l8 8M12 4l-8 8"/>',
    "chevron-down": '<path d="M4 6l4 4 4-4"/>',
    "chevron-up": '<path d="M4 10l4-4 4 4"/>',
    "chevron-left": '<path d="M10 4L6 8l4 4"/>',
    "chevron-right": '<path d="M6 4l4 4-4 4"/>',
    "arrow-up": '<path d="M8 13.25V3M4 7l4-4 4 4"/>',
    "arrow-down": '<path d="M8 2.75V13M4 9l4 4 4-4"/>',
    "enter": '<path d="M13 2.75v4.5a2 2 0 0 1-2 2H3.25"/><path d="M6.25 6.25l-3 3 3 3"/>',
    "archive": '<rect x="2" y="2.5" width="12" height="3.5" rx="1"/><path d="M3 6v6.5a1 1 0 0 0 1 1h8a1 1 0 0 0 1-1V6"/><path d="M6.5 9h3"/>',
    "pin": PIN,
    "unpin": PIN + '<path d="M2.5 2.5l11 11"/>',
    "monitor": '<rect x="2" y="2.75" width="12" height="8.5" rx="1.5"/><path d="M6 13.75h4M8 11.25v2.5"/>',
    "keyboard": '<rect x="1.75" y="4" width="12.5" height="8" rx="1.5"/><path d="M4.5 6.75h.01M7 6.75h.01M9.5 6.75h.01M12 6.75h.01M5.5 9.5h5"/>',
    "unarchive": '<rect x="2" y="2.5" width="12" height="3.5" rx="1"/><path d="M3 6v6.5a1 1 0 0 0 1 1h8a1 1 0 0 0 1-1V6"/><path d="M8 11.5V8.5M6.5 10L8 8.5 9.5 10"/>',
    "download": '<path d="M8 2.25v8M4.75 7L8 10.25 11.25 7"/><path d="M2.75 13.25h10.5"/>',
    "bell": '<path d="M4 11.25V7a4 4 0 0 1 8 0v4.25l1.25 1.25H2.75z"/><path d="M6.75 14.25h2.5"/>',
    "folder": '<path d="M2 4.25a1.25 1.25 0 0 1 1.25-1.25h3l1.5 1.75h5a1.25 1.25 0 0 1 1.25 1.25v6.25a1.25 1.25 0 0 1-1.25 1.25h-9.5A1.25 1.25 0 0 1 2 12.25z"/>',
    "file": '<path d="M9.25 1.75H4.5A1.25 1.25 0 0 0 3.25 3v10a1.25 1.25 0 0 0 1.25 1.25h7A1.25 1.25 0 0 0 12.75 13V5.25z"/><path d="M9.25 1.75v3.5h3.5"/>',
    "image": '<rect x="2" y="2.5" width="12" height="11" rx="2"/><circle cx="5.75" cy="6.25" r="1.25"/><path d="M14 10.5l-3.25-3.25L4 13.5"/>',
    # Time: the duration clock is an astrolabe face with four engraved ticks.
    "clock": f'<circle cx="8" cy="8" r="6.25"/><path d="{ticks(8, 8, 5.1, 4.6)}"/><path d="M8 5.25V8l2 1.5"/>',
    "timer": '<circle cx="8" cy="9" r="5.25"/><path d="M8 9V6.5M6.5 1.75h3M8 1.75v2M12 4.75l.9-.9"/>',
    "plug": '<path d="M5.75 1.75v3M10.25 1.75v3"/><path d="M3.75 4.75h8.5V7a4.25 4.25 0 0 1-8.5 0z"/><path d="M8 11.25v3"/>',
    "chart": '<path d="M2.75 13.25h10.5"/><path d="M4.75 10.5V8M8 10.5V3.5M11.25 10.5V6"/>',
    # An agent is a lantern-headed automaton: a head, an antenna, one watching eye.
    "agent": '<rect x="2.75" y="5.25" width="10.5" height="8.25" rx="2.25"/><path d="M8 5.25V2.75"/>'
             '<circle cx="8" cy="2.25" r=".5"/><path d="M5.25 9.25a3 1.75 0 0 0 5.5 0a3 1.75 0 0 0-5.5 0z"/>'
             '<circle cx="8" cy="9.25" r=".4" fill="currentColor"/>',
    "capabilities": '<circle cx="6" cy="6" r="3.75"/><rect x="7.75" y="7.75" width="6" height="6" rx="1"/>',
    "mic": '<rect x="5.75" y="1.75" width="4.5" height="7.5" rx="2.25"/><path d="M3.5 7.5a4.5 4.5 0 0 0 9 0M8 12v2.25"/>',
    "zap": '<path d="M9.25 1.75L3.5 9h4.25l-1 5.25L12.5 7H8.25z"/>',
    "tool": '<path d="M10.25 2.25a3.5 3.5 0 0 0-3.4 4.4l-4.1 4.1a1.6 1.6 0 0 0 2.25 2.25l4.1-4.1a3.5 3.5 0 0 0 4.4-3.4l-2 2-2.25-.5-.5-2.25z"/>',
    "eye": '<path d="M1.75 8S4 3.75 8 3.75 14.25 8 14.25 8 12 12.25 8 12.25 1.75 8 1.75 8z"/><circle cx="8" cy="8" r="2"/>',
    # Session sigils share the shell's grid, stroke and engraved construction.
    "arrow-right": '<path d="M2.75 8H13M9 4l4 4-4 4"/>',
    "sort": '<path d="M5 13V3M2.5 5.5L5 3l2.5 2.5M11 3v10m-2.5-2.5L11 13l2.5-2.5"/>',
    "star": '<path d="M8 1.75l1.8 4.1 4.45.4-3.35 3 1 4.4L8 11.4l-3.9 2.25 1-4.4-3.35-3 4.45-.4z"/>',
    "heart": '<path d="M8 13.5L2.8 8.2a3.4 3.4 0 0 1 4.8-4.8l.4.4.4-.4a3.4 3.4 0 0 1 4.8 4.8z"/>',
    "lightbulb": '<path d="M5.5 10.5a4.5 4.5 0 1 1 5 0v1.25h-5zM6 14h4M8 11V7.5M6.5 6.5L8 8l1.5-1.5"/>',
    "beaker": '<path d="M5.5 2h5M6 2v5l-3.5 6a.7.7 0 0 0 .6 1h9.8a.7.7 0 0 0 .6-1L10 7V2M5 10h6M7 12h.1"/>',
    "rocket": '<path d="M6 10C5 6 9 2.5 13.5 2.5c0 4.5-3.5 8.5-7.5 7.5zM6 6H3l-1 4 4-1M10 10v3l-4 1 1-4M4.5 11.5L2 14"/><circle cx="10.5" cy="5.5" r="1"/>',
    "flame": '<path d="M8.5 1.75c1 3.5-3.75 4-3 7.5-1.5-.5-1.75-2-1.75-2C.75 12 5 14.25 8 14.25s6.5-2.75 4-7.5c0 2-1.5 2.5-1.5 2.5C11 5.75 8.5 1.75 8.5 1.75z"/>',
    "book": '<path d="M8 4C6.5 2.5 4 2.5 2 3v10c2-.5 4.5-.5 6 1 1.5-1.5 4-1.5 6-1V3c-2-.5-4.5-.5-6 1zM8 4v10M4 5.5l2 .5M10 6l2-.5"/>',
    "bookmark": '<path d="M4 2h8v12l-4-3-4 3zM6 4.5h4"/>',
    "bug": '<path d="M5 6h6v4a3 3 0 0 1-6 0zM6 6V4.5a2 2 0 0 1 4 0V6M2.5 6.5L5 8m6 0 2.5-1.5M2 10h3m6 0h3M3.5 14L5 12m6 0 1.5 2M8 7v5"/>',
    "terminal": '<rect x="2" y="2.5" width="12" height="11" rx="2"/><path d="M4.5 5.5L7 8l-2.5 2.5M9 10.5h2.5"/>',
    "database": '<ellipse cx="8" cy="4" rx="5.5" ry="2"/><path d="M2.5 4v8c0 2.75 11 2.75 11 0V4M2.5 8c0 2.75 11 2.75 11 0"/>',
    "cloud": '<path d="M4.5 12.5a3 3 0 1 1-.1-6 4 4 0 0 1 7.8 0 3 3 0 0 1-.7 6z"/>',
    "globe": '<circle cx="8" cy="8" r="6"/><ellipse cx="8" cy="8" rx="2.5" ry="6"/><path d="M2 8h12M3 4.5h10M3 11.5h10"/>',
    "law": '<path d="M8 2v12M5 14h6M3 4h10M4 4L1.75 9h4.5zM12 4L9.75 9h4.5z"/>',
    "pulse": '<path d="M1.75 8h3L6.5 3l3 10 1.75-5h3"/>',
    "shield": '<path d="M8 1.75l5.5 2v4.5c0 3.5-5.5 6-5.5 6s-5.5-2.5-5.5-6v-4.5zM8 5v5"/>',
    "wand": '<path d="M3 13L11 5M9.5 6.5L11 8M4 3v2M3 4h2M12 1.75v2.5M10.75 3h2.5M12 11v2M11 12h2"/>',
    "sparkle": '<path d="M8 1.75L9.75 6.25 14.25 8 9.75 9.75 8 14.25 6.25 9.75 1.75 8 6.25 6.25z"/>',
    "note": '<path d="M6 11V3.5l7-1.75v7.5M6 6l7-1.75"/><ellipse cx="4" cy="12" rx="2" ry="1.5"/><ellipse cx="11" cy="10" rx="2" ry="1.5"/>',
    "piano": '<rect x="2" y="3" width="12" height="10" rx="1"/><path d="M6 8v5M10 8v5M5 3v5h2V3M9 3v5h2V3"/>',
    # Tiling
    "layout-grid": FRAME + '<path d="M8 2.5v11M2 8h12"/>',
    "layout-master": FRAME + '<path d="M9 2.5v11M9 8h5"/>',
    "layout-dwindle": FRAME + '<path d="M7.5 2.5v11M7.5 8H14M10.75 8v5.5"/>',
    "layout-columns": FRAME + '<path d="M6 2.5v11M10 2.5v11"/>',
    "split": FRAME + '<path d="M8 2.5v11"/>',
    "sidebar-left": FRAME + '<path d="M6 2.5v11"/>',
    "sidebar-right": FRAME + '<path d="M10 2.5v11"/>',
    "sidebar-collapse": FRAME + '<path d="M6 2.5v11M11 6L9 8l2 2"/>',
    "panel-bottom": FRAME + '<path d="M2 10h12"/>',
    "swap": '<path d="M4.75 2.5L2.25 5l2.5 2.5M2.25 5h10.5"/><path d="M11.25 8.5l2.5 2.5-2.5 2.5M13.75 11H3.25"/>',
    "fullscreen": '<path d="M2.25 5.75v-2.5a1 1 0 0 1 1-1h2.5M10.25 2.25h2.5a1 1 0 0 1 1 1v2.5M13.75 10.25v2.5a1 1 0 0 1-1 1h-2.5M5.75 13.75h-2.5a1 1 0 0 1-1-1v-2.5"/>',
    "more": '<g fill="currentColor" stroke="none"><circle cx="3.5" cy="8" r="1.15"/><circle cx="8" cy="8" r="1.15"/><circle cx="12.5" cy="8" r="1.15"/></g>',
    # Transcript and status
    "copy": '<rect x="5.25" y="5.25" width="8.5" height="8.5" rx="1.5"/><path d="M10.75 5.25v-1.5a1.5 1.5 0 0 0-1.5-1.5h-5.5a1.5 1.5 0 0 0-1.5 1.5v5.5a1.5 1.5 0 0 0 1.5 1.5h1.5"/>',
    "check": '<path d="M3 8.5l3.25 3.25L13 4.75"/>',
    "retry": '<path d="M13.25 8A5.25 5.25 0 1 1 11.75 4.3"/><path d="M12.25 1.5v3h-3"/>',
    "edit": '<path d="M10.5 2.75l2.75 2.75L6 12.75l-3.5.75.75-3.5z"/><path d="M9 4.25L11.75 7"/>',
    "fork": '<circle cx="4.5" cy="3.5" r="1.5"/><circle cx="11.5" cy="3.5" r="1.5"/><circle cx="8" cy="12.5" r="1.5"/>'
            '<path d="M4.5 5v.75A2.25 2.25 0 0 0 6.75 8h2.5a2.25 2.25 0 0 0 2.25-2.25V5M8 8v3"/>',
    "branch": '<circle cx="4.5" cy="3.5" r="1.5"/><circle cx="4.5" cy="12.5" r="1.5"/><circle cx="11.5" cy="5" r="1.5"/>'
              '<path d="M4.5 5v6M11.5 6.5a3.5 3.5 0 0 1-3.5 3.5H4.5"/>',
    "circle": '<circle cx="8" cy="8" r="5.5"/>',
    "pending": '<circle cx="8" cy="8" r="5.5" stroke-dasharray="2.1 2.22"/>',
    "circle-check": '<circle cx="8" cy="8" r="6"/><path d="M5.5 8.25l1.75 1.75 3.25-3.5"/>',
    "circle-cross": '<circle cx="8" cy="8" r="6"/><path d="M6 6l4 4M10 6l-4 4"/>',
    "cross": '<path d="M4.5 4.5l7 7M11.5 4.5l-7 7"/>',
    "stop": '<rect x="4" y="4" width="8" height="8" rx="1.5" fill="currentColor"/>',
    "checkbox": '<rect x="2.5" y="2.5" width="11" height="11" rx="2.25"/>',
    "checkbox-checked": '<rect x="2.5" y="2.5" width="11" height="11" rx="2.25"/><path d="M5.25 8.25l1.85 1.85 3.65-4.1"/>',
    "dot": '<circle cx="8" cy="8" r="2" fill="currentColor" stroke="none"/>',
    # The names a visual block may use (plugins/hermes-genui/core/catalog.json).
    "mail": '<rect x="2" y="3.25" width="12" height="9.5" rx="2"/><path d="M2.5 4.75L8 9l5.5-4.25"/>',
    "rupee": '<path d="M4.25 2.75h7.5M4.25 5.75h7.5M4.25 2.75h2a3 3 0 0 1 0 6h-2l5.25 5"/>',
    "calendar": '<rect x="2.25" y="3.25" width="11.5" height="10.5" rx="2"/><path d="M2.25 6.75h11.5M5.25 1.75v3M10.75 1.75v3"/>',
    "brain": '<path d="M8 3.5a2 2 0 0 0-3.75-.5A2.25 2.25 0 0 0 2.5 6.5a2.4 2.4 0 0 0 .25 4A2.25 2.25 0 0 0 6 13.25 1.75 1.75 0 0 0 8 12zM8 3.5a2 2 0 0 1 3.75-.5A2.25 2.25 0 0 1 13.5 6.5a2.4 2.4 0 0 1-.25 4A2.25 2.25 0 0 1 10 13.25 1.75 1.75 0 0 1 8 12zM5.25 7L8 8.25 10.75 7"/>',
    "sun": '<circle cx="8" cy="8" r="2.75"/><path d="M8 1.5v1.25M8 13.25v1.25M1.5 8h1.25M13.25 8h1.25M3.4 3.4l.9.9M11.7 11.7l.9.9M3.4 12.6l.9-.9M11.7 4.3l.9-.9"/>',
    "moon": '<path d="M13.25 9.5A5.75 5.75 0 1 1 6.5 2.75a4.75 4.75 0 0 0 6.75 6.75z"/>',
    "sunset": '<path d="M4.75 10.5a3.25 3.25 0 0 1 6.5 0M1.75 10.5h12.5M4 13.25h8M8 1.75v3.5M6.25 3.75L8 5.5l1.75-1.75M2.9 6.4l.9.7M13.1 6.4l-.9.7"/>',
    "plane": '<path d="M8 1.75c-.7 0-1 .8-1 1.75v2.75L1.75 9.5v1.25L7 9.5v2.75l-1.5 1.1v.9L8 13.6l2.5.65v-.9L9 12.25V9.5l5.25 1.25V9.5L9 6.25V3.5c0-.95-.3-1.75-1-1.75z"/>',
    "bed": '<path d="M1.75 3.5v9.25M1.75 10.75h12.5M14.25 12.75V8.5a2 2 0 0 0-2-2H7.25v4.25"/><circle cx="4.5" cy="7.75" r="1.25"/>',
    "food": '<path d="M4.75 1.75v12.5M2.75 1.75V5a2 2 0 0 0 4 0V1.75M11.25 9.25v5M11.25 9.25h-1.5V4.5c0-1.5.6-2.75 1.5-2.75z"/>',
    "walk": '<circle cx="8.75" cy="2.75" r="1.25"/><path d="M4.75 8l1-2.25L8.25 5l1.25 2.5 2.25.75M8.25 5.25L7.5 9l2.25 2 .75 3.25M7.25 9.75L6.5 12l-1.75 2.25"/>',
    "trophy": '<path d="M4.75 2.25h6.5V6a3.25 3.25 0 0 1-6.5 0zM4.75 3.5h-2.5c0 2.25.75 3.5 2.75 3.75M11.25 3.5h2.5c0 2.25-.75 3.5-2.75 3.75M8 9.25v2.5M5.25 13.75h5.5M6.25 13.75a1.75 1.75 0 0 1 3.5 0"/>',
    "lock": '<rect x="3" y="7" width="10" height="7" rx="1.75"/><path d="M5 7V5a3 3 0 0 1 6 0v2M8 10v1.25"/>',
    "leaf": '<path d="M13.5 2.5c.5 6-1.75 9.75-5.75 9.75A4 4 0 0 1 3.75 8.5c0-4 4-6 9.75-6zM2.5 13.75C4 10.5 6.25 8.25 9.5 6.75"/>',
    "ticket": '<path d="M2 5a1.25 1.25 0 0 1 1.25-1.25h9.5A1.25 1.25 0 0 1 14 5v1.5a1.5 1.5 0 0 0 0 3V11a1.25 1.25 0 0 1-1.25 1.25h-9.5A1.25 1.25 0 0 1 2 11V9.5a1.5 1.5 0 0 0 0-3zM9.75 6v.1M9.75 8v.1M9.75 10v.1"/>',
    "info": '<circle cx="8" cy="8" r="6"/><path d="M8 7.5v3.25M8 5.1v.1"/>',
    "alert": '<path d="M8 2.25l6.25 11H1.75zM8 6.5v3M8 11.3v.1"/>',
}


def main(out):
    out = Path(out)
    out.mkdir(parents=True, exist_ok=True)
    for name, body in ICONS.items():
        (out / f"{name}.svg").write_text(HEAD + body + "</svg>\n", encoding="utf-8")
    print(len(ICONS), "icons")


if __name__ == "__main__":
    main(sys.argv[1] if len(sys.argv) > 1 else Path(__file__).resolve().parents[1] / "assets/icons/pantheon")
