"""Tests for the 24h inactive-chat auto-archive sweep and ui-settings gate."""
import json
import logging
from types import SimpleNamespace

import pytest

from persistence_assembly import open_persistence, profile_scope
from tests.fixtures.storage_holder import raw_holder
from tests.fixtures.storage_read import session_row
from tests.fixtures.storage_seed import seed_messages, seed_session


def _write_ui_settings(home, settings: dict) -> None:
    path = home / "desktop" / "ui-settings.json"
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps({"settings": settings, "revision": 1}), encoding="utf-8")


def _set_activity(db, sid: str, ts: float) -> None:
    raw_holder(db)._execute_write(
        lambda conn: conn.execute(
            "UPDATE sessions SET started_at = ?, last_activity_at = ? WHERE id = ?",
            (ts, ts, sid),
        )
    )


def test_auto_archive_inactive_respects_threshold_exclusions_and_idempotency(tmp_path, caplog):
    from session_retention import AUTO_ARCHIVE_INACTIVE_SECONDS, run_auto_archive_inactive

    assert AUTO_ARCHIVE_INACTIVE_SECONDS == 24 * 60 * 60
    db = open_persistence(profile_scope(home=tmp_path), eager=True)
    try:
        now = 1_800_000_000.0
        stale = now - AUTO_ARCHIVE_INACTIVE_SECONDS - 60.0
        fresh = now - AUTO_ARCHIVE_INACTIVE_SECONDS + 300.0

        for sid, source in (
            ("stale-gui", "gui"),
            ("fresh-cli", "cli"),
            ("pinned-cli", "cli"),
            ("cron-job", "cron"),
            ("tool-sys", "tool"),
            ("subagent-row", "subagent"),
            ("delegate-child", "gui"),
            ("open-tab", "gui"),
            ("running-turn", "gui"),
            ("leased-turn", "gui"),
            ("bot-chat", "gui"),
        ):
            seed_session(db, sid, source, cwd=str(tmp_path))
            seed_messages(db, sid, {"role": "user", "content": sid})
            _set_activity(db, sid, fresh if sid == "fresh-cli" else stale)
            # seed_messages stamps time.time() on messages; backdate message timestamps too
            raw_holder(db)._execute_write(
                lambda conn, _sid=sid, _ts=(fresh if sid == "fresh-cli" else stale): conn.execute(
                    "UPDATE messages SET timestamp = ? WHERE session_id = ?", (_ts, _sid)
                )
            )

        db.sessions.set_pinned("pinned-cli", True)
        db.sessions.set_title("bot-chat", "Bot Chat")
        db.sessions.set_hidden("bot-chat", True)
        raw_holder(db)._execute_write(
            lambda conn: conn.execute(
                "UPDATE sessions SET model_config = ? WHERE id = ?",
                (json.dumps({"_delegate_from": "stale-gui"}), "delegate-child"),
            )
        )
        raw_holder(db)._execute_write(
            lambda conn: conn.execute(
                "INSERT INTO session_turn_leases (conversation_id, holder, acquired_at, expires_at) VALUES (?, 'h', ?, ?)",
                ("leased-turn", now - 10, now + 600),
            )
        )

        # Default ui-settings absent -> enabled (True)
        with caplog.at_level(logging.DEBUG, logger="hermes_state"):
            res = run_auto_archive_inactive(
                db,
                profile_dir=tmp_path,
                now=now,
                open_session_ids=("open-tab",),
                running_session_ids=("running-turn",),
            )
        assert res == {"skipped": False, "archived": 1}
        assert session_row(db, "stale-gui")["archived"] == 1
        assert session_row(db, "stale-gui")["auto_archived"] == 1

        # All exclusions must remain unarchived
        for kept in (
            "fresh-cli",
            "pinned-cli",
            "cron-job",
            "tool-sys",
            "subagent-row",
            "delegate-child",
            "open-tab",
            "running-turn",
            "leased-turn",
            "bot-chat",
        ):
            assert session_row(db, kept)["archived"] == 0, f"{kept} was unexpectedly archived"

        # Idempotent second run
        res2 = run_auto_archive_inactive(
            db,
            profile_dir=tmp_path,
            now=now,
            open_session_ids=("open-tab",),
            running_session_ids=("running-turn",),
        )
        assert res2 == {"skipped": False, "archived": 0}
        assert any("auto-archive inactive sweep" in r.getMessage() for r in caplog.records)
    finally:
        db.close()


def test_auto_archive_inactive_gated_per_profile_ui_settings(tmp_path):
    from session_retention import run_auto_archive_inactive

    home_a = tmp_path / "profile_a"
    home_b = tmp_path / "profile_b"
    home_a.mkdir()
    home_b.mkdir()
    _write_ui_settings(home_a, {"auto_archive_inactive": False})
    _write_ui_settings(home_b, {"auto_archive_inactive": True})

    now = 1_800_000_000.0
    stale = now - 7200.0
    db_a = open_persistence(profile_scope(home=home_a), eager=True)
    db_b = open_persistence(profile_scope(home=home_b), eager=True)
    try:
        seed_session(db_a, "chat-a", "gui", cwd=str(home_a))
        seed_session(db_b, "chat-b", "gui", cwd=str(home_b))
        _set_activity(db_a, "chat-a", stale)
        _set_activity(db_b, "chat-b", stale)

        assert run_auto_archive_inactive(db_a, profile_dir=home_a, inactive_seconds=3600.0, now=now) == {
            "skipped": True,
            "archived": 0,
        }
        assert session_row(db_a, "chat-a")["archived"] == 0

        assert run_auto_archive_inactive(db_b, profile_dir=home_b, inactive_seconds=3600.0, now=now) == {
            "skipped": False,
            "archived": 1,
        }
        assert session_row(db_b, "chat-b")["archived"] == 1
    finally:
        db_a.close()
        db_b.close()


def test_tui_gateway_sweep_inactive_chats_excludes_live_tabs(tmp_path, monkeypatch):
    import tui_gateway.server as srv

    db = open_persistence(profile_scope(home=tmp_path), eager=True)
    monkeypatch.setattr(srv, "_get_db", lambda: db)
    now = 1_800_000_000.0
    stale = now - 100_000.0
    try:
        seed_session(db, "live-tab-key", "gui", cwd=str(tmp_path))
        seed_session(db, "idle-closed-key", "gui", cwd=str(tmp_path))
        _set_activity(db, "live-tab-key", stale)
        _set_activity(db, "idle-closed-key", stale)

        srv._sessions["rt-live"] = {
            "session_key": "live-tab-key",
            "running": False,
            "transport": SimpleNamespace(_closed=False),
        }
        try:
            res = srv._sweep_inactive_chats(now=now, inactive_seconds=86400.0)
        finally:
            srv._sessions.pop("rt-live", None)
        assert res == {"skipped": False, "archived": 1}
        assert session_row(db, "live-tab-key")["archived"] == 0
        assert session_row(db, "idle-closed-key")["archived"] == 1
    finally:
        db.close()
