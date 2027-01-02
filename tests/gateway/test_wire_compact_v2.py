"""Tests for compact-wire-v2 helpers: artifact-minimal rows, conditional/delta resume,
compact event fanout, and batched conditional session.poll_activity."""

from __future__ import annotations

import json

import pytest

from gateway.session_wire_compact import (
    apply_resume_compact_v2,
    artifact_scan_text,
    compact_artifact_scan_row,
    parse_resume_delta_params,
)
from persistence.core.errors import AuthorityRefusal
from tui_gateway.transport import _compact_event_frame


class TestArtifactScanRow:
    def test_user_and_plain_assistant_reduce_to_empty_stub(self):
        assert compact_artifact_scan_row({"role": "user", "content": "x" * 5000}) == {"role": ""}
        assert compact_artifact_scan_row({"role": "system", "content": "sys"}) == {"role": ""}
        assert compact_artifact_scan_row(
            {
                "role": "assistant",
                "content": "Plain prose with no code or links.",
                "tool_calls": [{"id": "c1", "function": {"name": "read_file", "arguments": '{"path":"a.py"}'}}],
                "reasoning": "long chain of thought",
                "row_id": 42,
            }
        ) == {"role": ""}

    def test_home_thread_boundary_digest_preserved(self):
        assert compact_artifact_scan_row({"role": "system", "display_kind": "home_thread_boundary", "content": "big"}) == {
            "role": "",
            "display_kind": "home_thread_boundary",
        }

    def test_tool_rows_keep_only_failed_ok_or_media_lines(self):
        assert compact_artifact_scan_row({"role": "tool", "tool_call_id": "t1", "content": "ordinary output"}) == {"role": ""}
        assert compact_artifact_scan_row(
            {"role": "tool", "tool_call_id": "t2", "content": json.dumps({"ok": False, "error": "boom"})}
        ) == {"role": "tool", "content": '{"ok":false}', "tool_call_id": "t2"}
        assert compact_artifact_scan_row(
            {"role": "tool", "tool_call_id": "t3", "content": "ok\nMEDIA:/tmp/chart.png\ndone"}
        ) == {"role": "tool", "content": "MEDIA:/tmp/chart.png"}
        assert artifact_scan_text("NaN") == ""

    def test_assistant_code_uses_display_ref_when_compact_artifacts_enabled(self):
        code_text = "Here is code:\n```python\nprint(1)\n```"
        row = {"role": "assistant", "content": code_text, "reasoning": "secret"}
        full_slim = compact_artifact_scan_row(row)
        assert full_slim == {"role": "assistant", "content": code_text}
        ref_slim = compact_artifact_scan_row(row, display_text_index={code_text: 7})
        assert ref_slim == {"role": "assistant", "display_ref": 7}

    def test_assistant_keeps_only_deliverable_tool_calls(self):
        deliv = {"id": "d1", "function": {"name": "deliverable", "arguments": '{"id":"m1","value":1}'}}
        other = {"id": "r1", "function": {"name": "terminal", "arguments": '{"command":"ls"}'}}
        row = {"role": "assistant", "content": "Done.", "tool_calls": [other, deliv]}
        assert compact_artifact_scan_row(row) == {"role": "assistant", "tool_calls": [deliv]}


class TestApplyResumeCompactV2:
    def _sample(self):
        history = [
            {"role": "user", "content": "hi", "row_id": 1},
            {"role": "assistant", "content": "```py\n1+1\n```", "row_id": 2},
            {"role": "tool", "tool_call_id": "t1", "content": "plain", "row_id": 3},
        ]
        shown = [
            {"role": "user", "text": "hi", "row_id": 1},
            {"role": "assistant", "text": "```py\n1+1\n```", "row_id": 2},
        ]
        return history, shown

    def test_conditional_not_modified_and_append_only_delta(self):
        history, shown = self._sample()
        t1, d1 = apply_resume_compact_v2(
            history=history,
            shown=shown,
            todo_state=None,
            display_only=True,
            if_none_match=None,
            after_message_count=None,
            after_display_count=None,
            prefix_etag=None,
            compact_artifacts=True,
        )
        assert t1["transcript_etag"]
        assert t1["prefix_etag"]
        # Empty placeholder rows dropped; assistant references display row 1.
        assert t1["messages"] == [{"role": "assistant", "display_ref": 1}]
        assert d1["display_messages"] == shown

        # Unchanged reconnect -> not_modified
        t2, d2 = apply_resume_compact_v2(
            history=history,
            shown=shown,
            todo_state=None,
            display_only=True,
            if_none_match=t1["transcript_etag"],
            after_message_count=len(history),
            after_display_count=len(shown),
            prefix_etag=t1["prefix_etag"],
            compact_artifacts=True,
        )
        assert t2["not_modified"] is True
        assert t2["messages"] == []
        assert d2["display_messages"] == []

        # Append one turn -> delta carries only appended rows
        history2 = [*history, {"role": "user", "content": "next", "row_id": 4}, {"role": "assistant", "content": "ok", "row_id": 5}]
        shown2 = [*shown, {"role": "user", "text": "next", "row_id": 4}, {"role": "assistant", "text": "ok", "row_id": 5}]
        t3, d3 = apply_resume_compact_v2(
            history=history2,
            shown=shown2,
            todo_state=None,
            display_only=True,
            if_none_match=t1["transcript_etag"],
            after_message_count=len(history),
            after_display_count=len(shown),
            prefix_etag=t1["prefix_etag"],
            compact_artifacts=True,
        )
        assert t3["delta"] is True
        assert t3["base_message_count"] == 3
        assert t3["base_display_count"] == 2
        assert t3["message_count"] == 5
        assert d3["display_messages"] == shown2[2:]
        assert t3["messages"] == []  # no artifacts in appended turn

        # Mutated prefix (compaction / rewrite) -> safely falls back to full resume
        mutated_history = [{**history2[0], "row_id": 99}, *history2[1:]]
        t4, d4 = apply_resume_compact_v2(
            history=mutated_history,
            shown=shown2,
            todo_state=None,
            display_only=True,
            if_none_match=t1["transcript_etag"],
            after_message_count=len(history),
            after_display_count=len(shown),
            prefix_etag=t1["prefix_etag"],
            compact_artifacts=True,
        )
        assert "delta" not in t4
        assert "not_modified" not in t4
        assert len(d4["display_messages"]) == len(shown2)

    def test_parse_resume_delta_params_validation(self):
        assert parse_resume_delta_params({}) == (None, None, None, None, False)
        with pytest.raises(AuthorityRefusal):
            parse_resume_delta_params({"after_message_count": -1})
        with pytest.raises(AuthorityRefusal):
            parse_resume_delta_params({"compact_artifacts": "yes"})


class TestCompactEventFrame:
    def test_strips_session_info_banner_and_duplicate_message_complete_content(self):
        info_frame = {
            "jsonrpc": "2.0",
            "method": "event",
            "params": {
                "type": "session.info",
                "payload": {"model": "m1", "system_prompt": "huge", "tools": {"t": ["a"]}, "skills": [], "mcp_servers": []},
            },
        }
        slim_info = _compact_event_frame(info_frame)
        assert slim_info is not None
        assert slim_info["params"]["payload"] == {"model": "m1"}
        # Original frame is untouched for non-compact peers
        assert "system_prompt" in info_frame["params"]["payload"]

        complete_frame = {
            "jsonrpc": "2.0",
            "method": "event",
            "params": {"type": "message.complete", "payload": {"text": "hello", "content": "hello", "status": "complete"}},
        }
        slim_complete = _compact_event_frame(complete_frame)
        assert slim_complete is not None
        assert slim_complete["params"]["payload"] == {"text": "hello", "status": "complete"}
        assert "content" in complete_frame["params"]["payload"]

        # Distinct content is never dropped
        diff_frame = {
            "jsonrpc": "2.0",
            "method": "event",
            "params": {"type": "message.complete", "payload": {"text": "a", "content": "b"}},
        }
        assert _compact_event_frame(diff_frame) is None


def test_clients_polling_one_repository_share_its_git_status(monkeypatch, tmp_path):
    from gateway import session_wire_compact as wire
    from hermes_cli import web_git

    reads = []
    monkeypatch.setattr(web_git, 'repo_status', lambda path: reads.append(path) or {'branch': 'beta'})
    wire._git_status.clear()
    path = str(tmp_path)
    assert wire._read_git_status_safe(path) == wire._read_git_status_safe(path) == {'branch': 'beta'}
    assert len(reads) == 1
    monkeypatch.setattr(wire, '_GIT_STATUS_TTL', 0)
    wire._read_git_status_safe(path)
    assert len(reads) == 2
