"""Tests for session.list archived/picker contracts and empty GUI draft visibility."""
from contextlib import asynccontextmanager
import json
from types import SimpleNamespace

import pytest

from gateway.session_controls import AuthorityConnection
from persistence_assembly import close_stores_under, store_location
from tests.fixtures.storage_holder import raw_holder
from tests.fixtures.storage_read import session_row
from tests.fixtures.storage_seed import seed_messages, seed_session


@asynccontextmanager
async def _stored_env(tmp_path, monkeypatch):
    from gateway import run
    from gateway.config import GatewayConfig
    from gateway.session import SessionStore
    from gateway.session_authority import initialize_session_authority

    monkeypatch.setenv("HERMES_HOME", str(tmp_path))
    monkeypatch.setattr(run, "_load_gateway_config", lambda: {"platform_toolsets": {"cli": []}})
    store = SessionStore(tmp_path / "sessions", GatewayConfig())
    db = store.persistence
    runner = SimpleNamespace(
        session_store=store,
        _session_db=db,
        adapters={},
        _draining=False,
        _cached_agent_for=lambda route: None,
    )
    runner._adapter_for_source = lambda source: runner.adapters.get(source.platform)
    authority = await initialize_session_authority(runner, profile_id=str(tmp_path), instance_id="owner")
    conn = AuthorityConnection(
        authority,
        object(),
        {"provider": "local", "user_id": "native", "profile_id": str(tmp_path), "instance_id": "owner"},
    )
    try:
        yield conn, authority, db
    finally:
        await conn.close()
        store.close_all_db_handles()


@asynccontextmanager
async def _live_env(tmp_path, monkeypatch):
    from gateway import run
    from gateway.config import GatewayConfig
    from gateway.session import SessionStore
    from gateway.session_authority import initialize_session_authority

    monkeypatch.setenv("HERMES_HOME", str(tmp_path))
    monkeypatch.setattr(run, "_load_gateway_config", lambda: {"model": {"default": "fixture"}, "platform_toolsets": {"cli": []}})
    monkeypatch.setattr(run, "_resolve_gateway_model", lambda config: "fixture")
    store = SessionStore(tmp_path / "sessions", GatewayConfig())
    runner = run.GatewayRunner.__new__(run.GatewayRunner)
    runner.adapters, runner.session_store, runner._session_db, runner._draining = {}, store, store.persistence, False
    authority = await initialize_session_authority(
        runner, profile_id=str(store_location(store.persistence.scope).parent), instance_id="test"
    )
    authority._schedule = lambda ref: None
    conn = AuthorityConnection(authority, SimpleNamespace(write=lambda frame: None), {"user_id": "owner"})
    try:
        yield conn, authority, store
    finally:
        await conn.close()
        close_stores_under(authority.persistence.scope.profile_dir)


@pytest.mark.asyncio
async def test_a_session_link_finds_its_chat_past_newer_mentions_archived_or_hidden(tmp_path, monkeypatch):
    """The desktop's session links (``session_links.rs``) look one id up in the stored listing."""
    async with _stored_env(tmp_path, monkeypatch) as (conn, _authority, db):
        targets = ("local-aaaa1111", "local-bbbb2222", "local-cccc3333")
        for sid in (*targets, *(f"mention-{index:02}" for index in range(25))):
            seed_session(db, sid, "cli", model="m", cwd=str(tmp_path))
            text = "the work" if sid in targets else " ".join(f"see @session:default/{target}" for target in targets)
            seed_messages(db, sid, {"role": "user", "content": text})
            db.sessions.end(sid, "cli_exit")
        db.sessions.set_archived(targets[1], True)
        db.sessions.set_hidden(targets[2], True)

        async def found(target, **params):
            cursor, pages = None, 0
            while True:
                page = (await conn.dispatch({"id": 1, "method": "session.list", "params": {
                    "scope": "stored", "query": target, **params, **({"cursor": cursor} if cursor else {})}}))["result"]
                pages, cursor = pages + 1, page["next_cursor"]
                if target in {row["id"] for row in page["sessions"]}:
                    return pages
                if cursor is None:
                    return None

        # One page of 20 misses a chat that 25 newer ones mention; the default filters never list the others.
        assert await found(targets[0], limit=20) == 2
        assert await found(targets[1], limit=20) is None and await found(targets[2], limit=20) is None
        for target in targets:
            assert await found(target, limit=20, archived="include", include_hidden=True) == 2
            assert await found(target, limit=100, archived="include", include_hidden=True) == 1


@pytest.mark.asyncio
async def test_session_list_stored_archived_modes_and_picker_filtering(tmp_path, monkeypatch):
    async with _stored_env(tmp_path, monkeypatch) as (conn, _authority, db):
        for sid, archived in (("active-msg", False), ("arch-msg", True), ("empty-zero", False),
                              ("empty-asst", False), ("empty-hidden-user", False), ("arch-empty", True)):
            seed_session(db, sid, "cli", model="m", cwd=str(tmp_path))
            db.sessions.end(sid, "cli_exit")
            if archived:
                db.sessions.set_archived(sid, True)

        seed_messages(db, "active-msg", {"role": "user", "content": "hello"})
        seed_messages(db, "arch-msg", {"role": "user", "content": "archived hello"})
        seed_messages(db, "empty-asst", {"role": "assistant", "content": "assistant only"})
        seed_messages(db, "empty-hidden-user", {"role": "user", "content": "scaffolding", "display_kind": "hidden"})

        async def listed(**params):
            resp = await conn.dispatch({"id": 1, "method": "session.list", "params": {"scope": "stored", **params}})
            assert "result" in resp, resp
            return [r["id"] for r in resp["result"]["sessions"]]

        # Default (archived omitted) == "exclude"
        assert set(await listed()) == {"active-msg", "empty-zero", "empty-asst", "empty-hidden-user"}
        assert set(await listed(archived="exclude")) == {"active-msg", "empty-zero", "empty-asst", "empty-hidden-user"}
        assert set(await listed(archived="only")) == {"arch-msg", "arch-empty"}
        assert set(await listed(archived="include")) == {
            "active-msg", "arch-msg", "empty-zero", "empty-asst", "empty-hidden-user", "arch-empty"
        }

        # picker=True never returns empty sessions (no non-hidden user message)
        assert await listed(picker=True) == ["active-msg"]
        assert await listed(picker=True, archived="exclude") == ["active-msg"]
        assert await listed(picker=True, archived="only") == ["arch-msg"]
        assert set(await listed(picker=True, archived="include")) == {"active-msg", "arch-msg"}

        # Invalid archived value is refused
        bad = await conn.dispatch({"id": 2, "method": "session.list", "params": {"scope": "stored", "archived": "bogus"}})
        assert bad["error"]["data"]["reason"] == "invalid_params"

        # Untitled GUI session with only assistant message MUST show in stored listing (not hidden as draft).
        seed_session(db, "stored-gui-asst", "gui", cwd=str(tmp_path))
        seed_messages(db, "stored-gui-asst", {"role": "assistant", "content": "imported"})
        db.sessions.end("stored-gui-asst", "cli_exit")
        assert "stored-gui-asst" in await listed()

        # Untitled GUI session whose first submission failed (terminal admission, 0 messages) MUST show in stored listing.
        seed_session(db, "stored-gui-failed", "gui", cwd=str(tmp_path))
        db.sessions.end("stored-gui-failed", "cli_exit")
        raw_holder(db)._write_sql(
            "INSERT INTO session_admissions "
            "(admission_id, request_id, principal_id, target_session_id, lineage_json, payload_json, payload_digest, intent, status, outcome) "
            "VALUES (?, ?, ?, ?, ?, ?, ?, 'queue', 'terminal', 'error')",
            ("adm-stored-fail", "req-stored-fail", "local-operator", "stored-gui-failed", '["stored-gui-failed"]',
             '{"text": "failed prompt"}', "dig-sf"),
        )
        assert "stored-gui-failed" in await listed()

        # Archived flag is populated on stored canonical rows.
        stored_rows = (await conn.dispatch({
            "id": 3, "method": "session.list", "params": {"scope": "stored", "archived": "include"},
        }))["result"]["sessions"]
        s_arch_map = {r["id"]: r["archived"] for r in stored_rows}
        assert s_arch_map["arch-msg"] is True
        assert s_arch_map["active-msg"] is False


@pytest.mark.asyncio
async def test_session_list_stored_cursor_bound_to_archived_and_picker(tmp_path, monkeypatch):
    async with _stored_env(tmp_path, monkeypatch) as (conn, _authority, db):
        for i in range(4):
            sid = f"u-{i}"
            seed_session(db, sid, "cli", model="m", cwd=str(tmp_path))
            seed_messages(db, sid, {"role": "user", "content": f"q {i}"})
            db.sessions.end(sid, "cli_exit")
        page = (await conn.dispatch({"id": 1, "method": "session.list",
                                     "params": {"scope": "stored", "picker": True, "limit": 1}}))["result"]
        cursor = page["next_cursor"]
        assert cursor is not None
        # Cursor issued with picker=True cannot be reused with picker=False or a different archived mode.
        r1 = await conn.dispatch({"id": 2, "method": "session.list",
                                  "params": {"scope": "stored", "picker": False, "cursor": cursor}})
        assert r1["error"]["data"]["reason"] == "invalid_params"
        r2 = await conn.dispatch({"id": 3, "method": "session.list",
                                  "params": {"scope": "stored", "picker": True, "archived": "include", "cursor": cursor}})
        assert r2["error"]["data"]["reason"] == "invalid_params"


@pytest.mark.asyncio
async def test_session_list_live_archived_and_picker_and_gui_empty_draft(tmp_path, monkeypatch):
    async with _live_env(tmp_path, monkeypatch) as (conn, authority, _store):
        db = authority.persistence
        cwd = str(store_location(db.scope).parent)

        # Create an empty GUI session (no prompt sent) — must stay invisible in default listings
        gui_empty = (await conn.dispatch({
            "id": 1, "method": "session.create",
            "params": {"request_id": "gui-empty-1", "source": "gui", "cwd": cwd},
        }))["result"]["stored_session_id"]

        # Exact request_id retry stays idempotent
        gui_retry = (await conn.dispatch({
            "id": 2, "method": "session.create",
            "params": {"request_id": "gui-empty-1", "source": "gui", "cwd": cwd},
        }))["result"]["stored_session_id"]
        assert gui_retry == gui_empty

        # A CLI session without messages (still visible when picker=False, excluded when picker=True)
        cli_empty = (await conn.dispatch({
            "id": 3, "method": "session.create",
            "params": {"request_id": "cli-empty-1", "source": "cli", "cwd": cwd},
        }))["result"]["stored_session_id"]

        # A CLI session with a user message, and an archived one with a user message
        cli_msg = (await conn.dispatch({
            "id": 4, "method": "session.create",
            "params": {"request_id": "cli-msg-1", "source": "cli", "cwd": cwd},
        }))["result"]["stored_session_id"]
        seed_messages(db, cli_msg, {"role": "user", "content": "hi"})

        arch_msg = (await conn.dispatch({
            "id": 5, "method": "session.create",
            "params": {"request_id": "arch-msg-1", "source": "cli", "cwd": cwd},
        }))["result"]["stored_session_id"]
        seed_messages(db, arch_msg, {"role": "user", "content": "old"})
        db.sessions.set_archived(arch_msg, True)

        # Titled GUI session without messages stays visible when picker=False, hidden when picker=True
        gui_titled = (await conn.dispatch({
            "id": 6, "method": "session.create",
            "params": {"request_id": "gui-titled-1", "source": "gui", "cwd": cwd, "title": "Named Draft"},
        }))["result"]["stored_session_id"]

        async def listed(**params):
            resp = await conn.dispatch({"id": 9, "method": "session.list", "params": params})
            assert "result" in resp, resp
            return {r["id"] for r in resp["result"]["sessions"]}

        # gui_empty is hidden from live listings when no prompt was sent
        assert await listed() == {cli_empty, cli_msg, gui_titled}
        assert await listed(archived="exclude") == {cli_empty, cli_msg, gui_titled}
        assert await listed(archived="only") == {arch_msg}
        assert await listed(archived="include") == {cli_empty, cli_msg, gui_titled, arch_msg}

        # picker=True drops empty sessions (including cli_empty, gui_titled, gui_empty)
        assert await listed(picker=True) == {cli_msg}
        assert await listed(picker=True, archived="only") == {arch_msg}
        assert await listed(picker=True, archived="include") == {cli_msg, arch_msg}

        # Stored listing also hides gui_empty (even if closed)
        db.sessions.end(gui_empty, "gui_close")
        stored_resp = await conn.dispatch({"id": 10, "method": "session.list", "params": {"scope": "stored"}})
        assert gui_empty not in {r["id"] for r in stored_resp["result"]["sessions"]}

        # Submitting a prompt to gui_empty makes it visible immediately in non-picker listings,
        # and once a user message is stored it appears in picker=True too.
        live = authority.sessions[gui_empty]
        conn.subscriptions[gui_empty] = "sub-1"
        live.subscribers["sub-1"] = conn.actor
        submit_resp = await conn.dispatch({
            "id": 11, "method": "prompt.submit",
            "params": {"session_id": gui_empty, "input_id": "in-1", "text": "hello world"},
        })
        assert "result" in submit_resp, submit_resp
        assert gui_empty in await listed()
        assert gui_empty not in await listed(picker=True)  # user message not yet written to messages table
        seed_messages(db, gui_empty, {"role": "user", "content": "hello world"})
        assert gui_empty in await listed(picker=True)

        # Untitled GUI session with only assistant/system messages MUST show in live listings.
        gui_asst = (await conn.dispatch({
            "id": 12, "method": "session.create",
            "params": {"request_id": "gui-asst-1", "source": "gui", "cwd": cwd},
        }))["result"]["stored_session_id"]
        seed_messages(db, gui_asst, {"role": "assistant", "content": "imported reply"})
        assert gui_asst in await listed()

        # Untitled GUI session whose first submission failed (terminal admission, 0 messages) MUST show in live listings.
        gui_failed = (await conn.dispatch({
            "id": 14, "method": "session.create",
            "params": {"request_id": "gui-failed-1", "source": "gui", "cwd": cwd},
        }))["result"]["stored_session_id"]
        raw_holder(db)._write_sql(
            "INSERT INTO session_admissions "
            "(admission_id, request_id, principal_id, target_session_id, lineage_json, payload_json, payload_digest, intent, status, outcome) "
            "VALUES (?, ?, ?, ?, ?, ?, ?, 'queue', 'terminal', 'error')",
            ("adm-fail-1", "req-fail-1", "local-operator", gui_failed, json.dumps([gui_failed]),
             json.dumps({"text": "first question"}), "dig-1"),
        )
        assert gui_failed in await listed()

        # Archived flag is populated on live canonical list rows.
        live_inc = (await conn.dispatch({"id": 16, "method": "session.list", "params": {"archived": "include"}}))["result"]["sessions"]
        arch_by_id = {r["id"]: r["archived"] for r in live_inc}
        assert arch_by_id[arch_msg] is True
        assert arch_by_id[cli_msg] is False


@pytest.mark.asyncio
async def test_closed_canonical_local_session_list_includes_archived_flag(tmp_path, monkeypatch):
    from gateway import run
    from gateway.config import GatewayConfig
    from gateway.session import SessionStore
    from gateway.session_authority import initialize_session_authority

    monkeypatch.setenv("HERMES_HOME", str(tmp_path))
    monkeypatch.setattr(run, "_load_gateway_config", lambda: {"model": {"default": "fixture"}, "platform_toolsets": {"cli": []}})
    monkeypatch.setattr(run, "_resolve_gateway_model", lambda config: "fixture")
    store = SessionStore(tmp_path / "sessions", GatewayConfig())
    runner = run.GatewayRunner.__new__(run.GatewayRunner)
    runner.adapters, runner.session_store, runner._session_db, runner._draining = {}, store, store.persistence, False
    profile = str(store_location(store.persistence.scope).parent)
    authority = await initialize_session_authority(runner, profile_id=profile, instance_id="test")
    authority._schedule = lambda ref: None
    conn = AuthorityConnection(
        authority, SimpleNamespace(write=lambda frame: None),
        {"provider": "local", "user_id": "native", "profile_id": profile, "instance_id": "test"},
    )
    try:
        db = authority.persistence
        cwd = profile
        cli_create = (await conn.dispatch({
            "id": 1, "method": "session.create", "params": {"request_id": "c-open", "source": "cli", "cwd": cwd},
        }))["result"]
        arch_create = (await conn.dispatch({
            "id": 2, "method": "session.create", "params": {"request_id": "c-arch", "source": "cli", "cwd": cwd},
        }))["result"]
        cli_closed = cli_create["stored_session_id"]
        arch_closed = arch_create["stored_session_id"]
        seed_messages(db, cli_closed, {"role": "user", "content": "active closed"})
        seed_messages(db, arch_closed, {"role": "user", "content": "archived closed"})
        db.sessions.set_archived(arch_closed, True)
        d1 = await conn.dispatch({"id": 3, "method": "session.detach", "params": {
            "session_id": cli_closed, "subscription_id": cli_create["subscription_id"], "end_reason": "tui_close",
        }})
        d2 = await conn.dispatch({"id": 4, "method": "session.detach", "params": {
            "session_id": arch_closed, "subscription_id": arch_create["subscription_id"], "end_reason": "tui_close",
        }})
        assert "result" in d1 and "result" in d2

        # Live-closed canonical rows branch (_closed_local_session with live entry present, unviewed & ended)
        stored_inc = (await conn.dispatch({
            "id": 5, "method": "session.list", "params": {"scope": "stored", "archived": "include"},
        }))["result"]["sessions"]
        by_id = {r["id"]: r for r in stored_inc}
        assert by_id[arch_closed]["archived"] is True
        assert by_id[cli_closed]["archived"] is False

        # Cold-closed canonical rows branch (_closed_local_session with live entry absent, via _stored_closed)
        authority.sessions.pop(arch_closed, None)
        authority.sessions.pop(cli_closed, None)
        stored_only = (await conn.dispatch({
            "id": 6, "method": "session.list", "params": {"scope": "stored", "archived": "only"},
        }))["result"]["sessions"]
        only_by_id = {r["id"]: r for r in stored_only}
        assert only_by_id[arch_closed]["archived"] is True
        assert cli_closed not in only_by_id
    finally:
        await conn.close()
        close_stores_under(authority.persistence.scope.profile_dir)


def test_user_message_partial_index_used_by_sqlite_planner(tmp_path):
    from persistence_assembly import open_persistence, profile_scope

    db = open_persistence(profile_scope(home=tmp_path), eager=True)
    try:
        idx = raw_holder(db)._read_one(
            "SELECT sql FROM sqlite_master WHERE type = 'index' AND name = 'idx_messages_user_session'"
        )
        assert idx is not None and "role = 'user'" in idx["sql"]
        plan = raw_holder(db)._read_all(
            "EXPLAIN QUERY PLAN SELECT s.id FROM sessions s "
            "WHERE EXISTS (SELECT 1 FROM messages m INDEXED BY idx_messages_user_session "
            "WHERE m.session_id = s.id "
            "AND m.role = 'user' AND COALESCE(m.display_kind, '') <> 'hidden' "
            "AND (m.active = 1 OR m.compacted = 1))"
        )
        details = " ".join(str(row["detail"]) for row in plan)
        assert "idx_messages_user_session" in details, details
    finally:
        db.close()


def test_tui_gateway_session_list_archived_and_picker(tmp_path, monkeypatch):
    import tui_gateway.server as srv
    from persistence_assembly import open_persistence, profile_scope

    db = open_persistence(profile_scope(home=tmp_path), eager=True)
    monkeypatch.setattr(srv, "_get_db", lambda: db)
    try:
        for sid, archived in (("s-active", False), ("s-arch", True), ("s-empty", False), ("s-gui", False)):
            seed_session(db, sid, "gui" if sid == "s-gui" else "cli", cwd=str(tmp_path))
            if archived:
                db.sessions.set_archived(sid, True)
        seed_messages(db, "s-active", {"role": "user", "content": "hi"})
        seed_messages(db, "s-arch", {"role": "user", "content": "old"})

        def _ids(**params):
            resp = srv._methods["session.list"](1, params)
            assert "error" not in resp, resp
            return {r["id"] for r in resp["result"]["sessions"]}

        assert _ids() == {"s-active", "s-empty"}
        assert _ids(archived="only") == {"s-arch"}
        assert _ids(archived="include") == {"s-active", "s-arch", "s-empty"}
        assert _ids(picker=True) == {"s-active"}
        assert _ids(picker=True, archived="include") == {"s-active", "s-arch"}
        full = srv._methods["session.list"](1, {"archived": "include"})["result"]["sessions"]
        assert {r["id"]: r["archived"] for r in full} == {"s-active": False, "s-arch": True, "s-empty": False}
    finally:
        db.close()


def test_populated_gui_compression_lineage_visible_under_last_active_and_started_at(tmp_path):
    from persistence.conversation.sessions import END_REASON_COMPRESSION, SessionOrder, SessionQuery, SessionWindow
    from persistence.sqlite.conversation._store.sessions import list_sessions_rich
    from persistence_assembly import open_persistence, profile_scope

    db = open_persistence(profile_scope(home=tmp_path), eager=True)
    try:
        # Populated lineage whose compression root has 0 messages & no title: must show as tip under both orderings.
        seed_session(db, "gui-comp-root", "gui", cwd=str(tmp_path))
        db.sessions.end("gui-comp-root", END_REASON_COMPRESSION)
        seed_session(db, "gui-comp-tip", "gui", parent_session_id="gui-comp-root", cwd=str(tmp_path))
        seed_messages(db, "gui-comp-tip", {"role": "user", "content": "actual user turn in tip"})

        # Truly empty GUI compression lineage (0 messages & no title in any segment): still hidden.
        seed_session(db, "gui-empty-comp-root", "gui", cwd=str(tmp_path))
        db.sessions.end("gui-empty-comp-root", END_REASON_COMPRESSION)
        seed_session(db, "gui-empty-comp-tip", "gui", parent_session_id="gui-empty-comp-root", cwd=str(tmp_path))

        holder = raw_holder(db)
        for order_last_active in (True, False):
            rich_rows = list_sessions_rich(
                holder, limit=1, offset=0, order_by_last_active=order_last_active, include_archived=False,
            )
            assert [r["id"] for r in rich_rows] == ["gui-comp-tip"]
            assert rich_rows[0]["message_count"] == 1

        for order in (SessionOrder.LAST_ACTIVE, SessionOrder.STARTED_AT):
            listed = db.sessions.list_sessions(
                SessionQuery(order=order, include_archived=False), SessionWindow(limit=1, offset=0), compact_rows=True,
            )
            assert [entry.session.session_id for entry in listed] == ["gui-comp-tip"]
    finally:
        db.close()
