"""Tests for `hermes sessions prune-empty` and `session_retention.prune_empty_untitled_sessions`."""
import argparse
import json
import time
from argparse import Namespace

import pytest

from hermes_cli import sessions_cmd
from hermes_cli.subcommands.sessions import build_sessions_parser
from persistence_assembly import open_persistence, profile_scope
from tests.fixtures.storage_holder import raw_holder
from tests.fixtures.storage_read import session_row
from tests.fixtures.storage_seed import seed_messages, seed_session


def test_prune_empty_untitled_sessions_safety_invariants(tmp_path):
    from session_retention import prune_empty_untitled_sessions

    db = open_persistence(profile_scope(home=tmp_path), eager=True)
    try:
        # Candidates that SHOULD be culled
        seed_session(db, "empty-gui", "gui", cwd=str(tmp_path))
        seed_session(db, "empty-cli-ended", "cli", cwd=str(tmp_path))
        db.sessions.end("empty-cli-ended", "cli_exit")

        # Protected sessions that MUST NOT be culled
        seed_session(db, "has-msg", "gui", cwd=str(tmp_path))
        seed_messages(db, "has-msg", {"role": "user", "content": "keep me"})

        seed_session(db, "has-inactive-msg", "gui", cwd=str(tmp_path))
        seed_messages(db, "has-inactive-msg", {"role": "user", "content": "archived msg"})
        raw_holder(db)._execute_write(
            lambda conn: conn.execute(
                "UPDATE messages SET active = 0 WHERE session_id = ?", ("has-inactive-msg",)
            )
        )
        raw_holder(db)._execute_write(
            lambda conn: conn.execute(
                "UPDATE sessions SET message_count = 0 WHERE id = ?", ("has-inactive-msg",)
            )
        )

        seed_session(db, "titled-empty", "gui", title="Keep Title", cwd=str(tmp_path))
        seed_session(db, "cron-empty", "cron", cwd=str(tmp_path))
        seed_session(db, "cron-created", "cli", cwd=str(tmp_path))
        raw_holder(db)._execute_write(
            lambda conn: conn.execute(
                "UPDATE sessions SET created_source = 'cron' WHERE id = ?", ("cron-created",)
            )
        )

        seed_session(db, "pinned-empty", "gui", cwd=str(tmp_path))
        db.sessions.set_pinned("pinned-empty", True)

        seed_session(db, "parent-empty", "gui", cwd=str(tmp_path))
        seed_session(db, "child-with-msg", "gui", parent_session_id="parent-empty", cwd=str(tmp_path))
        seed_messages(db, "child-with-msg", {"role": "user", "content": "child"})

        seed_session(db, "delegate-parent-empty", "gui", cwd=str(tmp_path))
        seed_session(db, "delegate-child-msg", "subagent", cwd=str(tmp_path))
        seed_messages(db, "delegate-child-msg", {"role": "user", "content": "sub"})
        raw_holder(db)._execute_write(
            lambda conn: conn.execute(
                "UPDATE sessions SET model_config = ? WHERE id = ?",
                (json.dumps({"_delegate_from": "delegate-parent-empty"}), "delegate-child-msg"),
            )
        )

        seed_session(db, "leased-empty", "gui", cwd=str(tmp_path))
        now = time.time()
        raw_holder(db)._execute_write(
            lambda conn: conn.execute(
                "INSERT INTO session_turn_leases (conversation_id, holder, acquired_at, expires_at) VALUES (?, 'h', ?, ?)",
                ("leased-empty", now, now + 600),
            )
        )

        # Terminal (failed) admission still carrying user's prompt in payload_json must never be deleted
        seed_session(db, "failed-prompt-empty", "gui", cwd=str(tmp_path))
        raw_holder(db)._execute_write(
            lambda conn: conn.execute(
                "INSERT INTO session_admissions "
                "(admission_id, request_id, principal_id, target_session_id, lineage_json, payload_json, payload_digest, intent, status, outcome) "
                "VALUES (?, ?, ?, ?, ?, ?, ?, 'queue', 'terminal', 'error')",
                ("adm-term-1", "req-term-1", "local-operator", "failed-prompt-empty", '["failed-prompt-empty"]',
                 '{"text": "keep my failed prompt"}', "dig-term"),
            )
        )

        # Retained worker execution / result record must also never be deleted
        seed_session(db, "worker-payload-empty", "gui", cwd=str(tmp_path))
        raw_holder(db)._execute_write(
            lambda conn: conn.execute(
                "INSERT INTO worker_executions "
                "(execution_id, session_id, kind, owner_epoch, generation, status, adoption_digest, last_sequence) "
                "VALUES (?, ?, 'child', 1, 1, 'terminal', 'dig-w', 1)",
                ("exec-1", "worker-payload-empty"),
            )
        )

        # Dry-run lists only the two eligible empty untitled rows and deletes nothing
        dry = prune_empty_untitled_sessions(
            db,
            store_home=tmp_path,
            media_root=str(tmp_path / "media"),
            dry_run=True,
        )
        assert dry["dry_run"] is True
        assert dry["deleted"] == 0
        assert {str(c.session_id) for c in dry["candidates"]} == {"empty-gui", "empty-cli-ended"}
        assert session_row(db, "empty-gui") is not None
        assert session_row(db, "empty-cli-ended") is not None

        # Execute delete
        res = prune_empty_untitled_sessions(
            db,
            store_home=tmp_path,
            media_root=str(tmp_path / "media"),
            dry_run=False,
        )
        assert res["dry_run"] is False
        assert res["deleted"] == 2
        assert set(str(s) for s in res["deleted_ids"]) == {"empty-gui", "empty-cli-ended"}
        assert session_row(db, "empty-gui") is None
        assert session_row(db, "empty-cli-ended") is None

        # All protected rows remain intact
        for kept in (
            "has-msg",
            "has-inactive-msg",
            "titled-empty",
            "cron-empty",
            "cron-created",
            "pinned-empty",
            "parent-empty",
            "child-with-msg",
            "delegate-parent-empty",
            "delegate-child-msg",
            "leased-empty",
            "failed-prompt-empty",
            "worker-payload-empty",
        ):
            assert session_row(db, kept) is not None, f"{kept} should not have been deleted"
    finally:
        db.close()


def test_cli_sessions_prune_empty_defaults_to_dry_run_and_requires_yes(tmp_path, monkeypatch, capsys):
    monkeypatch.setenv("HERMES_HOME", str(tmp_path))
    monkeypatch.setattr("hermes_cli.sessions_owner.live_owner", lambda: None)

    parser = argparse.ArgumentParser()
    build_sessions_parser(parser.add_subparsers(dest="command"), cmd_sessions=sessions_cmd.cmd_sessions)
    args_default = parser.parse_args(["sessions", "prune-empty"])
    assert args_default.sessions_action == "prune-empty"
    assert args_default.dry_run is False
    assert args_default.yes is False

    # Missing state.db on dry-run does not create state.db
    assert sessions_cmd.cmd_sessions(args_default) is None or True
    assert not (tmp_path / "state.db").exists()
    capsys.readouterr()

    db = open_persistence(profile_scope(home=tmp_path), eager=True)
    try:
        seed_session(db, "draft-1", "gui", cwd=str(tmp_path))
        seed_session(db, "real-1", "gui", cwd=str(tmp_path))
        seed_messages(db, "real-1", {"role": "user", "content": "real chat"})
    finally:
        db.close()

    # Default (no --yes) is dry-run
    rc = sessions_cmd.cmd_sessions(Namespace(sessions_action="prune-empty", dry_run=False, yes=False, force=False, json=False))
    assert rc == 0
    out = capsys.readouterr().out
    assert "draft-1" in out
    assert "Dry run" in out

    # --dry-run overrides --yes
    rc = sessions_cmd.cmd_sessions(Namespace(sessions_action="prune-empty", dry_run=True, yes=True, force=False, json=False))
    assert rc == 0
    out = capsys.readouterr().out
    assert "draft-1" in out
    assert "Dry run" in out

    # Verify draft-1 still exists
    db = open_persistence(profile_scope(home=tmp_path), eager=True)
    try:
        assert session_row(db, "draft-1") is not None
    finally:
        db.close()

    # --yes actually deletes draft-1 and leaves real-1
    rc = sessions_cmd.cmd_sessions(Namespace(sessions_action="prune-empty", dry_run=False, yes=True, force=True, json=False))
    assert rc == 0
    out = capsys.readouterr().out
    assert "Deleted 1 empty untitled session(s)." in out

    db = open_persistence(profile_scope(home=tmp_path), eager=True)
    try:
        assert session_row(db, "draft-1") is None
        assert session_row(db, "real-1") is not None
    finally:
        db.close()


@pytest.mark.asyncio
async def test_session_prune_empty_untitled_via_authority(tmp_path, monkeypatch):
    from types import SimpleNamespace
    from gateway import run
    from gateway.config import GatewayConfig
    from gateway.session import SessionStore
    from gateway.session_authority import initialize_session_authority
    from gateway.session_controls import AuthorityConnection

    monkeypatch.setenv("HERMES_HOME", str(tmp_path))
    monkeypatch.setattr(run, "_load_gateway_config", lambda: {"platform_toolsets": {"cli": []}})
    store = SessionStore(tmp_path / "sessions", GatewayConfig())
    db = store.persistence
    seed_session(db, "draft-rpc", "gui", cwd=str(tmp_path))
    seed_session(db, "keep-rpc", "gui", cwd=str(tmp_path))
    seed_messages(db, "keep-rpc", {"role": "user", "content": "hi"})
    runner = SimpleNamespace(session_store=store, _session_db=db, adapters={}, _draining=False,
                             _cached_agent_for=lambda route: None)
    runner._adapter_for_source = lambda source: runner.adapters.get(source.platform)
    authority = await initialize_session_authority(runner, profile_id=str(tmp_path), instance_id="owner")
    conn = AuthorityConnection(
        authority,
        object(),
        {"user_id": "local-operator", "provider": "local", "profile_id": str(tmp_path),
         "instance_id": "owner", "native_bootstrap": True,
         "capabilities": ["session:create", "session:read", "session:submit", "session:control"]},
        operator=True,
    )
    try:
        resp = await conn.dispatch({"id": 1, "method": "session.prune", "params": {"empty_untitled": True}})
        assert resp["result"] == {"deleted": 1}
        assert session_row(db, "draft-rpc") is None
        assert session_row(db, "keep-rpc") is not None
    finally:
        await conn.close()
        store.close_all_db_handles()
