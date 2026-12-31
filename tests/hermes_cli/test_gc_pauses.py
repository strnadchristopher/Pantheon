"""Automatic full collections skip what already survived one, and dead cycles are still reclaimed."""

import gc
import weakref

import pytest

from hermes_cli import gc_pauses, mem_trim


class Node:
    pass


@pytest.fixture
def installed(monkeypatch):
    monkeypatch.setattr(mem_trim, "_config_settings", lambda: (True, 0.0, 1, 0.0))
    monkeypatch.setattr(mem_trim, "_last_trim_monotonic", 0.0)
    monkeypatch.setattr(mem_trim, "_malloc_trim", None)
    monkeypatch.setattr(mem_trim, "_probe_done", True)
    gc_pauses.install()
    yield
    gc_pauses.uninstall()


def _frozen_then_dead_cycle():
    node = Node()
    node.me = node
    gc.collect()  # survives, so it is frozen
    return weakref.ref(node)


def test_a_full_collection_does_not_walk_earlier_survivors_again(installed):
    survivor = Node()
    gc.collect()
    assert not any(o is survivor for o in gc.get_objects())  # get_objects lists only what a collection walks
    assert _frozen_then_dead_cycle()() is not None
    gc_pauses.uninstall()
    assert any(o is survivor for o in gc.get_objects())


def test_memory_pressure_reclaims_frozen_dead_cycles(installed):
    dead = _frozen_then_dead_cycle()
    gc.collect()
    assert dead() is not None
    mem_trim.trim_memory(force=True, reason="agent_cache_pressure")
    assert dead() is None


def test_a_gateway_that_is_never_idle_still_reclaims_them(installed, monkeypatch):
    from agent import review_idle_queue
    queue = review_idle_queue.ReviewIdleQueue()
    queue.note_turn_started()
    monkeypatch.setattr(review_idle_queue, "QUEUE", queue)
    dead = _frozen_then_dead_cycle()
    mem_trim.trim_memory_when_idle(reason="test")
    assert dead() is not None  # a turn is running and nothing is overdue: no pause
    monkeypatch.setattr(gc_pauses, "_last_whole_collect",
                        gc_pauses._last_whole_collect - gc_pauses.WHOLE_HEAP_COLLECT_SECONDS)
    mem_trim.trim_memory_when_idle(reason="test")
    assert dead() is None


def test_the_kill_switch_leaves_collection_alone(monkeypatch):
    monkeypatch.setattr(mem_trim, "_config_settings", lambda: (False, 0.0, 1, 0.0))
    before = list(gc.callbacks)
    gc_pauses.install()
    assert gc.callbacks == before
