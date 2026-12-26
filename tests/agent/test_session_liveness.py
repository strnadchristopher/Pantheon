"""Exercise the ledger and the conversation turn's bounded continuation."""

import json
from types import SimpleNamespace
from unittest.mock import MagicMock, patch

import pytest

from agent import activity_ledger
from agent.activity_ledger import ActivityEvent, ActivityKind, ActivityLedger, project_activity
from agent.continuation_liveness import NUDGE, promises_continuation
from tests.agent.test_run_agent import _mock_response
from run_agent import AIAgent


@pytest.mark.parametrize("reply", [
    "I'll keep working.",
    "The first phase passed. I’ll report back after the build.",
    "Working on it.",
    "Running now.",
    "I’m still monitoring in the background.",
    "We will carry on with the investigation.",
    "The build is running now.",
    "The checks are still running.",
    "I’m on the job.",
    "Done with step one. Next: I run the tests",
])
def test_detects_promise_of_ongoing_work(reply):
    assert promises_continuation(reply)


@pytest.mark.parametrize("reply", [
    "The tests passed.",
    "If you send a log, I'll keep working.",
    "```text\nI'll report back.\n```",
    "> I'll keep working.",
    "The tool showed `running now` before it exited.",
    "You can monitor it locally.",
])
def test_ignores_completed_conditional_or_quoted_work(reply):
    assert not promises_continuation(reply)


def test_evidence_drives_each_state_and_call_completion():
    model = ActivityEvent(ActivityKind.MODEL_STARTED, "test-model", 10, "a")
    tool = ActivityEvent(ActivityKind.TOOL_STARTED, "terminal", 12, "b")
    stall = ActivityEvent(ActivityKind.CALL_STALLED, "terminal", 13, "b", "Expected bound exceeded")
    done = ActivityEvent(ActivityKind.TOOL_FINISHED, "terminal", 14, "b")
    model_done = ActivityEvent(ActivityKind.MODEL_FINISHED, "test-model", 15, "a")
    assert project_activity([])["state"] == "idle"
    working = project_activity([model, tool], now=20)
    assert (working["state"], working["name"], working["seconds_since_activity"]) == ("working", "terminal", 8)
    assert working["last_model_call"]["name"] == "test-model"
    assert working["last_tool_call"]["name"] == "terminal"
    assert project_activity([model, tool, stall])["state"] == "stalled"
    assert project_activity([model, tool, stall, done])["state"] == "working"
    waiting = project_activity([model, tool, stall, done, model_done], waiting=("proc_test",))
    assert (waiting["state"], waiting["name"]) == ("waiting_on_background", "proc_test")


@pytest.fixture
def loop_agent(tmp_path, monkeypatch):
    monkeypatch.setenv("HERMES_HOME", str(tmp_path))
    with (
        patch("tools.schemas.get_tool_definitions", return_value=[]),
        patch("tools.schemas.check_toolset_requirements", return_value={}),
        patch("agent.process_bootstrap.OpenAI"),
    ):
        agent = AIAgent(
            api_key="test-key-1234567890", base_url="http://127.0.0.1:8000/v1", model="fake-model",
            provider="openai", quiet_mode=True, skip_context_files=True, skip_memory=True,
            skip_background_review=True,
        )
    agent.client = MagicMock()
    agent._cached_system_prompt = "You are helpful."
    agent._use_prompt_caching = False
    agent.compression_enabled = False
    agent.save_trajectories = False
    return agent


@pytest.mark.parametrize("second_reply", ["I still need the logs to proceed.", "I'll report back later."])
def test_fake_model_is_nudged_once_and_retry_exhaustion_stays_visible(loop_agent, second_reply):
    create = loop_agent.client.chat.completions.create
    create.side_effect = [
        _mock_response(content="I’ll keep working and report back."),
        _mock_response(content=second_reply),
    ]
    result = loop_agent.run_conversation("Investigate this issue.")
    assert result["final_response"] == second_reply
    assert create.call_count == 2
    assert any(message["content"] == NUDGE for message in create.call_args.kwargs["messages"])
    events = ActivityLedger(loop_agent.session_id).recent()
    flags = [event for event in events if event.kind is ActivityKind.FALSE_CONTINUATION]
    still_promising = promises_continuation(second_reply)
    assert len(flags) == (2 if still_promising else 1)
    assert project_activity(events)["state"] == ("stalled" if still_promising else "idle")


def test_detector_can_be_disabled(loop_agent, tmp_path):
    (tmp_path / "config.yaml").write_text("agent: {turn_liveness: {false_continuation: false}}\n", encoding="utf-8")
    create = loop_agent.client.chat.completions.create
    create.return_value = _mock_response(content="I'll report back.")
    assert loop_agent.run_conversation("Check this.")["final_response"] == "I'll report back."
    assert create.call_count == 1
    assert all(event.kind is not ActivityKind.FALSE_CONTINUATION for event in ActivityLedger(loop_agent.session_id).recent())


def test_an_overdue_tool_is_visible_while_in_flight_and_clears_on_return(loop_agent, tmp_path):
    import threading

    from agent.activity_ledger import observe_call

    (tmp_path / "config.yaml").write_text("agent: {turn_liveness: {tool_bound_s: 0.05}}\n", encoding="utf-8")
    notified = threading.Event()
    loop_agent._emit_diagnostic_status = lambda message: notified.set()
    ledger = ActivityLedger(loop_agent.session_id)
    with observe_call(loop_agent, ActivityKind.TOOL_STARTED, "synthetic tool"):
        assert notified.wait(5)
        assert project_activity(ledger.recent())["state"] == "stalled"
    assert project_activity(ledger.recent())["state"] == "idle"


def test_a_quiet_foreground_call_is_bounded_by_its_own_timeout_not_the_generic_deadline(loop_agent, tmp_path):
    """``sleep 540; ssh …`` with ``timeout=600`` emits nothing for nine minutes: still working, because
    its bound is the declared timeout plus grace. The same call without its own budget is overdue."""
    import threading

    import tools.terminal_tool  # registers the terminal's declared deadline
    from agent.activity_ledger import observe_tool_call

    (tmp_path / "config.yaml").write_text("timeouts: {tools: {sequential_call: 0.1}}\n", encoding="utf-8")
    notified = threading.Event()
    loop_agent._emit_diagnostic_status = lambda message: notified.set()
    loop_agent.steer = lambda message: None
    ledger = ActivityLedger(loop_agent.session_id)
    with observe_tool_call(loop_agent, "terminal", {"command": "sleep 2", "timeout": 2}, 0.1):
        assert not notified.wait(0.6)
        assert project_activity(ledger.recent())["state"] == "working"
    with observe_tool_call(loop_agent, "terminal", {"command": "sleep 2", "background": True}, 0.1):
        assert notified.wait(5)
        assert project_activity(ledger.recent())["state"] == "stalled"
    assert project_activity(ledger.recent())["state"] == "idle"


def test_notifying_process_is_a_real_continuation(loop_agent, tmp_path):
    from agent.session_liveness import session_activity
    from terminal_backends.process_registry import process_registry

    job = process_registry.spawn_local("exec sleep 30", cwd=str(tmp_path), session_key=loop_agent.session_id)
    job.notify_on_complete = True
    try:
        create = loop_agent.client.chat.completions.create
        create.return_value = _mock_response(content="I'll report back when the job finishes.")
        result = loop_agent.run_conversation("Check whether the job finished.")
        assert result["api_calls"] == 1
        snapshot = session_activity(loop_agent.session_id)
        assert (snapshot["state"], snapshot["name"]) == ("waiting_on_background", job.id)
        assert all(event["kind"] != "false_continuation" for event in snapshot["events"])
    finally:
        process_registry.kill_process(job.id)


def test_worktree_receipt_includes_files_committed_during_turn(tmp_path, monkeypatch):
    from subprocess import DEVNULL, run

    from agent.activity_workspace import observe_workspace

    home = tmp_path / "home"
    monkeypatch.setenv("HERMES_HOME", str(home))
    repo = tmp_path / "workspace"
    repo.mkdir()

    def git(*args):
        return run(["git", "-C", str(repo), *args], stdin=DEVNULL, capture_output=True, text=True, check=True, timeout=10).stdout.strip()

    git("init")
    (repo / "one.txt").write_text("before\n", encoding="utf-8")
    git("add", "one.txt")
    git("-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid", "commit", "-m", "Initial")

    with observe_workspace("workspace-session", str(repo)):
        (repo / "one.txt").write_text("after\n", encoding="utf-8")
        (repo / "untracked file.txt").write_text("new\n", encoding="utf-8")
        git("add", "one.txt")
        git("-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid", "commit", "-m", "Edit")

    receipt, = ActivityLedger("workspace-session").recent()
    assert receipt.files_changed == ("one.txt", "untracked file.txt")
    assert receipt.commits == (git("rev-parse", "HEAD"),)


def test_an_unchanged_ledger_is_parsed_once(tmp_path, monkeypatch):
    """Every sidebar poll reads every recent chat's ledger; only one that grew is worth parsing."""
    ledger = ActivityLedger("synthetic-poll", tmp_path)
    ledger.append(ActivityEvent(ActivityKind.TOOL_STARTED, "terminal", 1.0, "a"))
    parsed = []
    monkeypatch.setattr(activity_ledger, "json", SimpleNamespace(
        dumps=json.dumps, loads=lambda line: parsed.append(line) or json.loads(line)))
    first = ledger.recent()
    count = len(parsed)
    first.clear()  # a caller's list is its own
    assert [event.ref for event in ActivityLedger("synthetic-poll", tmp_path).recent()] == ["a"]
    assert len(parsed) == count
    ledger.append(ActivityEvent(ActivityKind.TOOL_FINISHED, "terminal", 2.0, "a"))
    assert [event.kind for event in ledger.recent()] == [ActivityKind.TOOL_STARTED, ActivityKind.TOOL_FINISHED]
    ledger.path.unlink()
    assert ledger.recent() == []
