"""Telling a turn that runs from one that is only being closed (``_process_message_in_task``)."""
import asyncio


def _turn_abandoned(turn_task: asyncio.Task | None) -> bool:
    """Whether a turn's coroutine is being closed rather than run by its own task.

    Garbage collection closes a turn its loop left behind on whichever thread it happens to run, which
    may hold any lock: a plugin loader's registration lock deadlocked discovery when the error notice
    looked its platform up. Such a turn may only unwind. The running task tells, not ``GeneratorExit``:
    a scope reset in the wrong context replaces that with a ``ValueError`` on the way out."""
    try:
        return asyncio.current_task() is not turn_task
    except RuntimeError:  # no loop runs on this thread
        return True
