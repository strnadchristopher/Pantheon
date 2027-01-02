"""mockup: a screen, a card or any layout sketched from nested boxes. The boxes size and wrap themselves, so nothing
overlaps on a narrow phone; `alt` is what it shows in words, wherever it can't be drawn.

    {"type": "mockup", "alt": "A call bar under the chat", "body": [
        {"box": [{"dot": "blue", "pulse": true}, {"text": "Listening"}, {"space": true}, {"text": "End", "tone": "muted"}],
         "dir": "row", "look": "pill"}]}
"""

from ..core.drawing import TONES
from .common import catalog_icons, has_text, is_number, safe_text, short_text
from .drawing import ALT_RULE

KINDS = ("box", "text", "dot", "ring", "icon", "button", "bar", "line", "space")
LOOKS = ("plain", "panel", "outline", "pill", "bubble", "mine")
ALIGNS = ("start", "center", "end")
SIZES = ("title", "body", "small", "number")
MAX_NODES, MAX_DEPTH, MAX_WORDS = 120, 8, 300
MOCK_TONES = tuple(t for t in TONES if t not in ("line", "panel", "page"))


def check_mockup(block: dict, path: str) -> list[tuple[str, str]]:
    """Every node is one of KINDS with known words: {"body": [{"blob": 1}]} → [("0.body.0", "node is one of …")]"""
    problems = [] if has_text(block.get("alt")) else [(path, f"mockup {ALT_RULE}")]
    body = block.get("body")
    if not isinstance(body, list) or not body:
        return [*problems, (path, "mockup needs body: a list of nodes")]
    count = 0
    stack = [(f"{path}.body.{i}", node, 1) for i, node in enumerate(body)]
    while stack:
        here, node, depth = stack.pop()
        count += 1
        if count > MAX_NODES:
            return [*problems, (path, f"mockup has at most {MAX_NODES} nodes")]
        why = _node_problem(node, depth)
        if why:
            problems.append((here, why))
        elif isinstance(node.get("box"), list):
            stack += [(f"{here}.box.{i}", child, depth + 1) for i, child in enumerate(node["box"])]
    return problems[:8]


def _node_problem(node: object, depth: int) -> str | None:
    kinds = [k for k in KINDS if k in node] if isinstance(node, dict) else []
    if len(kinds) != 1:
        return f"node is one of {', '.join(KINDS)}, e.g. {{\"text\": \"Hello\"}}"
    assert isinstance(node, dict)
    kind, value = kinds[0], node[kinds[0]]
    for name, allowed in (("look", LOOKS), ("align", ALIGNS), ("size", SIZES), ("tone", MOCK_TONES),
                          ("dir", ("row", "column"))):
        if node.get(name) is not None and node[name] not in allowed:
            return f"{name} is one of {', '.join(allowed)}"
    if kind == "box":
        if not isinstance(value, list):
            return "box is a list of nodes"
        return f"boxes are nested too deep (max {MAX_DEPTH})" if depth > MAX_DEPTH else None
    if kind in ("text", "button", "ring"):
        return None if has_text(value) and short_text(value, MAX_WORDS) else f"{kind} is text of 1-{MAX_WORDS} characters"
    if kind == "dot":
        return None if value in MOCK_TONES else f"dot is a colour: {', '.join(MOCK_TONES)}"
    if kind == "icon":
        return None if value in catalog_icons() else f'no icon "{value}", use one of {", ".join(sorted(catalog_icons()))}'
    if kind == "bar":
        return None if is_number(value) and 0 <= value <= 1 else "bar is a number from 0 to 1"
    return None


def text_mockup(block: dict) -> str:
    title, alt = safe_text(block.get("title")), safe_text(block.get("alt"), 600)
    return "\n".join(t for t in (f"**{title}**" if title else "", alt) if t)
