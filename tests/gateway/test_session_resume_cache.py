"""Tests for fingerprint-keyed resume projection & pre-encoded JSON fragment cache."""

from __future__ import annotations

import json
from types import SimpleNamespace

from gateway.session_local_recovery import PreparedRows, merged_prepared_history
from gateway.session_resume_cache import (
    lookup_pre_encoded_json,
    lookup_prepared_history,
    pre_encode_list,
    project_resume_cached,
    register_pre_encoded_json,
    splice_pre_encoded_frame,
)
from tui_gateway.transport import serialize_frame
import logging


class TestPreEncodedJsonSplice:
    def test_splice_matches_json_dumps_bit_for_bit(self):
        msgs = [{"role": "user", "content": 'hello "world"\nline2'}, {"role": "assistant", "content": "ok ✅"}]
        disp = [{"role": "user", "text": 'hello "world"\nline2'}, {"role": "assistant", "text": "ok ✅"}]
        pre_encode_list(msgs)
        pre_encode_list(disp)
        assert lookup_pre_encoded_json(msgs) == json.dumps(msgs, ensure_ascii=False, separators=(",", ":"))
        frame = {
            "jsonrpc": "2.0",
            "id": 7,
            "result": {
                "session_id": "s1",
                "messages": msgs,
                "display_messages": disp,
                "running": False,
                "info": {"title": "Test"},
            },
        }
        expected = json.dumps(frame, ensure_ascii=False, separators=(",", ":"))
        spliced = splice_pre_encoded_frame(frame)
        assert spliced == expected
        assert serialize_frame(frame, "test", logging.getLogger(__name__)) == expected

    def test_identity_guard_prevents_stale_hit_for_equal_new_list(self):
        a = [{"role": "user", "content": "a"}]
        b = [{"role": "user", "content": "a"}]
        register_pre_encoded_json(a, '[{"role":"user","content":"a"}]')
        assert lookup_pre_encoded_json(a) is not None
        assert lookup_pre_encoded_json(b) is None


class TestPreparedRowsProjectionCache:
    def test_merged_history_and_projection_cached_until_new_prepared_rows(self, monkeypatch):
        calls = {"display": 0, "todo": 0}
        raw = [
            {"_row_id": 1, "role": "user", "content": "hi"},
            {"_row_id": 2, "role": "assistant", "content": "hello"},
        ]
        prepared = PreparedRows(
            fingerprint=("fp1",),
            live_rows=raw,
            live={1, 2},
            display=raw,
            truncated=False,
        )
        merged = merged_prepared_history(prepared)
        assert merged is merged_prepared_history(prepared)
        assert lookup_prepared_history(merged) is prepared
        assert [r["row_id"] for r in merged] == [1, 2]

        import gateway.session_assist as sa
        import gateway.session_controls as sc
        import tui_gateway.tool_progress as tp

        monkeypatch.setattr(sa, "_load_submissions", lambda auth, lineage: {})

        def fake_display(rows, profile_id):
            calls["display"] += 1
            return [{"role": r["role"], "text": r["content"], "row_id": r["row_id"]} for r in rows]

        def fake_todo(rows):
            calls["todo"] += 1
            return {"items": []}

        monkeypatch.setattr(sc, "display_projection", fake_display)
        monkeypatch.setattr(tp, "_todo_state_from_history", fake_todo)

        no_home = SimpleNamespace(state_meta=SimpleNamespace(get=lambda key: None))
        authority = SimpleNamespace(profile_id="prof-1", persistence=no_home)
        r1 = project_resume_cached(
            authority, "s1", merged, display_projection_wanted=True, display_only=False
        )
        r2 = project_resume_cached(
            authority, "s1", merged, display_projection_wanted=True, display_only=False
        )
        assert calls == {"display": 1, "todo": 1}
        assert r1[0] is r2[0]
        assert r1[1] is r2[1]
        assert lookup_pre_encoded_json(r1[0]) is not None
        assert lookup_pre_encoded_json(r1[1]) is not None

        # Switching to display_only=True reuses cached display_messages & todo_state without re-projecting.
        r3 = project_resume_cached(
            authority, "s1", merged, display_projection_wanted=True, display_only=True
        )
        assert calls == {"display": 1, "todo": 1}
        assert r3[1] is r1[1]
        assert r3[3] is not None
        assert lookup_pre_encoded_json(r3[3]) is not None


class TestDisplayFingerprintCache:
    def test_fingerprint_cache_invalidates_on_same_and_external_write(self, tmp_path):
        import sqlite3
        from persistence.conversation.messages import NewMessage
        from persistence.conversation.sessions import NewSession
        from persistence.core.identity import SessionId
        from persistence_assembly import open_persistence, profile_scope

        store = open_persistence(profile_scope(home=tmp_path), eager=True)
        try:
            sid = SessionId("fp-test-session")
            store.sessions.create(NewSession(session_id=sid, source="gui"))
            store.messages.append(sid, NewMessage(role="user", content="hello"))

            fp1 = store.messages.display_fingerprint(sid)
            # Second call hits cache and matches bit-for-bit.
            assert store.messages.display_fingerprint(sid) == fp1

            # Same-store write invalidates immediately.
            store.messages.append(sid, NewMessage(role="assistant", content="world"))
            fp2 = store.messages.display_fingerprint(sid)
            assert fp2 != fp1
            assert store.messages.display_fingerprint(sid) == fp2

            # External SQLite connection write bumps PRAGMA data_version and invalidates immediately.
            ext = sqlite3.connect(str(tmp_path / "state.db"))
            try:
                ext.execute(
                    "UPDATE messages SET finish_reason = 'stop' WHERE session_id = ?",
                    (str(sid),),
                )
                ext.commit()
            finally:
                ext.close()

            fp3 = store.messages.display_fingerprint(sid)
            assert fp3 != fp2
        finally:
            store.close()


class TestGitProbeBranchFastPath:
    def test_non_git_dir_returns_empty_without_spawning_git(self, tmp_path, monkeypatch):
        from tui_gateway import git_probe

        called = []
        monkeypatch.setattr(git_probe, "run_git", lambda *a, **kw: called.append(a) or "nope")
        for key in ("GIT_DIR", "GIT_WORK_TREE", "GIT_CEILING_DIRECTORIES", "GIT_DISCOVERY_ACROSS_FILESYSTEM"):
            monkeypatch.delenv(key, raising=False)
        assert git_probe.branch(str(tmp_path)) == ""
        assert called == []
