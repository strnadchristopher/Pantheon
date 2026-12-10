"""Tests for existing sessions.auto_archive / sessions.auto_archive_days safety and GPUI config RPCs."""

from __future__ import annotations

import time
from types import SimpleNamespace

import pytest

from persistence.conversation.sessions import END_REASON_COMPRESSION, NewSession
from persistence.core.identity import SessionId
from persistence_assembly import open_persistence, profile_scope
from session_retention import run_auto_archive
from tests.fixtures.storage_holder import raw_holder
from tests.fixtures.storage_seed import seed_messages, seed_session


def test_config_rpc_reads_and_writes_sessions_auto_archive_and_fractional_days(tmp_path, monkeypatch):
    from tui_gateway import server

    cfg_path = tmp_path / "config.yaml"
    cfg_path.write_text("model:\n  default: test-model\n", encoding="utf-8")
    monkeypatch.setenv("HERMES_HOME", str(tmp_path))
    monkeypatch.setattr(server, "_hermes_home", tmp_path)

    # Defaults before setting
    assert server.dispatch({"id": 1, "method": "config.get", "params": {"key": "sessions.auto_archive"}})["result"] == {"value": False}
    assert server.dispatch({"id": 2, "method": "config.get", "params": {"key": "sessions.auto_archive_days"}})["result"] == {"value": 3.0}

    # Enable + set 1 day (24h) and fractional days
    r1 = server.dispatch({"id": 3, "method": "config.set", "params": {"key": "sessions.auto_archive", "value": True}})
    assert r1["result"] == {"key": "sessions.auto_archive", "value": True, "saved": True}
    r2 = server.dispatch({"id": 4, "method": "config.set", "params": {"key": "sessions.auto_archive_days", "value": 1}})
    assert r2["result"] == {"key": "sessions.auto_archive_days", "value": 1, "saved": True}
    r3 = server.dispatch({"id": 5, "method": "config.set", "params": {"key": "sessions.auto_archive_days", "value": 0.5}})
    assert r3["result"] == {"key": "sessions.auto_archive_days", "value": 0.5, "saved": True}

    assert server.dispatch({"id": 6, "method": "config.get", "params": {"key": "sessions.auto_archive"}})["result"] == {"value": True}
    assert server.dispatch({"id": 7, "method": "config.get", "params": {"key": "sessions.auto_archive_days"}})["result"] == {"value": 0.5}

    # Invalid values (including OverflowError from 10**400) are rejected without crashing
    for rid, bad_val in ((8, 0), (9, True), (10, 10**400), (11, float("inf")), (12, float("nan"))):
        bad = server.dispatch({"id": rid, "method": "config.set", "params": {"key": "sessions.auto_archive_days", "value": bad_val}})
        assert bad["error"]["code"] == 4002, (bad_val, bad)


def _seed_old(db, sid: str, source: str, ts: float, cwd: str, parent: str | None = None) -> None:
    kwargs: dict = {"cwd": cwd}
    if parent is not None:
        kwargs["parent_session_id"] = SessionId(parent)
    seed_session(db, sid, source, **kwargs)
    raw_holder(db)._write_sql("UPDATE sessions SET started_at = ? WHERE id = ?", (ts, sid))


def test_auto_archive_protects_open_compressed_chat_across_logical_lineage(tmp_path, monkeypatch):
    monkeypatch.setenv("HERMES_HOME", str(tmp_path))
    now = time.time()
    old = now - 5 * 86400
    db = open_persistence(profile_scope(), eager=True)
    try:
        # Compressed lineage: root -> tip (tip is idle 5 days)
        _seed_old(db, "comp-root", "gui", old - 100, str(tmp_path))
        seed_messages(db, "comp-root", {"role": "user", "content": "start", "timestamp": old - 90})
        db.sessions.end("comp-root", END_REASON_COMPRESSION)
        _seed_old(db, "comp-tip", "gui", old, str(tmp_path), parent="comp-root")
        seed_messages(db, "comp-tip", {"role": "user", "content": "continued", "timestamp": old + 1})

        # Unrelated idle chat that SHOULD be archived
        _seed_old(db, "plain-idle", "gui", old, str(tmp_path))
        seed_messages(db, "plain-idle", {"role": "user", "content": "old", "timestamp": old + 1})

        # Logical root is open in client -> neither comp-tip nor comp-root may be selected or archived.
        res = run_auto_archive(db, idle_days=1, min_interval_hours=0, exclude_ids=("comp-root",))
        assert res["archived"] == 1
        assert db.sessions.get("plain-idle").archived is True
        assert db.sessions.get("comp-tip").archived is False
        assert db.sessions.get("comp-root").archived is False

        # Turn lease on root also protects comp-tip even with empty exclude_ids.
        raw_holder(db)._write_sql(
            "INSERT INTO session_turn_leases (conversation_id, holder, acquired_at, expires_at) VALUES (?, ?, ?, ?)",
            ("comp-root", "worker-x", now, now + 300),
        )
        assert db.maintenance.list_idle_archive_candidates(1) == ()
        assert db.maintenance.auto_archive_lineage(SessionId("comp-tip"), cutoff=now - 86400) is False
        assert db.sessions.get("comp-tip").archived is False
    finally:
        db.close()


def test_auto_archive_rechecks_eligibility_atomically_inside_write_txn(tmp_path, monkeypatch):
    monkeypatch.setenv("HERMES_HOME", str(tmp_path))
    now = time.time()
    old = now - 5 * 86400
    db = open_persistence(profile_scope(), eager=True)
    try:
        for sid in ("race-pin", "race-active", "race-lease", "race-worker", "race-tab", "race-clean"):
            _seed_old(db, sid, "gui", old, str(tmp_path))
        _seed_old(db, "race-fresh-1d", "gui", now - 12 * 3600, str(tmp_path))

        # Inject concurrent mutations BETWEEN list_idle_archive_candidates and auto_archive_lineage.
        live_tabs: list[str] = []
        mutated = {"done": False}
        orig_archive = db.maintenance.auto_archive_lineage

        def racing_archive(session_id, **kwargs):
            if not mutated["done"]:
                mutated["done"] = True
                db.sessions.set_pinned("race-pin", True)
                seed_messages(db, "race-active", {"role": "user", "content": "resumed!", "timestamp": now - 60})
                raw_holder(db)._write_sql(
                    "INSERT INTO session_turn_leases (conversation_id, holder, acquired_at, expires_at) VALUES (?, ?, ?, ?)",
                    ("race-lease", "turn-1", now, now + 300),
                )
                raw_holder(db)._write_sql(
                    "INSERT INTO worker_executions "
                    "(execution_id, session_id, kind, owner_epoch, generation, status, adoption_digest, last_sequence) "
                    "VALUES (?, ?, 'compute', 1, 1, 'running', 'dig', 0)",
                    ("exec-race", "race-worker"),
                )
                live_tabs.append("race-tab")
            return orig_archive(session_id, **kwargs)

        monkeypatch.setattr(db.maintenance, "auto_archive_lineage", racing_archive)
        res = run_auto_archive(db, idle_days=1, min_interval_hours=0, exclude_ids_fn=lambda: tuple(live_tabs))

        assert mutated["done"] is True
        assert res["archived"] == 1
        assert db.sessions.get("race-clean").archived is True
        for spared in ("race-pin", "race-active", "race-lease", "race-worker", "race-tab", "race-fresh-1d"):
            assert db.sessions.get(spared).archived is False, spared

        # Re-checking already-archived race-clean returns False (no double-count).
        assert orig_archive(SessionId("race-clean"), cutoff=now - 86400) is False
    finally:
        db.close()


def test_auto_archive_protects_canonical_reset_lineage_and_running_workers(tmp_path, monkeypatch):
    import json
    from persistence.sqlite._schema_ddl import POLICY_PREFIX

    monkeypatch.setenv("HERMES_HOME", str(tmp_path))
    now = time.time()
    old = now - 5 * 86400
    db = open_persistence(profile_scope(), eager=True)
    try:
        # Canonical reset lineage: logical root holds an active lease while reset-tip is 5 days idle.
        _seed_old(db, "reset-root", "gui", old - 100, str(tmp_path))
        db.sessions.end("reset-root", "session_reset")
        _seed_old(db, "reset-tip", "gui", old, str(tmp_path), parent="reset-root")
        raw_holder(db)._write_sql("UPDATE sessions SET chat_id = ? WHERE id = ?", ("reset-root", "reset-tip"))
        raw_holder(db)._write_sql(
            "INSERT OR REPLACE INTO state_meta (key, value) VALUES (?, ?)",
            (
                POLICY_PREFIX + "reset-root",
                json.dumps({"session_id": "reset-root", "lineage": ["reset-root", "reset-tip"]}),
            ),
        )
        raw_holder(db)._write_sql(
            "INSERT INTO session_turn_leases (conversation_id, holder, acquired_at, expires_at) VALUES (?, ?, ?, ?)",
            ("reset-root", "lease-holder", now, now + 300),
        )

        # Idle session with running compute worker vs terminal worker.
        _seed_old(db, "worker-running", "gui", old, str(tmp_path))
        raw_holder(db)._write_sql(
            "INSERT INTO worker_executions "
            "(execution_id, session_id, kind, owner_epoch, generation, status, adoption_digest, last_sequence) "
            "VALUES (?, ?, 'compute', 1, 1, 'running', 'dig1', 0)",
            ("exec-run", "worker-running"),
        )
        _seed_old(db, "worker-done", "gui", old, str(tmp_path))
        raw_holder(db)._write_sql(
            "INSERT INTO worker_executions "
            "(execution_id, session_id, kind, owner_epoch, generation, status, adoption_digest, last_sequence) "
            "VALUES (?, ?, 'compute', 1, 1, 'terminal', 'dig2', 1)",
            ("exec-done", "worker-done"),
        )

        assert db.maintenance.list_idle_archive_candidates(1) == (SessionId("worker-done"),)
        assert db.maintenance.auto_archive_lineage(SessionId("reset-tip"), cutoff=now - 86400) is False
        assert db.maintenance.auto_archive_lineage(SessionId("worker-running"), cutoff=now - 86400) is False
        res = run_auto_archive(db, idle_days=1, min_interval_hours=0)
        assert res["archived"] == 1
        assert db.sessions.get("reset-tip").archived is False
        assert db.sessions.get("worker-running").archived is False
        assert db.sessions.get("worker-done").archived is True
    finally:
        db.close()


def test_gateway_housekeeping_state_db_excludes_live_authority_sessions(tmp_path, monkeypatch):
    from gateway import run

    monkeypatch.setenv("HERMES_HOME", str(tmp_path))
    (tmp_path / "config.yaml").write_text(
        "sessions:\n  auto_archive: true\n  auto_archive_days: 1\n  min_interval_hours: 0\n",
        encoding="utf-8",
    )
    now = time.time()
    old = now - 2 * 86400
    db = open_persistence(profile_scope(), eager=True)
    try:
        _seed_old(db, "open-root", "gui", old, str(tmp_path))
        db.sessions.end("open-root", END_REASON_COMPRESSION)
        _seed_old(db, "open-tip", "gui", old, str(tmp_path), parent="open-root")
        _seed_old(db, "closed-old", "gui", old, str(tmp_path))
    finally:
        db.close()

    authority = SimpleNamespace(
        sessions={"open-root": SimpleNamespace(subscribers={"c1": object()}, task=None)},
        executing={},
    )
    runner = SimpleNamespace()
    monkeypatch.setattr("gateway.session_authorities.active_authority", lambda _r: authority)
    run._housekeeping_state_db_maintenance(runner=runner)

    db = open_persistence(profile_scope(), eager=True)
    try:
        assert db.sessions.get("open-root").archived is False
        assert db.sessions.get("open-tip").archived is False
        assert db.sessions.get("closed-old").archived is True
    finally:
        db.close()


@pytest.mark.asyncio
async def test_canonical_reset_conversation_not_archived_when_current_segment_active(tmp_path, monkeypatch):
    from gateway import run as gateway_run
    from gateway.config import GatewayConfig
    from gateway.session import SessionStore
    from gateway.session_authority import initialize_session_authority
    from gateway.session_controls import AuthorityConnection
    from persistence_assembly import close_stores_under, store_location

    monkeypatch.setenv("HERMES_HOME", str(tmp_path))
    monkeypatch.setattr(gateway_run, "_load_gateway_config", lambda: {"model": {"default": "fixture"}, "platform_toolsets": {"cli": []}})
    monkeypatch.setattr(gateway_run, "_resolve_gateway_model", lambda config: "fixture")
    store = SessionStore(tmp_path / "sessions", GatewayConfig())
    runner = gateway_run.GatewayRunner.__new__(gateway_run.GatewayRunner)
    runner.adapters, runner.session_store, runner._session_db, runner._draining = {}, store, store.persistence, False
    profile = str(store_location(store.persistence.scope).parent)
    authority = await initialize_session_authority(runner, profile_id=profile, instance_id="test")
    authority._schedule = lambda ref: None
    conn = AuthorityConnection(
        authority, SimpleNamespace(write=lambda frame: None),
        {"provider": "local", "user_id": "owner", "profile_id": profile, "instance_id": "test"},
    )
    try:
        created = (await conn.dispatch({
            "id": 1, "method": "session.create", "params": {"request_id": "create-reset-root", "source": "gui", "cwd": profile},
        }))["result"]
        logical_root = created["session_id"]
        reset_res = (await conn.dispatch({
            "id": 2, "method": "session.mutate",
            "params": {
                "session_id": logical_root, "request_id": "reset-1",
                "expected_revision": created["revision"], "expected_generation": created["execution_generation"],
                "operation": "reset", "payload": {},
            },
        }))["result"]
        current_seg = reset_res["target_session_id"]
        assert current_seg != logical_root

        # Remove viewer subscribers so no open-tab exclusion hides the bug; put today's message on current segment,
        # and age the logical root row by 5 days.
        authority.sessions[logical_root].subscribers.clear()
        conn.subscriptions.pop(logical_root, None)
        db = authority.persistence
        now = time.time()
        old = now - 5 * 86400
        seed_messages(db, current_seg, {"role": "user", "content": "fresh message today", "timestamp": now})
        raw_holder(db)._write_sql(
            "UPDATE sessions SET started_at = ?, last_activity_at = ?, ended_at = ? WHERE id = ?",
            (old, old, old, logical_root),
        )

        before_ids = [r["id"] for r in (await conn.dispatch({"id": 3, "method": "session.list", "params": {}}))["result"]["sessions"]]
        assert before_ids == [logical_root]

        assert db.maintenance.list_idle_archive_candidates(1) == ()
        assert db.maintenance.auto_archive_lineage(SessionId(logical_root), cutoff=now - 86400) is False
        res = run_auto_archive(db, idle_days=1, min_interval_hours=0)
        assert res["archived"] == 0
        assert db.sessions.get(logical_root).archived is False
        assert db.sessions.get(current_seg).archived is False

        after_ids = [r["id"] for r in (await conn.dispatch({"id": 4, "method": "session.list", "params": {}}))["result"]["sessions"]]
        assert after_ids == [logical_root]
    finally:
        await conn.close()
        close_stores_under(authority.persistence.scope.profile_dir)
