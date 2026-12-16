"""A codex app-server thread started from scratch is seeded with the session's prior turns (#26035, #74712).

Direction from #26081 (@LeonSGP43). A resumed codex thread already holds the conversation, so only a
fresh ``thread/start`` carries the seed, and the recorded prompt composition stays the bare prompt so
the seed never makes the next turn retire the thread.
"""

from types import SimpleNamespace

from agent import codex_runtime
from agent.transports import codex_app_server_session as sess_mod
from session_rules.turns import HOME_HISTORY_DIGEST


class _FakeClient:
    def __init__(self, **_kw):
        self.requests = []

    def close(self):
        pass

    def initialize(self, **_kw):
        return {}

    def stderr_tail(self, _lines):
        return []

    def request(self, method, params=None, timeout=None):
        self.requests.append((method, params))
        return {"thread": {"id": (params or {}).get("threadId", "fresh")}}


def _agent(**overrides):
    base = dict(_codex_session=None, session_cwd="/tmp", tool_progress_callback=None,
                _cached_system_prompt="SOUL: you are Hermes", ephemeral_system_prompt=None)
    base.update(overrides)
    return SimpleNamespace(**base)


_HISTORY = [
    {"role": "system", "content": "SOUL: you are Hermes"},
    {"role": "user", "content": "my dog is called Shadow"},
    {"role": "assistant", "content": "Noted: Shadow.", "tool_calls": [{"function": {"name": "memory"}}]},
    {"role": "tool", "content": "saved"},
    {"role": "user", "content": "what is my dog called?"},  # the turn being submitted
]


def test_fresh_thread_is_seeded_with_prior_turns_but_not_the_current_one(monkeypatch):
    client = _FakeClient()
    monkeypatch.setattr(sess_mod, "CodexAppServerClient", lambda **kw: client)
    agent = _agent()
    codex_runtime._ensure_codex_session(agent, _HISTORY)
    agent._codex_session.ensure_started()
    (_, params), = [(m, p) for (m, p) in client.requests if m == "thread/start"]
    instructions = params["developerInstructions"]
    assert instructions.startswith("SOUL: you are Hermes")
    assert "my dog is called Shadow" in instructions and "Noted: Shadow." in instructions
    assert "called tools: memory" in instructions and "saved" in instructions
    assert "what is my dog called?" not in instructions
    assert instructions.count("SOUL: you are Hermes") == 1  # system rows are not re-rendered as history
    # The seed is not part of the recorded composition: the next turn keeps the thread.
    assert agent._codex_session_prompt == "SOUL: you are Hermes"
    codex_runtime._ensure_codex_session(agent, _HISTORY + [{"role": "assistant", "content": "Shadow"}])
    assert len([m for (m, _) in client.requests if m == "thread/start"]) == 1


def test_resumed_thread_gets_no_seed_but_a_failed_resume_fallback_does(monkeypatch):
    """thread/resume already holds the conversation; the fresh thread started after a failed resume does not."""
    client = _FakeClient()
    monkeypatch.setattr(sess_mod, "CodexAppServerClient", lambda **kw: client)
    db = SimpleNamespace(get_session_model_config_value=lambda *_: "stored-thread", patch_session_model_config=lambda *_: None)
    agent = _agent(_session_db=db, session_id="s1", _emit_diagnostic_status=lambda *_: None)
    codex_runtime._ensure_codex_session(agent, _HISTORY)
    codex_runtime._start_codex_thread(agent)
    (_, resume_params), = [(m, p) for (m, p) in client.requests if m == "thread/resume"]
    assert "my dog is called Shadow" not in resume_params.get("developerInstructions", "")

    failing = _FakeClient()
    failing.request = lambda method, params=None, timeout=None: (
        (_ for _ in ()).throw(sess_mod.CodexAppServerError(code=-32602, message="unknown thread"))
        if method == "thread/resume" else (failing.requests.append((method, params)) or {"thread": {"id": "fresh"}})
    )
    monkeypatch.setattr(sess_mod, "CodexAppServerClient", lambda **kw: failing)
    agent = _agent(_session_db=db, session_id="s1", _emit_diagnostic_status=lambda *_: None)
    codex_runtime._ensure_codex_session(agent, _HISTORY)
    assert codex_runtime._start_codex_thread(agent) == "fresh"
    (_, start_params), = [(m, p) for (m, p) in failing.requests if m == "thread/start"]
    assert "my dog is called Shadow" in start_params["developerInstructions"]


def test_home_digest_is_first_turn_context_and_survives_a_rejected_submit(monkeypatch):
    class RejectFirstTurn(_FakeClient):
        def request(self, method, params=None, timeout=None):
            if method == "turn/start" and not any(m == method for m, _ in self.requests):
                self.requests.append((method, params))
                raise sess_mod.CodexAppServerError(code=-32602, message="test rejection")
            return super().request(method, params, timeout)

    client = RejectFirstTurn()
    monkeypatch.setattr(sess_mod, "CodexAppServerClient", lambda **kw: client)
    monkeypatch.setattr(sess_mod.CodexAppServerSession, "_run_started_turn", lambda *_: None)
    agent = _agent()
    digest = 'Home history excerpts.\n- decision: "We chose the shadow table."'
    history = [{"role": "assistant", "content": "", "api_content": digest, "display_kind": HOME_HISTORY_DIGEST},
               {"role": "user", "content": "What did we choose?"}]
    codex_runtime._ensure_codex_session(agent, history)
    session = agent._codex_session
    assert session.run_turn("What did we choose?").error
    replayed = session.run_turn("What did we choose?")
    following = session.run_turn("Is it ready?")
    (_, start_params), = [(m, p) for (m, p) in client.requests if m == "thread/start"]
    assert start_params["developerInstructions"] == "SOUL: you are Hermes"
    rejected, retried, next_input = [p["input"][0]["text"] for m, p in client.requests if m == "turn/start"]
    assert digest in retried
    assert rejected == retried == replayed.submitted_user_text
    assert next_input == following.submitted_user_text == "Is it ready?"

    replayed.projected_messages.extend([
        {"role": "user", "content": replayed.submitted_user_text},
        {"role": "assistant", "content": "We chose the shadow table."},
    ])
    agent._session_db = object()
    agent._flush_messages_to_session_db = lambda _: True
    assert codex_runtime._persist_projected_messages(agent, replayed, history)
    assert [row["content"] for row in history] == ["", "What did we choose?", "We chose the shadow table."]
