"""An approval in the main chat reaches every client, and running out of time grants nothing.

A real ``hermes gateway run`` in a hermetic home; the loopback model asks to write a dummy ``AGENTS.md``,
which the protected-file gate always holds for the person. The main chat's row is archived, as a main chat
rebound from an old session can be. Two clients watch from the start and a third connects while the prompt
is open.
"""

from __future__ import annotations

import json
import signal
import sqlite3
import subprocess
from pathlib import Path

import pytest

from tests.e2e.core.chaos._helpers import hermetic_env, kill_tagged, new_tag, python_exe, write_chaos_home
from tests.e2e.core.chaos.test_gateway_ws_drop_mid_turn import BOOT_S, TURN_S, _identify, _last_user, _poll, _Viewer
from tests.fakes.fake_llm_provider import FakeLLMServer, Text, ToolCall

pytestmark = [pytest.mark.platforms("linux"), pytest.mark.spawns_gateway_lookalike]

WAIT_S = 20


def _event(viewer: _Viewer, kind: str, since: int = 0) -> dict:
    return viewer.wait_for(lambda f: f.get("method") == "event" and f["params"].get("type") == kind, kind,
                           since)["params"]


def _attention(viewer: _Viewer, sid: str) -> dict | None:
    return next((row for group in viewer.call("home.attention")["groups"] for project in group["projects"]
                 for row in project["rows"] if row["key"] == sid), None)


@pytest.fixture(scope="module")
def world(tmp_path_factory: pytest.TempPathFactory):
    root, tag = tmp_path_factory.mktemp("mainapproval"), new_tag()
    project = root / "project"
    project.mkdir()

    def model(record):
        messages = record["body"].get("messages") or []
        text = _last_user(record)
        if "write-" not in text or (messages and messages[-1].get("role") == "tool"):
            return Text("finished")
        name = text.split("write-")[1].split()[0]
        return ToolCall("write_file", {"path": str(project / name / "AGENTS.md"), "content": f"dummy {name}\n"})

    server = FakeLLMServer(model)
    server.start()
    home, hermes_home = write_chaos_home(
        root, server.base_url, stale_timeout=600, request_timeout=600,
        extra=("auxiliary:\n  title_generation:\n    enabled: false\n"
               f"approvals:\n  mode: \"off\"\n  timeout: {WAIT_S}\n"))
    env, log = hermetic_env(home, hermes_home, tag), root / "gateway.log"
    for key in ("NOTIFY_SOCKET", "INVOCATION_ID", "XDG_STATE_HOME", "XDG_CONFIG_HOME", "XDG_DATA_HOME",
                "XDG_CACHE_HOME", "XDG_RUNTIME_DIR", "DBUS_SESSION_BUS_ADDRESS"):
        env.pop(key, None)
    env.update(HERMES_GATEWAY_LOCK_DIR=str(root / "locks"), HERMES_GATEWAY_MAX_STARTS="0")
    viewers: list[_Viewer] = []
    with open(log, "wb") as out:
        gateway = subprocess.Popen([python_exe(), "-m", "hermes_cli.main", "gateway", "run", "--quiet"],
                                   cwd=str(home), env=env, stdin=subprocess.DEVNULL, stdout=out,
                                   stderr=subprocess.STDOUT)
        try:
            desc = _poll(lambda: _identify(hermes_home) or (gateway.poll() is not None and {"exited": True}),
                         BOOT_S, "gateway identify ready", log)
            assert "exited" not in desc, log.read_text(errors="replace")

            def viewer() -> tuple[_Viewer, dict]:
                viewers.append(_Viewer(hermes_home, desc))
                return viewers[-1], viewers[-1].call("session.resume", home=True, session_id="")

            first, resumed = viewer()
            with sqlite3.connect(hermes_home / "state.db", timeout=10) as db:
                db.execute("UPDATE sessions SET archived=1 WHERE id=?", (resumed["session_id"],))
            yield first, viewer, resumed["session_id"], project
        finally:
            for ws in viewers:
                ws.close()
            if gateway.poll() is None:
                gateway.send_signal(signal.SIGTERM)
                try:
                    gateway.wait(timeout=60)
                except subprocess.TimeoutExpired:
                    gateway.kill()
                    gateway.wait(timeout=10)
            kill_tagged(tag)
            server.stop()


def _ask(first: _Viewer, sid: str, name: str) -> dict:
    since = len(first.frames)
    first.call("prompt.submit", session_id=sid, text=f"write-{name} please", input_id=f"input-{name}")
    return _event(first, "approval.request", since)


@pytest.mark.parametrize("who", ["second", "late", "attention"])
def test_any_client_can_answer_the_main_chats_approval(world, who) -> None:
    first, viewer, sid, project = world
    second, _ = viewer()
    asked = _ask(first, sid, who)["payload"]
    seen = _event(second, "approval.request")
    assert seen["session_id"] == sid and seen["payload"]["prompt_id"] == asked["prompt_id"]
    late, resumed = viewer()
    held, = resumed["prompts"]
    assert held["prompt_id"] == asked["prompt_id"] and 0 < held["remaining_s"] <= WAIT_S
    assert held["choices"] == ["once", "deny"] and held["targets"] == [str(project / who / "AGENTS.md")]
    row = _attention(late, sid)
    assert row and row["state"] == "needs_you" and row["ask"]["prompt_id"] == asked["prompt_id"]
    assert not (project / who / "AGENTS.md").exists(), "nothing is written while it waits"

    answer = dict(session_id=sid, prompt_id=held["prompt_id"], execution_generation=held["execution_generation"],
                  choice="once")
    if who == "attention":
        late.call("home.attention.answer", kind="approval", **answer)
    else:
        (second if who == "second" else late).call("approval.respond", **answer)
    for client in (first, second, late):
        client.wait_for(lambda f: f.get("method") == "event" and f["params"].get("type") == "approval.settled"
                        and f["params"]["payload"]["prompt_id"] == asked["prompt_id"], "approval.settled")
        client.wait_for(lambda f: f.get("method") == "event" and f["params"].get("type") == "message.complete"
                        and "finished" in json.dumps(f), "the turn's end")
    assert (project / who / "AGENTS.md").read_text() == f"dummy {who}\n"


def test_an_unanswered_approval_writes_nothing_and_stays_in_the_list(world) -> None:
    first, viewer, sid, project = world
    since = len(first.frames)
    asked = _ask(first, sid, "ignored")["payload"]
    settled = _event(first, "approval.settled", since)["payload"]
    assert settled["prompt_id"] == asked["prompt_id"] and settled["outcome"] == "timeout"
    _event(first, "message.complete", since)
    late, resumed = viewer()
    assert not resumed["prompts"]
    row = _attention(late, sid)
    assert row and row["waiting_on"] == "approval_timeout"
    answered = late.call("home.attention.answer", kind="approval", session_id=sid, prompt_id=asked["prompt_id"],
                         execution_generation=asked["execution_generation"], choice="once")
    assert answered["status"] == "already_resolved"
    assert not (project / "ignored" / "AGENTS.md").exists()
