"""Normal builds bundle every icon the native shell asks for.

The installed app launches without `--portal-assets`; any icon name missing
from main.rs's bundled table silently fell back to a font glyph.
"""
from pathlib import Path
import re
import unittest

ROOT = Path(__file__).resolve().parents[1]
SOURCE = ROOT / "src"
ICONS = ROOT / "assets" / "icons"
# Served by their own include_bytes! arms in main.rs, not the bundled table.
EMBEDDED = {"rail-robot", "status-toggle"}
NAME = r"([a-z0-9][a-z0-9-]*)"
REQUESTS = (
    rf'\bicon\(\s*"{NAME}"',                        # theme::icon("name", ...)
    rf'right_icon\(\s*"[^\"]+",\s*"{NAME}"',    # docked sidebar icon buttons
    rf'icon_button\(\s*"[^"]+",\s*"{NAME}"',      # rail and sidebar icon buttons
    rf'\(Page::\w+,\s*"{NAME}"',                  # rail navigation table
    rf'\(Layout::\w+,\s*"{NAME}"\)',              # sidebar tiling layouts
    rf'\bicon:\s*"{NAME}"',                       # landing place copy
)


def requested_icons():
    names = set()
    for path in SOURCE.glob("*.rs"):
        text = path.read_text(encoding="utf-8")
        for pattern in REQUESTS:
            names.update(re.findall(pattern, text))
    return names


def bundled_icons():
    main = (SOURCE / "main.rs").read_text(encoding="utf-8")
    table = re.search(r"const BUNDLED_ICONS[^=]*=\s*bundled_icons!\[(.*?)\];", main, re.DOTALL)
    if table is None:
        return {}
    return {name: family for family, name in re.findall(r'"([a-z]+)"\s*/\s*"([a-z0-9-]+)"', table.group(1))}


class BundledIcons(unittest.TestCase):
    def test_every_requested_icon_is_bundled(self):
        requested = requested_icons()
        self.assertGreaterEqual(len(requested), 20, "icon request scan found too few names")
        missing = sorted(requested - EMBEDDED - set(bundled_icons()))
        self.assertEqual(missing, [], "icons requested by the shell but not bundled in normal builds")

    def test_bundled_assets_are_small_licensed_svgs(self):
        bundled = bundled_icons()
        self.assertTrue(bundled, "main.rs has no bundled icon table")
        for family in set(bundled.values()):
            notices = [p for p in (ICONS / family).iterdir() if p.suffix != ".svg"]
            self.assertTrue(notices, f"{family} icons have no license notice")
        for name, family in bundled.items():
            path = ICONS / family / f"{name}.svg"
            self.assertTrue(path.is_file(), path)
            self.assertLess(path.stat().st_size, 4096, f"{path} is not a small icon")
            data = path.read_bytes()
            root = re.match(rb"\s*<svg\s+([^>]+)>", data)
            self.assertIsNotNone(root, path)
            attrs = root[1] if root else b""
            self.assertRegex(attrs, rb'\bviewBox="[^"]+"')
            self.assertRegex(attrs, rb'\bfill="currentColor"', f"{path} cannot take the shell's ink")
            self.assertFalse(re.search(rb"https?://(?!www\.w3\.org/2000/svg)", data),
                             f"{path} references an external resource")

    def test_sidebar_controls_do_not_depend_on_fallback_fonts(self):
        sidebar = (SOURCE / "sidebar_ui.rs").read_text(encoding="utf-8")
        chrome = (SOURCE / "chrome_controls.rs").read_text(encoding="utf-8")
        for glyph in ("▣", "◧", "☰", "⇄", "⛶"):
            self.assertNotIn(glyph, sidebar)
        self.assertNotIn('"⋯"', chrome)


if __name__ == "__main__":
    unittest.main()
