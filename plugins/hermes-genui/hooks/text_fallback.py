"""Plain-text boards for chat apps that can't draw blocks.

Hermes Desktop draws a `::blocks{id="..."}` line as a board. Telegram, Discord, the CLI and the rest would show that
line as it is, so the `transform_llm_output` hook (text_only) swaps each tag for a Markdown version of its board.

Everything here is shown in apps that render Markdown, and the blocks came from a model: control characters are
stripped, every string is capped, only http(s) URLs survive, and a block that can't be read is skipped, never raised.
Each type's own text is in blocks/<type>.py (text_<type>), listed in blocks.TYPES; this file walks a board and fits
the result into one message.
"""

import re

from ..blocks import PAGE_TYPES, TYPES
from ..blocks.layout import LAYOUT_TYPES
from ..blocks.steps import text_steps
from ..core.check import child_lists
from ..core import drawn, store, surface

__all__ = ["RENDERERS", "blocks_as_text", "replace_tags", "text_only"]

LIMIT = 3500
MORE_NOTE = "… (more in Hermes Desktop)"
MAX_DEPTH = 6

# The renderers that turn one block on its own into text (every type but the layout ones, which hold other blocks).
RENDERERS = {kind: render for kind, (_, render) in {**TYPES, **PAGE_TYPES}.items() if kind not in LAYOUT_TYPES}


def _render(block: object, depth: int, labels: dict) -> list[str]:
    """One block as text pieces (a container gives one piece per child). Unknown types and includes give none. A steps
    block names the boxes it changes with `labels` from the flow it is for."""
    if not isinstance(block, dict) or depth > MAX_DEPTH:
        return []
    kind = block.get("type")
    if kind in LAYOUT_TYPES:
        _, render = TYPES[kind]
        return render(block, depth, lambda children, deeper: _pieces(children, deeper, labels))
    if kind == "steps":
        text = text_steps(block, labels.get(block.get("for")))
    else:
        renderer = RENDERERS.get(kind)
        text = renderer(block) if renderer else ""
    return [text] if text else []


def _render_safely(block: object, depth: int, labels: dict) -> list[str]:
    try:
        return _render(block, depth, labels)
    except Exception:  # a malformed block is skipped: the reply must still go out
        return []


def _pieces(blocks: list, depth: int, labels: dict) -> list[str]:
    out: list[str] = []
    for block in blocks:
        out += _render_safely(block, depth, labels)
    return out


def _flow_labels(blocks: list, depth: int = 0) -> dict[str, dict[str, str]]:
    """Each flow's node labels by flow id, from anywhere on the board (containers and tabs too), so a steps block can
    name the boxes it changes. [{"type": "flow", "id": "tf", "nodes": [{"id": "emb", "label": "Embeddings"}]}]
    → {"tf": {"emb": "Embeddings"}}"""
    found: dict[str, dict[str, str]] = {}
    for block in blocks if depth <= MAX_DEPTH else []:
        if not isinstance(block, dict):
            continue
        if block.get("type") == "flow" and isinstance(block.get("id"), str) and isinstance(block.get("nodes"), list):
            nodes = [n for n in block["nodes"] if isinstance(n, dict)]
            found[block["id"]] = {n["id"]: n["label"] for n in nodes
                                  if isinstance(n.get("id"), str) and isinstance(n.get("label"), str)}
        for _, children in child_lists(block):
            found = {**_flow_labels(children, depth + 1), **found}
    return found


def _fit(pieces: list[str], limit: int | None) -> str:
    """The pieces joined by blank lines, kept under `limit` characters by cutting between blocks and adding a note.
    limit None is the export's ask: keep everything — a file is not one chat message."""
    whole = "\n\n".join(pieces)
    if limit is None or len(whole) <= limit:
        return whole
    room = limit - len(MORE_NOTE) - 2
    kept: list[str] = []
    size = 0
    for piece in pieces:
        if size + len(piece) + 2 > room:
            break
        kept.append(piece)
        size += len(piece) + 2
    if not kept:  # one huge block: keep its first lines
        lines = []
        for line in pieces[0].split("\n"):
            if size + len(line) + 1 > room:
                break
            lines.append(line)
            size += len(line) + 1
        kept = ["\n".join(lines)] if lines else []
    return "\n\n".join(kept + [MORE_NOTE])


def blocks_as_text(blocks: list, limit: int | None = LIMIT) -> str:
    """A board as readable Markdown, at most `limit` characters (None: whole); "" when nothing in it can be
    shown as text. The default is the chat contract: one message. A board saved to a FILE asks for limit=None,
    because an export that silently drops blocks is a different board than the one drawn.

    [{"type": "heading", "text": "Day 1"}, {"type": "stat", "label": "Saved", "value": 12500, "unit": "₹"}]
    → "**Day 1**\\n\\nSaved: 12,500 ₹"
    """
    if not isinstance(blocks, list):
        return ""
    try:
        labels = _flow_labels(blocks)
    except Exception:  # odd ids (unhashable, say) only cost the labels
        labels = {}
    return _fit(_pieces(blocks, 0, labels), limit)


# A tag alone on its line (spaces around it allowed), the way the model pastes it: ::blocks{id="7f3a09bc"}
TAG = re.compile(r'^[ \t]*::blocks\{id="([^"\n]*)"\}[ \t]*(?=\r?$)', re.MULTILINE)
# A tag with words around it, which no app draws: the text before it, the tag, the text after it.
INLINE_TAG = re.compile(r'::blocks\{id="[0-9a-f]{8}"\}')
NOT_SHOWN = "(a visual that only shows in Hermes Desktop)"
# A Markdown code fence: up to 3 spaces, then 3+ backticks or tildes, then the rest of the line (an info string).
FENCE = re.compile(r"^ {0,3}(`{3,}|~{3,})(.*)$")


def _board_text(block_id: str, load) -> str:
    """The text for one tag: its board as Markdown, or NOT_SHOWN when the id is malformed, nothing is stored under it,
    or nothing in it reads as text."""
    if not re.fullmatch(store.ID_PATTERN, block_id):
        return NOT_SHOWN
    try:
        blocks = store.blocks_of(load(block_id))  # an updated board answers its envelope: the blocks inside;
                                                  # placement is a drawing concern, and text is just blocks
    except Exception:  # an unreadable file must not stop the reply
        return NOT_SHOWN
    return blocks_as_text(blocks) or NOT_SHOWN


def replace_tags(text: str, load=store.load) -> str:
    """The reply with each tag line swapped for its board as text. The swapped-in text is not searched again.

    'Plan:\n::blocks{id="7f3a09bc"}' → "Plan:\n**Kyoto**\n\nDays: 3"
    'Plan:\n::blocks{id="0badc0de"}' (nothing stored) → "Plan:\n(a visual that only shows in Hermes Desktop)"
    "No tags." → "No tags."
    """
    return TAG.sub(lambda match: _board_text(match.group(1), load), text)


def text_only(response_text: str = "", platform: str = "", **kwargs) -> str | None:
    """The transform_llm_output hook: on platforms that can't draw blocks, the reply with its tags as text.

    On Hermes Desktop ("local", "desktop") it only puts back a lost tag (see _with_lost_tag) and gives each tag its own
    paragraph (see _own_paragraphs). None (leave the reply as it is) for a reply with no tag, or if anything goes
    wrong; Hermes then sends the reply unchanged.
    """
    session_drawn = drawn.take_marked(str(kwargs.get("session_id") or ""))
    if not isinstance(response_text, str):
        return None
    if str(platform or "").strip().lower() in surface.DRAWING:
        try:
            reply = _with_lost_tag(response_text, session_drawn) or response_text
            spaced = _own_paragraphs(reply)
        except Exception:  # the hook must never break a reply
            return None
        return spaced if spaced != response_text else None
    if not TAG.search(response_text):
        return None
    try:
        replaced = replace_tags(response_text)
    except Exception:  # the hook must never break a reply
        return None
    return replaced if replaced and replaced != response_text else None


def _with_lost_tag(reply: str, drawn_boards: list[tuple[str, bool]]) -> str | None:
    """The reply with a board drawn this turn added, when its tag never reached the reply; else None.
    Small models sometimes draw a board and then answer without its tag, and the user sees nothing.
    The boards the model drew itself (show_blocks) come first, as before: the last of them is added when none of
    their tags is in the reply. A ready-made board from find_photos or market_history (marked ready) is added only
    when the model drew none of its own this turn and no ready-made tag reached the reply either.

    ("Here is your plan.", [("7f3a09bc", False)]) → 'Here is your plan.\n\n::blocks{id="7f3a09bc"}'
    ('Plan:\n::blocks{id="7f3a09bc"}', [("7f3a09bc", False)]) → None;  ("Hi", []) → None
    ('Price:\n::blocks{id="0badc0de"}', [("7f3a09bc", False), ("0badc0de", True)]) → the 7f3a09bc tag added
    ("Photos found.", [("0badc0de", True)]) → the 0badc0de tag added
    """
    def shown(ids: list[str]) -> bool:
        return any(f'::blocks{{id="{block_id}"}}' in reply for block_id in ids)

    own = [block_id for block_id, ready in drawn_boards if not ready]
    made = [block_id for block_id, ready in drawn_boards if ready]
    if own:
        missing = None if shown(own) else own[-1]
    else:
        missing = made[-1] if made and not shown(made) else None
    return None if missing is None else reply.rstrip() + f'\n\n::blocks{{id="{missing}"}}'


def _lifted(line: str) -> list[str]:
    """A line with the tags written inside its words put on lines of their own. Tags in `code` are left alone, and a
    bullet or quote mark left with no words goes.

    'Here it is: ::blocks{id="7f3a09bc"} Enjoy.' → ['Here it is:', '::blocks{id="7f3a09bc"}', 'Enjoy.']
    '- ::blocks{id="7f3a09bc"}' → ['::blocks{id="7f3a09bc"}'];  'Paste `::blocks{id="7f3a09bc"}`' → unchanged
    """
    out: list[str] = []
    at = 0
    for match in INLINE_TAG.finditer(line):
        if line.count("`", 0, match.start()) % 2:
            continue
        out += [line[at:match.start()], match[0]]
        at = match.end()
    if not out:
        return [line]
    out.append(line[at:])
    kept = [part.rstrip() if i == 0 else part.strip() for i, part in enumerate(out)]
    return [part for part in kept if re.search(r"\w", part)]


def _own_paragraphs(reply: str) -> str:
    """The reply with every tag line standing as its own paragraph. Markdown joins neighbouring lines into one
    paragraph, and a tag inside a paragraph shows as text: two boards' tags on adjacent lines drew neither board.
    Lines inside a code block (``` or ~~~, closed only by a matching fence) are left as they are.

    'Here:\n::blocks{id="aaaa1111"}\n::blocks{id="bbbb2222"}'
      → 'Here:\n\n::blocks{id="aaaa1111"}\n\n::blocks{id="bbbb2222"}'
    'Here:\n\n::blocks{id="aaaa1111"}\n\nDone.' → unchanged
    """
    out: list[str] = []
    fence = ""  # the opening fence's marker run ("```", "~~~~"), or "" outside a code block
    after_tag = False
    lines: list[str] = []
    for line in reply.split("\n"):
        mark = FENCE.match(line)
        if mark:
            if not fence:
                fence = mark.group(1)
            elif mark.group(1)[0] == fence[0] and len(mark.group(1)) >= len(fence) and not mark.group(2).strip():
                fence = ""
        lines += [line] if fence or mark or TAG.match(line) else _lifted(line)
    fence = ""
    for line in lines:
        mark = FENCE.match(line)
        if mark and not fence:
            fence = mark.group(1)
        elif (mark and fence and mark.group(1)[0] == fence[0] and len(mark.group(1)) >= len(fence)
              and not mark.group(2).strip()):  # a closing fence: same marker, at least as long, nothing after it
            fence = ""
            out.append(line)
            after_tag = False
            continue
        is_tag = not fence and TAG.match(line) is not None
        if (is_tag or after_tag) and line.strip() and out and out[-1].strip():
            out.append("")
        out.append(line)
        after_tag = is_tag
    return "\n".join(out)

