"""drawing: a free-form picture (a diagram, a map, how something works) written as a small SVG. core/drawing.py reads
it into shapes in the reader's own theme; `alt` is what it says in words, wherever it can't be drawn."""

from ..core.drawing import compile_svg
from .common import has_text, safe_text

ALT_RULE = "needs alt: one or two sentences saying what the picture shows, for where it can't be drawn"


def check_drawing(block: dict, path: str) -> list[tuple[str, str]]:
    """{"svg": "<svg viewBox='0 0 400 120'>…"} with no alt → [(path, "drawing needs alt: …")]"""
    problems = [] if has_text(block.get("alt")) else [(path, f"drawing {ALT_RULE}")]
    return problems + [(f"{path}.svg", why) for why in compile_svg(block.get("svg"))[1]]


def text_drawing(block: dict) -> str:
    title, alt = safe_text(block.get("title")), safe_text(block.get("alt"), 600)
    return "\n".join(t for t in (f"**{title}**" if title else "", alt) if t)
