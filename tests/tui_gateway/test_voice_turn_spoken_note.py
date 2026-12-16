"""A spoken voice turn (``prompt.submit`` with ``voice_turn: true``) reaches the model with the
spoken-reply note on its user message; a typed turn in the same session does not. A native live-voice
delegation (``surface: voice-live``) runs reasoning off on the session's model with no spoken note.

A real agent talks HTTP to a loopback provider, so the assertion is on the request the model saw.
"""

from __future__ import annotations

import pytest

from agent.voice_turn_route import VOICE_TURN_NOTE
from run_agent import AIAgent
from tests.fakes.fake_llm_provider import FakeLLMServer, Text, write_hermes_home
from tests.tui_gateway import test_tui_gateway_server as _base
from tests.waiting import wait_until
from tui_gateway import server


def _last_user_text(body: dict) -> str:
    content = next(m["content"] for m in reversed(body["messages"]) if m["role"] == "user")
    return content if isinstance(content, str) else "".join(p.get("text", "") for p in content)


def _wait_until_idle(session: dict) -> None:
    wait_until(lambda: not session.get("running"), timeout=30, what="the turn to finish")


def _agent(llm, **extra):
    return AIAgent(
        model="fake-model", provider="custom", base_url=llm.base_url, api_key="sk-fake-e2e",
        quiet_mode=True, skip_context_files=True, skip_memory=True, enabled_toolsets=["memory"], **extra,
    )


def _submit(sid, turns):
    try:
        for params in turns:
            resp = server.handle_request({"id": "1", "method": "prompt.submit",
                                          "params": {"session_id": sid, **params}})
            assert resp is not None and resp.get("result"), resp
            _wait_until_idle(server._sessions[sid])
    finally:
        server._sessions.pop(sid, None)


@pytest.mark.parametrize("voice_first", [True, False])
def test_only_the_voice_turn_carries_the_spoken_reply_note(tmp_path, monkeypatch, voice_first):
    with FakeLLMServer([Text("one"), Text("two")]) as llm:
        home = write_hermes_home(tmp_path / ".hermes", llm.base_url)
        monkeypatch.setenv("HERMES_HOME", str(home))
        monkeypatch.setattr(server, "_emit", lambda *a, **k: None)
        monkeypatch.setattr(server, "_get_db", lambda: None)
        server._sessions["sid_voice_note"] = _base._session(agent=_agent(llm))
        text = "what's the weather in Lisbon"
        _submit("sid_voice_note", [{"text": text, **({"voice_turn": True} if voice else {})}
                                   for voice in (voice_first, not voice_first)])

        users = [_last_user_text(body) for body in llm.main_requests()]
        assert [VOICE_TURN_NOTE in user for user in users] == [voice_first, not voice_first]
        assert all(text in user for user in users)


def test_voice_turn_starts_with_the_answer_instead_of_a_spoken_preamble(tmp_path, monkeypatch):
    """The note asks for the answer first: no announced plan or narrated tool calls."""
    with FakeLLMServer([Text("one")]) as llm:
        home = write_hermes_home(tmp_path / ".hermes", llm.base_url)
        monkeypatch.setenv("HERMES_HOME", str(home))
        monkeypatch.setattr(server, "_emit", lambda *a, **k: None)
        monkeypatch.setattr(server, "_get_db", lambda: None)
        server._sessions["sid_voice_preamble"] = _base._session(agent=_agent(llm))
        _submit("sid_voice_preamble", [{"text": "what is 17 times 23", "voice_turn": True}])

        (user,) = [_last_user_text(body).lower() for body in llm.main_requests()]
        assert "do not announce what you are about to do" in user
        assert "start with the answer" in user


def test_live_voice_delegation_runs_reasoning_off_on_the_session_model(tmp_path, monkeypatch):
    """``prompt.submit`` with ``surface: voice-live`` sends the voice effort on the session's own model;
    the next typed submit sends the session's effort."""
    with FakeLLMServer([Text("one"), Text("two")]) as llm, FakeLLMServer([]) as voice:
        home = write_hermes_home(tmp_path / ".hermes", llm.base_url, extra_config=(
            "auxiliary:\n  voice_chat:\n    provider: custom\n"
            f"    base_url: {voice.base_url}\n    model: voice-model\n    api_key: sk-fake-voice\n"))
        monkeypatch.setenv("HERMES_HOME", str(home))
        monkeypatch.setattr(server, "_emit", lambda *a, **k: None)
        monkeypatch.setattr(server, "_get_db", lambda: None)
        server._sessions["sid_voice_live"] = _base._session(
            agent=_agent(llm, reasoning_config={"enabled": True, "effort": "high"}))
        _submit("sid_voice_live", [
            {"text": "book the table", "surface": "voice-live", "voice_context": "user: book it"},
            {"text": "book the table"},
        ])

        assert [body["reasoning_effort"] for body in llm.main_requests()] == ["none", "high"]
        assert voice.main_requests() == []
        assert not any(VOICE_TURN_NOTE in _last_user_text(body) for body in llm.main_requests())
