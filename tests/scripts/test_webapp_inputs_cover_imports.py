"""The Webapp builds in a mirrored workspace, so every file the renderer imports from
outside apps/desktop must be a listed Webapp input (scripts/build/freshness.mjs)."""
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
IMPORT = re.compile(r"""from\s+['"](\.{1,2}/[^'"]+)['"]""")


def test_out_of_tree_renderer_imports_are_webapp_inputs():
    inputs = re.search(r"const webappInputs = \[(.*?)\]", (ROOT / "scripts/build/freshness.mjs").read_text(encoding="utf-8"), re.DOTALL).group(1)
    listed = re.findall(r"'([^']+)'", inputs)
    desktop = ROOT / "apps/desktop"
    missing = set()
    for src in (desktop / "src").rglob("*"):
        if src.suffix not in {".js", ".jsx", ".ts", ".tsx", ".mjs"} or "node_modules" in src.parts or ".test." in src.name or "__tests__" in src.parts:
            continue
        for spec in IMPORT.findall(src.read_text(encoding="utf-8", errors="ignore")):
            target = (src.parent / spec).resolve()
            if target.is_relative_to(desktop) or not target.is_relative_to(ROOT):
                continue
            rel = target.relative_to(ROOT).as_posix()
            if not any(rel == item or rel.startswith(item + "/") for item in listed):
                missing.add(f"{src.relative_to(ROOT)} -> {rel}")
    assert not missing, sorted(missing)
