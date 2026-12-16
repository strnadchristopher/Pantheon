"""Regression tests for loopback transport fast paths and resume inventory caching."""

from __future__ import annotations

import importlib.util
import json
import sys
from pathlib import Path
from unittest.mock import patch


def _load_gateway_bridge():
    root = Path(__file__).resolve().parents[2]
    scripts_dir = root / "apps" / "desktop-gpui" / "scripts"
    path = scripts_dir / "gateway_bridge.py"
    spec = importlib.util.spec_from_file_location("test_gateway_bridge_mod", path)
    assert spec is not None and spec.loader is not None
    mod = importlib.util.module_from_spec(spec)
    scripts_str = str(scripts_dir)
    added = scripts_str not in sys.path
    if added:
        sys.path.insert(0, scripts_str)
    try:
        spec.loader.exec_module(mod)
    finally:
        if added and scripts_str in sys.path:
            sys.path.remove(scripts_str)
    return mod


def test_connection_stats_observe_skips_json_loads_with_large_trailing_info():
    bridge = _load_gateway_bridge()
    stats = bridge.ConnectionStats()
    big_frame = json.dumps(
        {
            "jsonrpc": "2.0",
            "id": 7,
            "result": {
                "session_id": "local-abc123",
                "messages": [{"role": "user", "content": "x" * 20000}],
                "running": True,
                "info": {"system_prompt": "p" * 25000, "tools": {"file": ["read_file"]}},
            },
        },
        separators=(",", ":"),
    )
    with patch.object(bridge.json, "loads", side_effect=AssertionError("should not json.loads large resume reply")):
        stats.observe(big_frame)
    assert "local-abc123" in stats.running

    stopped_frame = big_frame.replace('"running":true', '"running":false')
    with patch.object(bridge.json, "loads", side_effect=AssertionError("should not json.loads large resume reply")):
        stats.observe(stopped_frame)
    assert "local-abc123" not in stats.running


def test_clone_inventory_isolates_nested_mutations():
    from gateway.session_local_inventory import _clone_inventory

    original = {
        "tools": {"file": ["read_file", "patch"]},
        "skills": {"general": ["demo"]},
        "mcp_servers": [{"name": "srv", "connected": True}],
        "enabled_toolsets": ["file"],
        "version": "1.0",
    }
    cloned = _clone_inventory(original)
    cloned["tools"]["poisoned"] = ["bad"]
    cloned["tools"]["file"].append("extra")
    cloned["mcp_servers"][0]["connected"] = False
    cloned["enabled_toolsets"].append("terminal")

    assert "poisoned" not in original["tools"]
    assert original["tools"]["file"] == ["read_file", "patch"]
    assert original["mcp_servers"][0]["connected"] is True
    assert original["enabled_toolsets"] == ["file"]


def test_project_cache_reuses_and_invalidates_on_wal_change(tmp_path, monkeypatch):
    from gateway import session_local_inventory
    from hermes_cli import projects_db as pdb

    monkeypatch.setenv("HERMES_HOME", str(tmp_path))
    db_path = tmp_path / "projects.db"
    db_path.write_bytes(b"db-v1")
    wal_path = Path(f"{db_path}-wal")

    calls = []

    class _FakeProj:
        id = "p1"
        slug = "demo"
        name = "Demo"
        primary_path = str(tmp_path / "repo")

    class _DummyConn:
        def __enter__(self):
            return self

        def __exit__(self, *exc):
            return False

    monkeypatch.setattr(pdb, "projects_db_path", lambda: db_path)
    monkeypatch.setattr(pdb, "connect_closing", lambda: _DummyConn())
    monkeypatch.setattr(pdb, "project_for_path", lambda _conn, _cwd: (calls.append(1), _FakeProj())[1])

    with session_local_inventory._project_cache_lock:
        session_local_inventory._project_cache.clear()

    repo = str(tmp_path / "repo")
    first = session_local_inventory._project(repo)
    second = session_local_inventory._project(repo)
    assert first == second == {"id": "p1", "slug": "demo", "name": "Demo", "primary_path": repo}
    assert len(calls) == 1

    # WAL write invalidates the cached project lookup immediately.
    wal_path.write_bytes(b"wal-frame-1")
    third = session_local_inventory._project(repo)
    assert third == first
    assert len(calls) == 2
