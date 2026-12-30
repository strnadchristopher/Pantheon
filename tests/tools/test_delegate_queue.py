"""A swarm wider than delegation.max_concurrent_children queues: never more than the cap running, one result per
task, a finite limit, and queued children that stop, list and recover like running ones."""

import json
import queue
import threading
import time
from types import SimpleNamespace

import pytest

from agent.subagents import spawn
from agent.subagents import background, registry
from agent.subagents.batch import _execute_and_aggregate
from agent.subagents.run_queue import BACKGROUND, RunQueue
from terminal_backends.process_registry import process_registry


class _Child:
    """Runs until ``release``; records how many of its siblings ran at once."""

    running = peak = 0
    lock = threading.Lock()

    def __init__(self, index):
        self._subagent_id = f"sa-queue-{index}"
        self.session_id = f"queue-child-{index}"
        self.model = "test-model"
        self.tool_progress_callback = None
        self._delegate_saved_tool_names = []
        self._delegate_output_schema = None
        self._credential_pool = None
        self._interrupt_requested = False
        self.started, self.release, self.closed = threading.Event(), threading.Event(), threading.Event()
        self.steers = []
        self.limit_resets_at = None

    def on_route(self, name, fallback=None):
        self._delegate_resume = {"endpoint": [name, None]}
        self._fallback_chain = fallback or []
        return self

    def run_conversation(self, **_kwargs):
        with _Child.lock:
            _Child.running += 1
            _Child.peak = max(_Child.peak, _Child.running)
        self.prompt = str(_kwargs.get("user_message"))
        self.started.set()
        try:
            while not self.release.wait(0.02):
                if self._interrupt_requested:
                    return {"final_response": "", "completed": False, "interrupted": True, "api_calls": 1, "messages": []}
            if self.limit_resets_at:
                return {"final_response": "", "completed": False, "failed": True, "error": "usage limit reached",
                        "failure_reason": "rate_limit", "failure_resets_at": self.limit_resets_at, "api_calls": 1,
                        "messages": []}
            return {"final_response": "done", "completed": True, "api_calls": 1, "messages": []}
        finally:
            with _Child.lock:
                _Child.running -= 1

    def interrupt(self, *_args, **_kwargs):
        self._interrupt_requested = True

    hard_interrupt = interrupt

    def steer(self, text):
        self.steers.append(text)
        return True

    def get_activity_summary(self):
        return {"api_call_count": 1, "current_tool": None, "seconds_since_activity": 0}

    def close(self):
        self.closed.set()


class _Parent:
    def __init__(self, session_id="queue-parent"):
        self.session_id = session_id
        self._active_children, self._active_children_lock = [], threading.Lock()
        self._interrupt_requested = False
        self._delegate_depth = 0
        self._current_task_id = session_id
        self._delegate_spinner = None
        self._memory_manager = None
        self.tool_progress_callback = None
        self.session_estimated_cost_usd = 0.0
        self.session_cost_source = "none"
        self.session_cost_status = "unknown"

    def _touch_activity(self, *_args):
        pass


@pytest.fixture
def results(tmp_path, monkeypatch):
    monkeypatch.setenv("HERMES_HOME", str(tmp_path))
    monkeypatch.delenv("HERMES_IGNORE_USER_CONFIG", raising=False)
    (tmp_path / "config.yaml").write_text(
        "delegation:\n  max_concurrent_children: 2\n  worktree_isolation: false\n", encoding="utf-8")
    background._reset_for_tests()
    BACKGROUND.__init__()
    _Child.running = _Child.peak = 0
    completions = queue.Queue()
    monkeypatch.setattr(process_registry, "completion_queue", completions)
    yield completions
    background.interrupt_all("test teardown")
    deadline = time.monotonic() + 5
    while background.active_count() and time.monotonic() < deadline:
        time.sleep(0.02)
    if background._executor is not None:
        background._executor.shutdown(wait=True)
    background._reset_for_tests()


def _batch(parent, children):
    return spawn._Batch(
        parent_agent=parent, task_list=[{"goal": f"swarm task {i}"} for i in range(len(children))],
        children=[(i, {"goal": f"swarm task {i}"}, child) for i, child in enumerate(children)],
        context=None, top_role="leaf", max_children=2,
        creds={"model": "test-model"}, live_deleg_id=None, live_writers=[], live_paths=[], origin_wake_sid="",
        origin_ui_session_id="", origin_owner_transport=None, origin_owner_session_record=None,
        origin_session_history_delivery=False, overall_start=time.monotonic())


def _dispatch(batch):
    return json.loads(spawn._run_batch(batch, background=True))


def _completion(completions):
    """The unit's final event, past any early per-task failure notice."""
    while True:
        event = completions.get(timeout=10)
        if not event.get("task_failure_notice"):
            return event


def _wait(predicate):
    deadline = time.monotonic() + 10
    while not predicate():
        assert time.monotonic() < deadline
        time.sleep(0.01)


def _statuses():
    return {r["subagent_id"]: r["status"] for r in registry.list_active_subagents()}


def test_six_tasks_over_a_cap_of_two_never_exceed_it_and_deliver_once(results):
    children = [_Child(i) for i in range(6)]
    handle = _dispatch(_batch(_Parent(), children))
    assert handle["status"] == "dispatched" and handle["queued"] == 4
    _wait(lambda: _Child.running == 2)
    assert sorted(_statuses().values()) == ["queued"] * 4 + ["running"] * 2
    for child in children:  # FIFO: each release lets exactly the next one in
        assert child.started.wait(10)
        child.release.set()
    event = results.get(timeout=10)
    assert sorted(r["task_index"] for r in event["results"]) == list(range(6))
    assert {r["status"] for r in event["results"]} == {"completed"}
    assert _Child.peak == 2
    assert results.empty() and not _statuses()


def test_the_limit_counts_running_and_queued_across_calls(results):
    first = [_Child(i) for i in range(8)]
    assert _dispatch(_batch(_Parent(), first))["status"] == "dispatched"
    refused = [_Child(i) for i in range(10, 13)]
    handle = _dispatch(_batch(_Parent(), refused))
    assert handle["status"] == "rejected" and "limit of 10" in handle["error"]
    assert all(child.closed.is_set() and not child.started.is_set() for child in refused)
    fits = [_Child(20), _Child(21)]
    assert _dispatch(_batch(_Parent(), fits))["status"] == "dispatched"


def test_a_task_list_longer_than_the_limit_is_refused_before_anything_is_built(results):
    out = json.loads(spawn.delegate_task(
        tasks=[{"goal": f"goal {i} with enough words"} for i in range(11)], parent_agent=_Parent()))
    assert "limit of running plus queued is 10" in out["error"]


def test_a_queued_child_stops_without_ever_starting(results):
    children = [_Child(i) for i in range(4)]
    _dispatch(_batch(_Parent(), children))
    _wait(lambda: _Child.running == 2)
    assert registry.interrupt_subagent(children[2]._subagent_id)
    _wait(lambda: children[2]._subagent_id not in _statuses())
    for child in children:
        child.release.set()
    event = results.get(timeout=10)
    by_index = {r["task_index"]: r["status"] for r in event["results"]}
    assert by_index == {0: "completed", 1: "completed", 2: "interrupted", 3: "completed"}
    assert not children[2].started.is_set() and children[2].closed.is_set()


def test_session_close_stops_queued_children_and_frees_every_slot(results):
    parent = _Parent()
    children = [_Child(i) for i in range(5)]
    _dispatch(_batch(parent, children))
    _wait(lambda: _Child.running == 2)
    parent._interrupt_requested = True  # a turn stop leaves detached children, queued ones included
    assert not any(child._interrupt_requested for child in children)
    background.interrupt_for_session(parent_session_id=parent.session_id)
    event = results.get(timeout=10)
    assert [r["status"] for r in event["results"]] == ["interrupted"] * 5
    assert not any(child.started.is_set() for child in children[2:])
    _wait(lambda: all(child.closed.is_set() for child in children))
    assert results.empty() and not _statuses()
    assert (BACKGROUND._running, BACKGROUND._waiting) == (0, [])


def test_a_restart_reports_queued_tasks_once_and_starts_none(results, monkeypatch):
    children = [_Child(i) for i in range(4)]
    handle = _dispatch(_batch(_Parent(), children))
    _wait(lambda: _Child.running == 2)
    # A restarted process sees only the ledger row, owned by a process that is gone.
    monkeypatch.setattr(background, "_owner_liveness", lambda: lambda _pid, _started: False)
    assert background.recover_abandoned_delegations() == 1
    assert background.recover_abandoned_delegations() == 0
    restored = queue.Queue()
    background.restore_undelivered_completions(restored)
    event = restored.get(timeout=10)
    assert event["delegation_id"] == handle["delegation_id"] and event["status"] == "unknown"
    assert len(event["goals"]) == 4 and restored.empty()
    assert not any(child.started.is_set() for child in children[2:])


def test_a_joined_call_wider_than_the_cap_returns_every_result_in_the_call(results):
    children = [_Child(i) for i in range(6)]
    for child in children:
        child.release.set()
    batch = _batch(_Parent(), children)
    out = _execute_and_aggregate(batch)
    assert [r["status"] for r in out["results"]] == ["completed"] * 6 and _Child.peak <= 2


def test_stopping_a_joined_parent_never_starts_its_queued_children(results):
    parent, children = _Parent(), [_Child(i) for i in range(5)]
    out = SimpleNamespace(value=None)
    worker = threading.Thread(target=lambda: setattr(out, "value", _execute_and_aggregate(_batch(parent, children))))
    worker.start()
    _wait(lambda: _Child.running == 2)
    parent._interrupt_requested = True
    for child in children[:2]:
        child.interrupt()
    worker.join(timeout=15)
    assert not worker.is_alive()
    assert [r["status"] for r in out.value["results"]] == ["interrupted"] * 5
    assert not any(child.started.is_set() for child in children[2:])


def test_steer_all_reaches_only_the_callers_children_and_queued_ones_start_with_it(results):
    mine, theirs = _Parent("steer-mine"), _Parent("steer-theirs")
    own, other = [_Child(i) for i in range(3)], [_Child(i) for i in range(10, 12)]
    _dispatch(_batch(mine, own))
    _dispatch(_batch(theirs, other))
    _wait(lambda: own[0].started.is_set() and own[1].started.is_set())
    out = json.loads(registry._handle_control_action("steer", "all", "use the v2 API", mine))
    assert {r["subagent_id"]: r["status"] for r in out["results"]} == {
        own[0]._subagent_id: "steered", own[1]._subagent_id: "steered", own[2]._subagent_id: "added_to_task"}
    assert [c.steers for c in own] == [["use the v2 API"], ["use the v2 API"], []]
    for child in own + other:
        child.release.set()
    results.get(timeout=10), results.get(timeout=10)
    assert "use the v2 API" in own[2].prompt
    assert all(not c.steers and "v2" not in c.prompt for c in other)


def test_a_provider_limit_holds_queued_tasks_on_that_route_only_until_the_reset(results):
    parent = _Parent()
    limited = [_Child(0).on_route("anthropic"), _Child(1).on_route("anthropic")]
    queued = [_Child(2).on_route("anthropic"), _Child(3).on_route("openai"),
              _Child(4).on_route("anthropic", fallback=[{"provider": "openai"}])]
    _dispatch(_batch(parent, limited + queued))
    _wait(lambda: _Child.running == 2)
    resets_at = time.time() + 2
    limited[0].limit_resets_at = resets_at
    for child in queued[1:]:
        child.release.set()
    limited[0].release.set()
    # The other route and the child with somewhere else to go pass the held one.
    assert queued[1].started.wait(10) and queued[2].started.wait(10)
    limited[1].release.set()
    _wait(lambda: len(_statuses()) == 1)
    assert not queued[0].started.is_set()
    row, = registry._list_payload(parent)["subagents"]
    assert (row["status"], row["held_until"]) == ("queued", resets_at)
    assert queued[0].started.wait(10) and time.time() >= resets_at
    queued[0].release.set()
    event = _completion(results)
    assert [r["status"] for r in sorted(event["results"], key=lambda r: r["task_index"])] == [
        "failed", "completed", "completed", "completed", "completed"]


def test_a_held_task_can_still_be_stopped_and_a_joined_call_is_never_held(results):
    children = [_Child(i).on_route("anthropic") for i in range(3)]
    children[0].limit_resets_at = time.time() + 3600
    _dispatch(_batch(_Parent(), children))
    _wait(lambda: _Child.running == 2)
    children[0].release.set()
    children[1].release.set()
    _wait(lambda: len(_statuses()) == 1 and _Child.running == 0)
    assert registry.interrupt_subagent(children[2]._subagent_id)
    assert {r["status"] for r in _completion(results)["results"]} == {"failed", "completed", "interrupted"}
    assert not children[2].started.is_set()

    joined = [_Child(i).on_route("anthropic") for i in range(10, 13)]
    joined[0].limit_resets_at = time.time() + 3600
    for child in joined:
        child.release.set()
    out = _execute_and_aggregate(_batch(_Parent("joined"), joined))
    assert [r["status"] for r in out["results"]] == ["failed", "completed", "completed"]


def test_a_ticket_released_before_its_turn_does_not_block_the_line():
    line = RunQueue()
    (first, _), (second, waits), (third, _) = line.join(1), line.join(1), line.join(1)
    assert waits and first.wait(lambda: False)
    second.release()
    first.release()
    assert third.wait(lambda: False)
