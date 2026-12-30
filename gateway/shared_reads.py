"""One build answers every client that asks for the same page at the same time.

A sidebar refresh reaches every open client at once, and each used to rebuild the same page in its own worker,
so the page's cost was paid once per client. A caller never gets a page whose build started before it asked: it
starts one, or it waits for the running one and shares the next. So a client that just changed a chat sees the change,
and the wait is at most two builds however many clients ask.
"""
from __future__ import annotations

import asyncio
import contextvars
import functools
from collections.abc import Awaitable, Callable, Hashable
from concurrent.futures import ThreadPoolExecutor
from typing import Any, ParamSpec, TypeVar

from persistence.core.answering import awaited_task, handed_over

_P = ParamSpec("_P")
_R = TypeVar("_R")

# The loop's default executor has ``cpus + 4`` workers for everything a send does, so a slow disk fills it with
# writers. Lists only read, and builds are shared, so a few workers of their own are enough and always free.
_list_workers = ThreadPoolExecutor(max_workers=4, thread_name_prefix="session-list")


async def list_thread(call: Callable[_P, _R], /, *args: _P.args, **kwargs: _P.kwargs) -> _R:
    """``answering.to_thread`` on the workers only session lists use."""
    run = functools.partial(contextvars.copy_context().run, handed_over(call), *args, **kwargs)
    return await asyncio.get_running_loop().run_in_executor(_list_workers, run)


class SharedReads:
    """Loop-confined: every method runs on the event loop that owns the clients."""

    def __init__(self) -> None:
        self._running: dict[Hashable, asyncio.Task[Any]] = {}
        self._queued: dict[Hashable, asyncio.Task[Any]] = {}

    async def read(self, key: Hashable, build: Callable[[], Awaitable[Any]]) -> Any:
        """*build*'s result, shared by the callers of *key*; none of them may change it."""
        task = self._queued.get(key)
        if task is None:
            task = asyncio.get_running_loop().create_task(
                awaited_task(self._build(key, build, self._running.get(key))))
            task.add_done_callback(lambda done: done.cancelled() or done.exception())  # every caller may be gone
            self._queued[key] = task
        return await asyncio.shield(task)  # one caller leaving must not cancel the others' page

    async def _build(self, key: Hashable, build: Callable[[], Awaitable[Any]],
                     before: asyncio.Task[Any] | None) -> Any:
        if before is not None:
            await asyncio.wait({before})
        task = self._running[key] = self._queued.pop(key)
        try:
            return await build()
        finally:
            if self._running.get(key) is task:
                del self._running[key]


def shared_reads(authority: Any) -> SharedReads:
    """The one ``SharedReads`` of *authority* (one profile)."""
    return authority.__dict__.setdefault("_shared_reads", SharedReads())
