"""user-echo-v1 on the standalone TUI gateway: two fanout peers share one session; peer A's prompt
starts the turn and peer B's frames carry A's text on ``message.start`` before the first
``message.delta``. Machine turns (no ``user_echo``) and hidden intents carry no echo."""
import threading
import time
from types import SimpleNamespace

import pytest

from tui_gateway import server
from tui_gateway.transport import FanoutTransport
from tests.tui_gateway import test_auto_continue
from tests.tui_gateway.test_auto_continue import _session

marker_home = test_auto_continue.marker_home


class Peer:
    def __init__(self):
        self.frames = []

    def write(self, obj):
        self.frames.append(obj)
        return True

    def close(self):
        pass

    def events(self):
        return [(f["params"]["type"], f["params"].get("payload") or {})
                for f in list(self.frames) if f.get("method") == "event"]


def _wait(predicate, timeout=5.0):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if predicate():
            return
        time.sleep(0.005)
    raise AssertionError("timed out")


@pytest.fixture()
def fanout_turn(monkeypatch, tmp_path, marker_home):
    """``turn_env`` without its inline Thread: the fanout peers' writer threads must really run."""
    monkeypatch.setattr(server, "_wire_callbacks", lambda sid: None)
    monkeypatch.setattr(server, "_sync_agent_model_with_config", lambda sid, session: None)
    monkeypatch.setattr(server, "_session_cwd", lambda session: str(tmp_path))
    monkeypatch.setattr(server, "_register_session_cwd", lambda session: None)
    monkeypatch.setattr(server, "_tts_stream_begin", lambda: None)
    monkeypatch.setattr(server, "_sync_session_key_after_compress", lambda *a, **k: None)
    monkeypatch.setattr(server, "_get_usage", lambda agent: {})
    monkeypatch.setattr(server, "_start_usage_ticker",
                        lambda *a: (threading.Event(), SimpleNamespace(join=lambda: None)))
    monkeypatch.setattr(server, "_run_post_turn_followups", lambda *a, **k: None)
    a, b = Peer(), Peer()
    agent = SimpleNamespace(session_id="session-key", clear_interrupt=lambda: None)

    def run(message, **kwargs):
        kwargs["stream_callback"]("reply text")
        return {"final_response": "reply text", "messages": []}

    agent.run_conversation = run
    session = _session(agent=agent, running=True, transport=FanoutTransport(a, b))
    monkeypatch.setitem(server._sessions, "fan-sid", session)
    return a, b, session


def _run(session, text, **kwargs):
    server._run_prompt_submit("rid", "fan-sid", session, text, **kwargs)
    _wait(lambda: not session["running"])


def test_peer_b_receives_peer_a_prompt_before_the_first_delta(fanout_turn):
    a, b, session = fanout_turn
    _run(session, "hello from A about @session:prof/abc", user_echo=True,
         image_paths=["/tmp/shots/diagram one.png"])
    for peer in (a, b):
        _wait(lambda: any(kind == "message.complete" for kind, _ in peer.events()))
    kinds = [kind for kind, _ in b.events()]
    start, delta = kinds.index("message.start"), kinds.index("message.delta")
    assert start < delta
    echo = b.events()[start][1]["user_message"]
    assert echo == {
        "text": "hello from A about @session:prof/abc", "submission_id": None, "message_uid": None,
        "attachments": [{"name": "diagram one.png", "mime": "image/png", "kind": "image",
                         "path": "/tmp/shots/diagram one.png", "ref": "@image:`/tmp/shots/diagram one.png`"}],
        "session_refs": ["@session:prof/abc"]}
    # Both peers got the identical frame (A filters it by its own optimistic bubble).
    assert a.events()[[k for k, _ in a.events()].index("message.start")][1] == b.events()[start][1]


@pytest.mark.parametrize("kwargs", [{}, {"user_echo": True, "display_kind": "hidden"},
                                    {"user_echo": True, "display_kind": "auto_continue"}])
def test_machine_and_hidden_turns_carry_no_echo(fanout_turn, kwargs):
    _, b, session = fanout_turn
    _run(session, "machine wake text", **kwargs)
    _wait(lambda: any(kind == "message.complete" for kind, _ in b.events()))
    starts = [payload for kind, payload in b.events() if kind == "message.start"]
    assert starts and all("user_message" not in payload for payload in starts)


def test_direct_and_queued_person_prompts_opt_in_and_plugin_injections_do_not(monkeypatch):
    calls = []
    monkeypatch.setattr(server, "_run_prompt_submit", lambda *a, **k: calls.append((a[3], k.get("user_echo"))))
    monkeypatch.setattr(server, "_wait_agent_for_prompt", lambda *a: None)
    session = _session(running=True)
    server._run_after_agent_ready("rid", "sid", session, "typed", None, None, None)
    assert calls == [("typed", True)]

    monkeypatch.setattr(server, "_session_uses_compute_host", lambda *a, **k: False)
    monkeypatch.setitem(server._sessions, "sid", session)
    for text, machine in (("queued by a person", False), ("plugin says hi", True)):
        calls.clear()
        session["running"] = False
        envelope = server._enqueue_prompt(session, text, None)
        if machine:
            envelope["machine"] = True  # what plugin_inject marks on its own envelope
        assert server._drain_queued_prompt("rid", "sid", session)
        assert calls == [(text, not machine)]
