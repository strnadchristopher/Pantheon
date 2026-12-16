"""A harness hook refuses waits that only hold the turn: ``process_manage wait`` is cut to
WAIT_BOUND_SECONDS and promoted to notify_on_complete where a completion can reach the caller, and a
foreground ``terminal`` command that only passes time (long ``sleep``, ``while``/``until`` + ``sleep``)
is refused before it runs."""

import json
import time

import pytest

from tools import process_manage_tool
import terminal_backends.process_registry as pr
import tools.process_registry_wait_policy as policy
from tools.terminal_tool_guards import _blocking_wait_reason, blocking_wait_block


@pytest.fixture
def home(tmp_path, monkeypatch):
    h = tmp_path / ".hermes"
    h.mkdir()
    monkeypatch.setenv("HERMES_HOME", str(h))
    return h


@pytest.fixture
def sleeper(home, tmp_path):
    session = pr.process_registry.spawn_local("sleep 60", cwd=str(tmp_path), task_id="t-bound")
    session.notify_on_complete = False
    yield session
    pr.process_registry.kill_process(session.id)


def _wait(sid, timeout=600):
    return json.loads(process_manage_tool._handle_process({"action": "wait", "session_id": sid, "timeout": timeout}))


def _disable(home, monkeypatch, tmp_path):
    managed = tmp_path / "managed"
    managed.mkdir()
    (managed / "config.yaml").write_text("terminal:\n  process_wait_auto_notify: false\n", encoding="utf-8")
    monkeypatch.setenv("HERMES_MANAGED_DIR", str(managed))


def test_wait_returns_within_the_bound_and_promotes(sleeper):
    start = time.monotonic()
    result = _wait(sleeper.id, timeout=600)
    # The claim is "the bound, not the 600 s that were asked for". A tenth of the request tells
    # those apart on any machine; bound + 3 s did not on a loaded one (8.9 s measured).
    assert time.monotonic() - start < 60
    assert result["status"] == "timeout" and result["process_running"] is True
    assert result["notify_on_complete"] is True and sleeper.notify_on_complete is True
    note = result["timeout_note"]
    assert "Do NOT call process_manage wait or poll" in note and "sleep" in note
    assert "end your turn" in note and "message" in note


def test_wait_on_an_exited_process_is_unchanged(home, tmp_path):
    session = pr.process_registry.spawn_local("true", cwd=str(tmp_path), task_id="t-exited")
    session.notify_on_complete = False
    result = _wait(session.id, timeout=30)
    assert result["status"] == "exited" and "notify_on_complete" not in result


def test_process_exiting_inside_the_window_returns_the_exit(home, tmp_path):
    session = pr.process_registry.spawn_local("sleep 1", cwd=str(tmp_path), task_id="t-quick")
    session.notify_on_complete = False
    result = _wait(session.id, timeout=600)
    assert result["status"] == "exited"
    assert session.notify_on_complete is False


def test_wait_where_completion_cannot_be_delivered_still_blocks(sleeper, monkeypatch):
    monkeypatch.setattr(policy, "_can_deliver_completion", lambda: False)
    seen = {}
    real_wait = pr.process_registry.wait
    monkeypatch.setattr(pr.process_registry, "wait", lambda sid, timeout=None: seen.setdefault("t", timeout) and real_wait(sid, timeout=1))
    result = _wait(sleeper.id, timeout=600)
    assert seen["t"] == 600  # not cut to the bound
    assert result["status"] == "timeout" and "notify_on_complete" not in result
    assert sleeper.notify_on_complete is False


def test_config_switch_turns_the_wait_bound_off(sleeper, home, tmp_path, monkeypatch):
    _disable(home, monkeypatch, tmp_path)
    seen = {}
    real_wait = pr.process_registry.wait
    monkeypatch.setattr(pr.process_registry, "wait", lambda sid, timeout=None: seen.setdefault("t", timeout) and real_wait(sid, timeout=1))
    result = _wait(sleeper.id, timeout=600)
    assert seen["t"] == 600 and "notify_on_complete" not in result and sleeper.notify_on_complete is False


def test_bound_never_raises_a_shorter_request():
    assert policy.bounded_wait_timeout(2) == 2
    assert policy.bounded_wait_timeout(600) == policy.WAIT_BOUND_SECONDS
    assert policy.bounded_wait_timeout(None) == policy.WAIT_BOUND_SECONDS


REFUSED = {
    "long_sleep_then_tail": "sleep 420; tail -n 20 some.log",
    "sleep_31": "sleep 31",
    "sums_over_30": "sleep 20; sleep 11",
    "sums_across_and": "ls && sleep 25 && sleep 10",
    "minutes_suffix": "sleep 1m",
    "hours_suffix": "sleep 2h",
    "decimal_over": "sleep 30.5",
    "two_args_sum": "sleep 20 20",
    "absolute_path_sleep": "/bin/sleep 120",
    "while_loop": "while true; do sleep 5; done",
    "until_loop": "until [ -f /tmp/done ]; do sleep 1; done",
    "while_in_subshell": "(while kill -0 123; do sleep 2; done)",
    "while_inside_for": "for i in 1 2; do while true; do sleep 1; done; done",
    "while_multiline": "while true\ndo\n  sleep 1\ndone",
    "sleep_as_loop_condition": "while sleep 1; do echo x; done",
}
ALLOWED = {
    "sleep_30": "sleep 30",
    "sleep_5": "sleep 5; echo hi",
    "sums_to_30": "sleep 10; sleep 10; sleep 10",
    "decimal": "sleep 0.5m",
    "for_loop": "for i in 1 2 3; do sleep 20; done",
    "background_sleep_in_command": "sleep 60 &",
    "single_quoted": "echo 'sleep 600'",
    "double_quoted": 'echo "sleep 600"',
    "ssh_quoted": 'ssh host "sleep 60"',
    "ssh_unquoted_is_remote": "ssh host sleep 60",
    "bash_c_quoted": "bash -c 'while true; do sleep 1; done'",
    "comment": "ls  # sleep 600",
    "comment_line": "# sleep 600\nls",
    "heredoc": "cat <<'EOF'\nwhile true; do sleep 1; done\nsleep 600\nEOF",
    "variable_duration": "sleep $N",
    "no_sleep": "make test",
    "word_containing_sleep": "echo sleepy; ls sleep_dir",
    "timeout_caps_it": "timeout 5 sleep 100",
    "while_without_sleep": "while read l; do echo $l; done < f",
}


@pytest.mark.parametrize("name", REFUSED)
def test_refuses(name):
    assert _blocking_wait_reason(REFUSED[name]) is not None, REFUSED[name]


@pytest.mark.parametrize("name", ALLOWED)
def test_allows(name):
    assert _blocking_wait_reason(ALLOWED[name]) is None, ALLOWED[name]


def test_block_message_says_what_to_do(home):
    blocked = json.loads(blocking_wait_block(command="sleep 420; tail x", background=False))
    assert blocked["status"] == "blocked" and blocked["exit_code"] == 1
    assert "background=true" in blocked["error"] and "notify_on_complete=true" in blocked["error"]
    assert "process_manage wait once" in blocked["error"]


def test_background_command_is_never_refused(home):
    assert blocking_wait_block(command="sleep 420", background=True) is None
    assert blocking_wait_block(command="while true; do sleep 1; done", background=True) is None


def test_not_refused_where_completion_cannot_be_delivered(home, monkeypatch):
    monkeypatch.setattr(policy, "_can_deliver_completion", lambda: False)
    assert blocking_wait_block(command="sleep 420", background=False) is None


def test_config_switch_turns_the_sleep_guard_off(home, tmp_path, monkeypatch):
    assert blocking_wait_block(command="sleep 420", background=False) is not None
    _disable(home, monkeypatch, tmp_path)
    assert blocking_wait_block(command="sleep 420", background=False) is None
