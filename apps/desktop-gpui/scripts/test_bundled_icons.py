"""Normal builds bundle every icon the native shell asks for, from one set.

The installed app launches without `--portal-assets`; any icon name missing
from Pantheon's set (src/icons.rs) would draw nothing. Icons are SVGs in the
set's convention, never emoji or text glyphs.
"""
from pathlib import Path
import re
import unittest

ROOT = Path(__file__).resolve().parents[1]
SOURCE = ROOT / "src"
SET = ROOT / "assets" / "icons" / "pantheon"
NAME = r"([a-z0-9][a-z0-9-]*)"
REQUESTS = (
    rf'\bicon\(\s*"{NAME}"',                        # theme::icon / icons::icon("name", ...)
    rf'right_icon\(\s*"[^\"]+",\s*"{NAME}"',    # docked sidebar icon buttons
    rf'icon_button\(\s*"[^"]+",\s*"{NAME}"',      # rail and sidebar icon buttons
    rf'icon_button\(\s*[^,]+\.into\(\),\s*"{NAME}"',  # tile header buttons
    rf'\(Page::\w+,\s*"{NAME}"',                  # rail navigation table
    rf'\(Layout::\w+,\s*"{NAME}"',                # sidebar tiling layouts
    rf'\bicon:\s*"{NAME}"',                       # landing place copy
    rf'message_action_button\(\s*\([^)]*\),\s*"{NAME}"',  # transcript actions
)
# Text glyphs that used to stand in for icons. Keyboard labels (⌘), the
# en dash in diff counts and markdown's list bullets are text, not icons.
GLYPHS = "⏱✓✗✎⚙🔔♙♩☑☐○◌⧉↻⑂⌕▤▦▣▥▭▱◷⌁★♥☼⚗↗ϟ♨⚑⚒☁◎⚖∿⬡⁕✧♪♬▸▾↑↓●"
# Files whose glyphs are data, not icons: markdown's task-marker contract
# (rendered as icons by ui.rs), fixtures and tests.
GLYPH_DATA = {"markdown.rs", "pages.rs", "landing.rs"}


def requested_icons():
    names = set()
    for path in [*SOURCE.glob("*.rs"), *(ROOT / "plugins").rglob("*.rs")]:
        text = path.read_text(encoding="utf-8")
        for pattern in REQUESTS:
            names.update(re.findall(pattern, text))
    return names


def icon_set():
    module = (SOURCE / "icons.rs").read_text(encoding="utf-8")
    table = re.search(r"pub\(crate\) const SET[^=]*=\s*pantheon_set!\[(.*?)\];", module, re.DOTALL)
    legacy = re.search(r"const LEGACY[^=]*=\s*&\[(.*?)\];", module, re.DOTALL)
    own = set(re.findall(r'"([a-z0-9-]+)"', table.group(1))) if table else set()
    aliases = dict(re.findall(r'\("([a-z0-9-]+)",\s*"([a-z0-9-]+)"\)', legacy.group(1))) if legacy else {}
    return own, aliases


def code_lines(path):
    in_tests = False
    for number, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
        if line.strip().startswith("#[cfg(test)]"):
            in_tests = True
        if not in_tests and not line.lstrip().startswith("//"):
            yield number, line


class BundledIcons(unittest.TestCase):
    def test_every_requested_icon_is_in_the_set(self):
        requested = requested_icons()
        self.assertGreaterEqual(len(requested), 20, "icon request scan found too few names")
        own, aliases = icon_set()
        missing = sorted(name for name in requested if name not in own and aliases.get(name) not in own)
        self.assertEqual(missing, [], "icons requested by the shell but not in Pantheon's set")

    def test_set_files_follow_the_convention(self):
        own, _ = icon_set()
        self.assertGreaterEqual(len(own), 50)
        self.assertEqual(own, {path.stem for path in SET.glob("*.svg")}, "icons.rs and the SVG folder disagree")
        for name in own:
            data = (SET / f"{name}.svg").read_bytes()
            self.assertLess(len(data), 2048, f"{name} is not a small icon")
            root = re.match(rb"\s*<svg\s+([^>]+)>", data)
            self.assertIsNotNone(root, name)
            assert root is not None
            attrs = root[1]
            self.assertRegex(attrs, rb'\bviewBox="0 0 16 16"')
            self.assertRegex(attrs, rb'\bstroke="currentColor"', f"{name} cannot take the shell's ink")
            self.assertRegex(attrs, rb'\bstroke-width="1.5"')
            self.assertRegex(attrs, rb'\bstroke-linecap="round"')
            self.assertRegex(attrs, rb'\bstroke-linejoin="round"')
            self.assertFalse(re.search(rb"https?://(?!www\.w3\.org/2000/svg)", data),
                             f"{name} references an external resource")

    def test_old_packs_are_not_shipped(self):
        for family in ("pixelarticons", "codicons", "shell", "transcript"):
            self.assertFalse((ROOT / "assets" / "icons" / family).exists(), family)
        main = (SOURCE / "main.rs").read_text(encoding="utf-8")
        self.assertNotIn("assets/icons/", main, "main.rs embeds icons outside icons.rs")
        for path in SOURCE.glob("*.rs"):
            if path.name != "icons.rs":
                self.assertNotRegex(path.read_text(encoding="utf-8"), r'\.path\("[^"]+\.svg"\)',
                                    f"{path.name} references an SVG path directly")

    def test_no_text_glyph_stands_in_for_an_icon(self):
        found = []
        for path in sorted([*SOURCE.glob("*.rs"), *(ROOT / "plugins").rglob("*.rs")]):
            if path.name in GLYPH_DATA:
                continue
            for number, line in code_lines(path):
                # Markdown's task markers as match keys, mapped to checkbox icons.
                if re.search(r'"[☑☐]"', line) and ("=>" in line or "marker" in line):
                    continue
                if any(glyph in line for glyph in GLYPHS) and "theme::icon" not in line:
                    found.append(f"{path.name}:{number}: {line.strip()}")
        self.assertEqual(found, [], "text glyphs used as icons")

    def test_sidebar_controls_do_not_depend_on_fallback_fonts(self):
        sidebar = (SOURCE / "sidebar_ui.rs").read_text(encoding="utf-8")
        chrome = (SOURCE / "chrome_controls.rs").read_text(encoding="utf-8")
        for glyph in ("▣", "◧", "☰", "⇄", "⛶"):
            self.assertNotIn(glyph, sidebar)
        self.assertNotIn('"⋯"', chrome)


if __name__ == "__main__":
    unittest.main()
