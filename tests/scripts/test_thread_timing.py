"""``scripts/thread_timing.py``: one small stored thread whose split is worked out by hand."""

from __future__ import annotations

import json
import time

import pytest

from persistence_assembly import open_persistence, profile_scope
from scripts import thread_timing
from tests.fixtures.storage_seed import seed_messages, seed_session

REPO = "/home/u/GitHub/Pantheon"


def _assistant(ts: float, *calls: tuple[str, str, dict]) -> dict:
    return {"role": "assistant", "content": "", "timestamp": ts, "tool_calls": [
        {"id": call_id, "type": "function", "function": {"name": name, "arguments": json.dumps(args)}}
        for call_id, name, args in calls]}


def _tool(ts: float, call_id: str) -> dict:
    return {"role": "tool", "content": "PRIVATE OUTPUT", "tool_call_id": call_id, "tool_name": "x", "timestamp": ts}


def _thread(t: float) -> list[dict]:
    return [
        {"role": "user", "content": "PRIVATE REQUEST", "timestamp": t},
        _assistant(t + 10, ("a", "terminal", {"command": "rg -n picker src"})),          # finding: 10 model
        _tool(t + 12, "a"),                                                              # finding: 2 tool
        _assistant(t + 16, ("b", "read_file", {"path": f"{REPO}/src/other.rs"})),        # finding: 4 model
        _tool(t + 17, "b"),                                                              # finding: 1 tool
        _assistant(t + 25, ("c", "read_file", {"path": f"{REPO}/src/ui.rs"})),           # reading: 8 model
        _tool(t + 26, "c"),                                                              # reading: 1 tool
        # The same file from a worktree is still the file that was read.
        _assistant(t + 46, ("d", "patch", {"path": "/home/u/GitHub/.worktrees/Pantheon/fix/src/ui.rs"})),  # editing: 20
        _tool(t + 47, "d"),                                                              # editing: 1 tool
        _assistant(t + 51, ("e", "terminal", {"command": "cd x && cargo test -q"})),     # checking: 4 model
        _tool(t + 81, "e"),                                                              # checking: 30 tool
        _assistant(t + 81 + 3600, ("f", "terminal", {"command": "git push"})),           # parked an hour: idle
        _tool(t + 81 + 3602, "f"),                                                       # git/PR: 2 tool
        _assistant(t + 81 + 3605),                                                       # other: 3 model
        {"role": "user", "content": "PRIVATE REPLY", "timestamp": t + 81 + 3705},        # waiting: 100
        # A turn written in one batch: its call counts, its time does not.
        _assistant(t + 81 + 3705.001, ("g", "terminal", {"command": "git status"})),
        _tool(t + 81 + 3705.002, "g"),
        _assistant(t + 81 + 3705.003),
    ]


@pytest.fixture
def store(tmp_path):
    with open_persistence(profile_scope(home=tmp_path), eager=True) as handle:
        seed_session(handle, "coding", "local", cwd=REPO)
        seed_messages(handle, "coding", *_thread(time.time() - 7200))
        seed_session(handle, "elsewhere", "local", cwd="/home/u/GitHub/other-app")
        seed_messages(handle, "elsewhere", *[
            _assistant(time.time(), ("z", "patch", {"path": "/home/u/GitHub/other-app/a.py"})), _tool(time.time() + 1, "z")])
        yield tmp_path / "state.db"


def test_split_matches_the_hand_computed_one(store):
    rows = list(thread_timing.load(store, time.time() - 86400, thread_timing.CHECKOUTS))
    assert [session_id for session_id, _, _ in rows] == ["coding"]  # another repository's thread is not counted
    thread = rows[0][2]
    want = {"finding": 17, "reading": 9, "editing": 21, "checking": 34, "git/PR": 2, "other": 3}
    assert dict(thread.seconds) == pytest.approx(want, abs=0.01)
    assert (thread.model_s, thread.tool_s) == pytest.approx((49, 37), abs=0.01)
    assert (thread.idle_s, thread.waiting_s) == pytest.approx((3600, 100), abs=0.01)
    assert dict(thread.counts()) == {"finding": 2, "reading": 1, "editing": 1, "checking": 1, "git/PR": 2}
    assert (thread.calls_before_edit(), thread.calls_before_open()) == (3, 2)
    assert (thread.turns, thread.turns_untimed) == (2, 1)


def test_prints_totals_and_never_what_was_said(store, capsys):
    assert thread_timing.main(["--store", str(store)]) == 0
    out = capsys.readouterr().out
    assert "1 threads, 2 turns; 1 turns written in one batch" in out
    assert "PRIVATE" not in out and "ui.rs" not in out and "cargo" not in out


@pytest.mark.parametrize(("command", "label"), [
    ("ssh -o BatchMode=yes archie 'cargo build'", "checking"),
    ("FOO=1 timeout 60 scripts/run_tests.sh tests/a.py", "checking"),
    ("sed -n 1,40p a.py", "finding"),
    ("sed -i s/a/b/ a.py", "editing"),
    ("python3 - <<'E'\nPath('a.py').write_text('x')\nE", "editing"),
    ("git log --oneline -5", "finding"),
    ("git commit -m x && git push", "git/PR"),
    ("gh pr view 3", "git/PR"),
    ("sleep 5", "other"),
])
def test_shell_commands_are_labelled_by_the_work_they_do(command, label):
    assert thread_timing.classify("terminal", {"command": command}, thread_timing.CHECKOUTS).label == label
