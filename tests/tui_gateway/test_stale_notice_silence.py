"""A late, duplicate or already-handled background notice may end without a chat message.

The notice tells the model it may answer with a bare ``[SILENT]``; the completion stays
visible as its own status/timeline row, while the desktop never streams, delivers or
repaints the marker. Human turns are unaffected: a marker there still reaches the user.
"""

import contextlib
from types import SimpleNamespace

import tui_gateway.server as srv
from agent.completion_notices.rendering import (
    STALE_NOTICE_SILENCE_NOTE, ProcessNotificationBatch, format_process_notification)


def test_completion_notices_offer_silence_once():
    single = format_process_notification(
        {"type": "async_delegation", "delegation_id": "d1", "goal": "g", "status": "completed", "summary": "ok"})
    batch = format_process_notification(
        {"type": "async_delegation", "delegation_id": "d2", "goals": ["a"], "is_batch": True,
         "results": [{"task_index": 0, "status": "completed", "summary": "ok"}]})
    process = format_process_notification(
        {"type": "completion", "session_id": "p1", "command": "make", "exit_code": 0, "output": "done"})
    for text in (single, batch, process):
        assert text.count(STALE_NOTICE_SILENCE_NOTE) == 1 and "[SILENT]" in STALE_NOTICE_SILENCE_NOTE

    registry = SimpleNamespace(is_completion_consumed=lambda _sid: False)
    events = [({"session_id": s, "command": "x", "exit_code": 0}, format_process_notification(
        {"type": "completion", "session_id": s, "command": "x", "exit_code": 0, "output": ""})) for s in ("a", "b")]
    rendered = ProcessNotificationBatch(tuple(events)).render(registry)
    assert rendered.count(STALE_NOTICE_SILENCE_NOTE) == 1 and rendered.endswith(STALE_NOTICE_SILENCE_NOTE)


def _turn(result, display_kind):
    agent = SimpleNamespace(_session_title_hint="Scratch", _turn_display_kind=display_kind)
    return SimpleNamespace(
        result=result, agent=agent, terminal_callback=None, receipt_committed=True, receipt_attempted=False,
        marker_key="", error_retained=False, error_detail="", prompt_text="ping")


def test_desktop_completion_empties_marker_only_on_notice_turns(monkeypatch):
    monkeypatch.setattr(srv, "_get_usage", lambda _agent: {})
    monkeypatch.setattr(srv, "render_message", lambda _text, _cols: None)
    monkeypatch.setattr(srv, "_clear_inflight_turn", lambda _session: None)
    monkeypatch.setattr(srv, "_session_live_title", lambda _s, _k: "Scratch")
    session = {"pending_title": None, "session_key": "k", "history_lock": contextlib.nullcontext(),
               "agent": SimpleNamespace(_session_title_hint="Scratch")}

    for kind in ("async_delegation_complete", "process_complete"):
        payload, _, status = srv._complete_turn_payload(session, _turn({"final_response": "[SILENT]"}, kind), None, 80)
        assert (status, payload["text"]) == ("complete", "")
        real = "The rerun failed: exit 1."
        payload, _, _ = srv._complete_turn_payload(session, _turn({"final_response": real}, kind), None, 80)
        assert payload["text"] == real

    # A human turn keeps the marker visible: silence is never allowed to swallow a reply to the user.
    payload, _, _ = srv._complete_turn_payload(session, _turn({"final_response": "[SILENT]"}, None), None, 80)
    assert payload["text"] == "[SILENT]"


def test_notice_turn_never_streams_a_bare_marker(monkeypatch):
    events = []
    monkeypatch.setattr(srv, "_emit", lambda event, _sid, payload=None: events.append((event, payload)))
    monkeypatch.setattr(srv, "_load_interim_assistant_messages", lambda: False)
    monkeypatch.setattr(srv, "_start_usage_ticker",
                        lambda _sid, _agent: (SimpleNamespace(set=lambda: None), SimpleNamespace(join=lambda: None)))

    def _run(chunks, display_kind):
        events.clear()

        def run_conversation(_message, **kwargs):
            for chunk in chunks:
                kwargs["stream_callback"](chunk)
            return {"final_response": "".join(chunks)}

        agent = SimpleNamespace(_session_title_hint="Scratch", run_conversation=run_conversation)
        session = {"pending_title": None, "session_key": "k", "history_lock": contextlib.nullcontext(), "agent": agent}
        st = srv._TurnRun(agent=agent, one_turn_restore=None, terminal_callback=None, receipt_committed=True)
        srv._invoke_agent("sid", session, st, "notice", "notice", None, [], display_kind, None)
        return "".join(p["text"] for e, p in events if e == "message.delta")

    assert _run(["[SIL", "ENT]"], "async_delegation_complete") == ""
    assert _run(["Rerun ", "failed."], "async_delegation_complete") == "Rerun failed."
    assert _run(["[SIL", "ENT]"], None) == "[SILENT]"  # human turn: streams as before


def test_silent_notice_reply_row_is_hidden_from_transcripts():
    from agent.session_persistence import _is_silent_machinery_reply
    notice = SimpleNamespace(_turn_display_kind="async_delegation_complete")
    human = SimpleNamespace(_turn_display_kind=None)
    silent = {"role": "assistant", "content": "[SILENT]"}
    assert _is_silent_machinery_reply(notice, silent)
    assert not _is_silent_machinery_reply(human, silent)
    assert not _is_silent_machinery_reply(notice, {"role": "assistant", "content": "Rerun failed."})
    assert not _is_silent_machinery_reply(notice, {**silent, "tool_calls": [{"id": "c1"}]})
