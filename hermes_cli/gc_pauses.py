"""Keep Python's automatic full garbage collections short in a long-lived gateway.

A full collection walks every tracked object with the GIL held, so it stops every thread. On a live gateway
the automatic ones ran every 4 to 8 minutes and each froze it for 0.9 to 2.3 s. While installed, whatever
survives a full collection is frozen (``gc.freeze``), so the next one walks only objects made since.

Frozen objects are still freed by reference counting. Frozen objects that later become a dead reference cycle
are not, until ``collect_everything`` thaws the heap: ``mem_trim`` calls it when the process is idle, under
memory pressure, and at least every ``WHOLE_HEAP_COLLECT_SECONDS`` in a gateway that is never idle.
"""

from __future__ import annotations

import gc
import time

WHOLE_HEAP_COLLECT_SECONDS = 3600.0
_last_whole_collect: float | None = None  # None while not installed


def _freeze_survivors(phase: str, info: dict) -> None:
    if phase == "stop" and info["generation"] == 2:
        gc.freeze()


def install() -> None:
    """Start freezing survivors. Idempotent; a no-op when ``context.memory_trim.enabled`` is false, because
    nothing would then thaw the heap."""
    global _last_whole_collect
    from hermes_cli.mem_trim import trimming_enabled
    if _last_whole_collect is None and trimming_enabled():
        _last_whole_collect = time.monotonic()
        gc.callbacks.append(_freeze_survivors)


def uninstall() -> None:
    global _last_whole_collect
    if _last_whole_collect is not None:
        _last_whole_collect = None
        gc.callbacks.remove(_freeze_survivors)
        gc.unfreeze()


def whole_collect_overdue() -> bool:
    return (_last_whole_collect is not None
            and time.monotonic() - _last_whole_collect >= WHOLE_HEAP_COLLECT_SECONDS)


def collect_everything() -> int:
    """Full collection that includes the frozen heap. Stops every thread for as long as it runs."""
    global _last_whole_collect
    if _last_whole_collect is not None:
        _last_whole_collect = time.monotonic()
        gc.unfreeze()
    return gc.collect()
