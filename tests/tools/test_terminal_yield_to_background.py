"""A user message sent while a foreground terminal command runs must not wait for the command.

``AIAgent.redirect()`` during tool execution degrades to ``steer()``, whose delivery rides
the tool result — so a long foreground command (a 5-minute ``sleep`` poller, a build) parked
the user's message until it exited. Now redirect() also asks the tool workers to YIELD: the
local terminal backend hands the still-running process to the process registry as a
notify-on-complete background session and returns immediately, without killing it.
"""
import json
import os
import threading
import time

import pytest

from agent.interrupt_control import InterruptControlMixin
from tools import context as interrupt_mod
from terminal_backends.process_registry import process_registry
from tools.terminal_tool import terminal_tool

pytestmark = pytest.mark.platforms("linux")


class _Agent(InterruptControlMixin):
    _executing_tools = True
    _interrupt_requested = False
    _pending_steer = None
    _pending_redirect = None
    api_mode = "chat_completions"

    def __init__(self):
        self._pending_steer_lock = threading.Lock()
        self._pending_redirect_lock = threading.Lock()
        self._tool_worker_threads = set()
        self._tool_worker_threads_lock = threading.Lock()
        self._execution_thread_id = None


# A minute of foreground work with a child process. Not a bare `sleep 60`: the terminal tool refuses a
# foreground command that only passes time, and this test is about a command that is doing something.
_LONG_COMMAND = "echo started; python3 -c 'import time; time.sleep(60)'; echo done"


@pytest.mark.live_system_guard_bypass
def test_redirect_mid_command_yields_it_to_background_without_killing_it(tmp_path, monkeypatch):
    """Real signal delivery is required: the registry SIGTERMs the shell first, so its
    ``sleep`` child is reparented to init before the registry reaps it from the descendant
    snapshot — the conftest guard's parent-chain walk can no longer see it under the test PID."""
    import psutil

    monkeypatch.setenv("HERMES_HOME", str(tmp_path))
    agent = _Agent()
    res = {}

    def worker():
        with agent._tool_worker_threads_lock:
            agent._tool_worker_threads.add(threading.current_thread().ident)
        t0 = time.monotonic()
        res["result"] = json.loads(terminal_tool(_LONG_COMMAND, task_id="yield-test", timeout=90))
        res["elapsed"] = time.monotonic() - t0

    t = threading.Thread(target=worker, daemon=True)
    t.start()
    time.sleep(1.5)
    assert agent.redirect("also, check the session ids") is True
    assert agent._pending_steer == "also, check the session ids"  # still delivered as a steer

    t.join(timeout=15)
    assert not t.is_alive(), "terminal tool still blocked on the command after redirect()"
    r = res["result"]
    try:
        assert r["status"] == "yielded_to_background"
        assert r["exit_code"] is None and "started" in r["output"]
        assert r["notify_on_complete"] is True
        # The process is alive and tracked: poll/wait/kill and the completion notification work.
        assert os.path.exists(f"/proc/{r['pid']}")
        assert process_registry.poll(r["session_id"])["status"] == "running"
        assert not interrupt_mod.consume_yield(t.ident)
        descendants = psutil.Process(r["pid"]).children(recursive=True)
        assert descendants, "the yielded shell should still own its child"
    finally:
        killed = process_registry.kill_process(r["session_id"])
    assert killed["status"] == "killed", killed
    # The shell exits on SIGTERM before its child does; the orphaned child must still be reaped.
    assert not any(process_registry._proc_alive(p) for p in descendants), "orphaned descendant survived kill"
    evt = process_registry.completion_queue.get(timeout=5)
    assert evt["session_id"] == r["session_id"]


def test_yield_request_without_steer_leaves_foreground_wait_alone():
    """No yield handler (internal env.execute consumers) -> the request is ignored and the
    command runs to completion; an unrelated stale yield bit must not leak into it either."""
    from terminal_backends.local import LocalEnvironment

    env = LocalEnvironment()
    try:
        interrupt_mod.request_yield(threading.current_thread().ident)
        result = env.execute("echo alpha; sleep 0.3; echo omega", timeout=10)
        assert result["returncode"] == 0
        assert "omega" in result["output"]
    finally:
        interrupt_mod.consume_yield(threading.current_thread().ident)
        env.cleanup()


def test_a_command_started_while_a_message_waits_yields_after_its_grace(tmp_path, monkeypatch):
    """The rest of the batch cannot hold the message either: a quick command still answers with its own
    result, a slow one moves to the background alive."""
    from agent import tool_executor

    monkeypatch.setenv("HERMES_HOME", str(tmp_path))
    monkeypatch.setattr(tool_executor, "YIELD_GRACE_S", 1.0)
    terminal_tool("true", task_id="yield-grace", timeout=30)  # the shell's first start is not the command's time
    agent = _Agent()
    assert agent.steer("are you there?")
    agent.yield_foreground_commands()
    res = {}

    def worker(name, command):
        with tool_executor._registered_tool_worker(agent):
            res[name] = json.loads(terminal_tool(command, task_id="yield-grace", timeout=30))

    for name, command in (("quick", "echo quick"), ("slow", "echo begun; python3 -c 'import time; time.sleep(4)'; echo over")):
        t = threading.Thread(target=worker, args=(name, command), daemon=True)
        t.start()
        t.join(timeout=20)
        assert not t.is_alive()
    assert (res["quick"]["exit_code"], res["quick"]["output"].strip()) == (0, "quick")
    assert res["slow"]["status"] == "yielded_to_background" and res["slow"]["exit_code"] is None
    # It ran once, to its own end, and that result is delivered.
    evt = process_registry.completion_queue.get(timeout=15)
    assert (evt["session_id"], evt["exit_code"]) == (res["slow"]["session_id"], 0)
    assert evt["output"].count("begun") == 1 and "over" in evt["output"]

    agent._drain_pending_steer()  # the turn has the message: later commands are not hurried
    with tool_executor._registered_tool_worker(agent) as tid:
        assert tid not in interrupt_mod._yield_threads


def test_a_command_that_ends_as_a_message_arrives_leaves_no_yield_for_the_next_one(monkeypatch):
    """The worker unregisters between the snapshot of running tools and their yield request."""
    from agent import interrupt_control
    agent, tid, real = _Agent(), 987654321, interrupt_control._request_yield
    agent._tool_worker_threads.add(tid)
    assert agent.steer("are you there?")

    def unregister():
        with agent._tool_worker_threads_lock:
            agent._tool_worker_threads.discard(tid)
        interrupt_mod.set_interrupt(False, tid)

    ending = threading.Thread(target=unregister)

    def racing(thread_id, **kwargs):
        ending.start()
        ending.join(.3)
        real(thread_id, **kwargs)

    monkeypatch.setattr(interrupt_control, "_request_yield", racing)
    agent.yield_foreground_commands()
    ending.join(5)
    assert interrupt_mod.consume_yield(tid) is False


def test_a_message_the_turn_already_read_hurries_no_later_command():
    """The turn can drain the message between ``steer()`` and the yield request that follows it."""
    from agent import tool_executor
    agent = _Agent()
    assert agent.steer("run the tests")
    assert agent._drain_pending_steer() == "run the tests"
    agent.yield_foreground_commands()
    with tool_executor._registered_tool_worker(agent) as tid:
        assert tid not in interrupt_mod._yield_threads
    assert not vars(agent).get("_person_steer_waiting")
