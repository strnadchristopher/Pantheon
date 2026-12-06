"""The boards show_blocks drew in each session since the user's last message, so a reply that lost its tag can get it
back (hooks/text_fallback.py). Kept in memory only: a restart forgets them, which costs nothing but that safety net.

note("s1", "7f3a09bc"); note("s1", "0badc0de"); take("s1") → ["7f3a09bc", "0badc0de"]; take("s1") → []
A board a tool drew ready-made (find_photos, market_history) is noted with ready=True: take_marked gives
[("7f3a09bc", False), ("0badc0de", True)], so the safety net can prefer the boards the model drew itself.
"""

import threading
from pathlib import Path

from .store import default_root

MAX_SESSIONS = 200  # a long-running Hermes with many chats keeps only the most recent ones

_lock = threading.Lock()
_drawn: dict[tuple[Path, str], list[tuple[str, bool]]] = {}


def note(session_id: str, block_id: str, ready: bool = False) -> None:
    """Remember a board drawn in this session; ready=True for a board another tool drew ready-made."""
    if not session_id:
        return
    key = (default_root(), session_id)
    with _lock:
        _drawn.setdefault(key, []).append((block_id, ready))
        while len(_drawn) > MAX_SESSIONS:
            _drawn.pop(next(iter(_drawn)))


def take_marked(session_id: str) -> list[tuple[str, bool]]:
    """The boards drawn in this session since the last take or forget, oldest first, each with its ready mark;
    forgets them."""
    key = (default_root(), session_id)
    with _lock:
        return _drawn.pop(key, [])


def take(session_id: str) -> list[str]:
    """The ids of the boards drawn in this session since the last take or forget, oldest first; forgets them."""
    return [block_id for block_id, _ready in take_marked(session_id)]


def forget(session_id: str) -> None:
    """A new user message: what was drawn for the last one no longer matters."""
    key = (default_root(), session_id)
    with _lock:
        _drawn.pop(key, None)
