"""Run slots for delegated children: a task accepted beyond ``delegation.max_concurrent_children`` waits here for one.
A waiting child is already built and listed (``status: queued``); it starts in the order it was accepted."""

from __future__ import annotations

import threading
import time
from typing import Any, Callable

_POLL_SECONDS = 0.2  # stop flags are plain attributes on the child: nothing notifies the condition for them


class Ticket:
    def __init__(self, queue: RunQueue, cap: int, follows_parent: bool, child: Any, route: Any):
        self.queue, self.cap, self.follows_parent = queue, cap, follows_parent
        self.child, self.route, self.held_until = child, route, 0.0
        self.ready = self.started = self.done = self.queued = False

    def wait(self, stopped: Callable[[], bool]) -> bool:
        """Block until a slot is this task's; False when it was released, or stopped while queued, first. A task
        that never had to queue starts even when stopped, like any child that had a slot."""
        queue = self.queue
        with queue._cond:
            self.ready = True
            while not (self.done or (self.queued and stopped())):
                if queue._next() is self:
                    queue._waiting.remove(self)
                    queue._running += 1
                    self.started = True
                    queue._cond.notify_all()
                    return True
                queue._cond.wait(_POLL_SECONDS)
            return False

    def release(self) -> None:
        """Give the slot (or the place in line) back. Idempotent."""
        queue = self.queue
        with queue._cond:
            if self.done:
                return
            self.done = True
            if self.started:
                queue._running -= 1
            else:
                queue._waiting.remove(self)
            queue._cond.notify_all()


class RunQueue:
    def __init__(self) -> None:
        self._cond = threading.Condition()
        self._waiting: list[Ticket] = []
        self._running = 0

    def join(self, cap: int, *, follows_parent: bool = False, child: Any = None,
             route: Any = None) -> tuple[Ticket, bool]:
        """``(ticket, must_wait)``: a place at the back of the line, and whether no slot is free for it now."""
        with self._cond:
            ticket = Ticket(self, cap, follows_parent, child, route)
            now = time.time()
            ticket.queued = must_wait = self._running + sum(t.held_until <= now for t in self._waiting) >= cap
            self._waiting.append(ticket)
            return ticket, must_wait

    def _next(self) -> Any:
        now = time.time()  # a held ticket lets the ones behind it pass
        return next((t for t in self._waiting if t.ready and t.held_until <= now and self._running < t.cap), None)

    def hold(self, route: Any, until: float) -> list:
        """Keep the queued tasks on *route* from starting before *until*; returns their children. A task accepted
        later is not held, so a new spawn can still find out that the provider answers again."""
        with self._cond:
            held = [t for t in self._waiting if t.queued and t.route == route]
            for ticket in held:
                ticket.held_until = max(ticket.held_until, until)
            return [t.child for t in held]


# Detached (background) children of this process. Joined runs use a queue of their own: a nested orchestrator
# waiting on its children while holding a shared slot would deadlock them.
BACKGROUND = RunQueue()


def stop_requested(child: Any, parent: Any = None) -> bool:
    return any(getattr(agent, flag, False) is True for agent, flag in (
        (child, "_delegate_stop_requested"), (child, "_interrupt_requested"), (parent, "_interrupt_requested")))
