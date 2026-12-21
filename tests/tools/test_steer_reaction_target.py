"""A follow-up the user sends mid-turn is a reaction target: the tool's default lands on it.

The steer is delivered as its own ``role: user`` row (``agent.prompt_builder.steer_user_row``), and the
tool-call turn is persisted before any tool runs (``agent.turn_tool_round``), so by the time the model
reacts to the steer it has read, that row is the newest user row of the transcript. The reaction is
stored on it (so it survives a reload) and painted live on the latest user bubble.
"""

import json

from agent.prompt_builder import steer_user_row
from gateway.session_context import clear_session_vars, set_session_vars
from persistence_assembly import open_persistence, profile_scope
from tests.fixtures.storage_read import transcript_rows
from tests.fixtures.storage_seed import seed_messages, seed_session
from tools import react_to_message_tool as reactions


def test_a_mid_turn_follow_up_gets_the_default_reaction(tmp_path, monkeypatch):
    call = {"id": "call-1", "type": "function", "function": {"name": "terminal", "arguments": "{}"}}
    with open_persistence(profile_scope(home=tmp_path)) as db:
        seed_session(db, "chat", "local")
        first, _, _, steer = seed_messages(
            db, "chat",
            {"role": "user", "content": "Refactor the parser"},
            {"role": "assistant", "content": "", "tool_calls": [call]},
            {"role": "tool", "tool_call_id": "call-1", "content": "ok"},
            steer_user_row("oh and rename the module too"))
    emitted = []
    monkeypatch.setenv("HERMES_HOME", str(tmp_path))
    monkeypatch.setattr(reactions.desktop_ui, "emit", lambda *args: emitted.append(args))
    tokens = set_session_vars(session_key="chat", session_id="chat")
    try:
        result = json.loads(reactions.registry.dispatch("react_to_message", {"emoji": "👍"}))
    finally:
        clear_session_vars(tokens)
    assert result.get("success"), result
    assert result["row_id"] == steer != first
    assert emitted == [("message.reaction", {"row_id": steer, "role": "user", "reactions": result["reactions"]})]
    with open_persistence(profile_scope(home=tmp_path)) as db:
        rows = {row["id"]: row for row in transcript_rows(db, "chat")}
    assert [r["emoji"] for r in (rows[steer]["display_metadata"] or {})["reactions"]] == ["👍"]
    assert not (rows[first]["display_metadata"] or {}).get("reactions")
