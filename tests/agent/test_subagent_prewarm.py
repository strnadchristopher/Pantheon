"""Unit tests for subagent phase timings, warm pool lease/refill/invalidation,
thread-safety, profile isolation, and no-phantom-session/no-idle-credential invariants.
"""

from __future__ import annotations

import json
import logging
import os
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from types import SimpleNamespace
from unittest.mock import patch

import pytest

from agent.subagents import config as subagent_config
from agent.subagents.prewarm import (
    _scrub_nonsecret_cfg,
    acquire_prewarmed_slot,
    build_prewarm_spec,
    ensure_prewarmed,
    get_cached_context_files_prompt,
    invalidate_prewarm_pool,
    pool_stats,
    shutdown_prewarm_pool,
    wait_for_idle_prewarm,
)
from persistence.conversation.sessions import NewSession, SessionQuery
from persistence_assembly import open_persistence, profile_scope
from tools import schemas as tool_schemas
from tools.registry import invalidate_check_fn_cache, registry


class _StubCompletions:
    def create(self, **kwargs):
        if kwargs.get("stream"):
            delta = SimpleNamespace(content="stub reply", tool_calls=None, reasoning_content=None, reasoning=None)
            choice = SimpleNamespace(index=0, delta=delta, finish_reason="stop")
            usage = SimpleNamespace(prompt_tokens=8, completion_tokens=2)
            return iter([
                SimpleNamespace(choices=[choice], model=kwargs.get("model", "stub-model"), usage=None),
                SimpleNamespace(choices=[], model=kwargs.get("model", "stub-model"), usage=usage),
            ])
        msg = SimpleNamespace(content="stub reply", tool_calls=None, reasoning_content=None)
        choice = SimpleNamespace(index=0, message=msg, finish_reason="stop")
        usage = SimpleNamespace(prompt_tokens=8, completion_tokens=2)
        return SimpleNamespace(choices=[choice], model=kwargs.get("model", "stub-model"), usage=usage)


class _StubOpenAI:
    def __init__(self, **kwargs):
        self.base_url = kwargs.get("base_url") or "https://stub.invalid/v1"
        self.api_key = kwargs.get("api_key") or "stub-key"
        self._http_client = kwargs.get("http_client")
        self.chat = SimpleNamespace(completions=_StubCompletions())

    def is_closed(self):
        return False

    def close(self):
        if self._http_client is not None:
            try:
                self._http_client.close()
            except Exception:
                pass


@pytest.fixture(autouse=True)
def _clean_prewarm_pool(monkeypatch, tmp_path):
    shutdown_prewarm_pool()
    monkeypatch.setenv("HERMES_HOME", str(tmp_path / "default_home"))
    (tmp_path / "default_home").mkdir(parents=True, exist_ok=True)
    yield
    shutdown_prewarm_pool()


def test_prewarm_pool_fills_two_exclusively_leases_and_refills(tmp_path, monkeypatch):
    home = tmp_path / "profile_a"
    home.mkdir(parents=True, exist_ok=True)
    (home / "config.yaml").write_text("model:\n  default: stub-model\n", encoding="utf-8")

    with patch.object(subagent_config, "_load_config", return_value={"prewarm": True, "prewarm_count": 2}):
        spec = build_prewarm_spec(
            profile_home=home,
            enabled_toolsets=["file"],
            disabled_toolsets=[],
            provider="openrouter",
            model="stub-model",
            base_url="https://openrouter.ai/api/v1",
            api_mode="chat_completions",
        )
        ensure_prewarmed(spec)
        assert wait_for_idle_prewarm(timeout=30.0)
        assert pool_stats(home)["ready"] == 2

        slot1 = acquire_prewarmed_slot(spec)
        slot2 = acquire_prewarmed_slot(spec)
        assert slot1 is not None and slot2 is not None
        assert slot1.slot_id != slot2.slot_id
        # Third immediate burst miss while 2 are leased triggers refill cleanly.
        assert pool_stats(home)["ready"] == 0

        assert wait_for_idle_prewarm(timeout=30.0)
        assert pool_stats(home)["ready"] == 2


def test_prewarm_pool_disabled_returns_none(tmp_path):
    home = tmp_path / "profile_off"
    home.mkdir(parents=True, exist_ok=True)
    with patch.object(subagent_config, "_load_config", return_value={"prewarm": False, "prewarm_count": 2}):
        spec = build_prewarm_spec(profile_home=home, enabled_toolsets=["file"], provider="openrouter", model="m")
        assert ensure_prewarmed(spec) == 0
        assert acquire_prewarmed_slot(spec) is None
        assert pool_stats(home)["ready"] == 0


def test_prewarm_invalidates_on_registry_check_fn_config_and_profile(tmp_path):
    home_a = tmp_path / "prof_a"
    home_b = tmp_path / "prof_b"
    home_a.mkdir(parents=True, exist_ok=True)
    home_b.mkdir(parents=True, exist_ok=True)
    cfg_a = home_a / "config.yaml"
    cfg_a.write_text("model:\n  default: m1\n", encoding="utf-8")
    (home_b / "config.yaml").write_text("model:\n  default: m1\n", encoding="utf-8")

    with patch.object(subagent_config, "_load_config", return_value={"prewarm": True, "prewarm_count": 2}):
        spec_a = build_prewarm_spec(profile_home=home_a, enabled_toolsets=["file"], provider="openrouter", model="m1")
        spec_b = build_prewarm_spec(profile_home=home_b, enabled_toolsets=["file"], provider="openrouter", model="m1")
        ensure_prewarmed(spec_a)
        ensure_prewarmed(spec_b)
        assert wait_for_idle_prewarm(timeout=30.0)

        # Profile invalidation only drops profile A, keeping profile B warm.
        invalidate_prewarm_pool(home_a)
        assert pool_stats(home_a)["ready"] == 0
        assert pool_stats(home_b)["ready"] == 2

        # Re-warm A, then bump registry generation -> stale A slot is rejected on acquire.
        ensure_prewarmed(spec_a)
        assert wait_for_idle_prewarm(timeout=30.0)
        registry._generation += 1
        try:
            assert acquire_prewarmed_slot(spec_a) is None
        finally:
            registry._generation -= 1
        assert wait_for_idle_prewarm(timeout=30.0)

        # Bump check_fn epoch -> stale slot rejected.
        invalidate_check_fn_cache()
        assert acquire_prewarmed_slot(spec_b) is None
        assert wait_for_idle_prewarm(timeout=30.0)

        # Edit config.yaml (bump mtime/content) -> old spec_a invalidates on acquire.
        ensure_prewarmed(spec_a)
        assert wait_for_idle_prewarm(timeout=30.0)
        previous_mtime = cfg_a.stat().st_mtime_ns
        cfg_a.write_text("model:\n  default: m2\n  temperature: 0.2\n", encoding="utf-8")
        os.utime(cfg_a, ns=(previous_mtime + 1_000_000_000, previous_mtime + 1_000_000_000))
        assert acquire_prewarmed_slot(spec_a) is None


def test_concurrent_leases_are_exclusive_and_preserve_global_tool_names(tmp_path):
    home = tmp_path / "prof_conc"
    home.mkdir(parents=True, exist_ok=True)
    tool_schemas._last_resolved_tool_names = ["parent_only_sentinel"]

    with patch.object(subagent_config, "_load_config", return_value={"prewarm": True, "prewarm_count": 4}):
        spec = build_prewarm_spec(profile_home=home, enabled_toolsets=["file"], provider="openrouter", model="m")
        ensure_prewarmed(spec, count=4)
        assert wait_for_idle_prewarm(timeout=30.0)
        assert tool_schemas._last_resolved_tool_names == ["parent_only_sentinel"]

        # Hold refills: one finishing mid-race would hand a later caller a fifth, new slot.
        with patch("agent.subagents.prewarm._schedule_fill"), \
                patch("agent.subagents.prewarm._schedule_deferred_refill"), \
                ThreadPoolExecutor(max_workers=6) as ex:
            results = list(ex.map(lambda _: acquire_prewarmed_slot(spec), range(6)))

        leased = [s for s in results if s is not None]
        assert len(leased) == 4
        assert len({s.slot_id for s in leased}) == 4
        assert tool_schemas._last_resolved_tool_names == ["parent_only_sentinel"]
        assert wait_for_idle_prewarm(timeout=30.0)
        assert tool_schemas._last_resolved_tool_names == ["parent_only_sentinel"]


def test_prewarm_holds_no_phantom_sessions_and_scrubs_secrets(tmp_path, monkeypatch):
    home = tmp_path / "prof_clean"
    home.mkdir(parents=True, exist_ok=True)
    (home / "config.yaml").write_text(
        "model:\n  default: stub-model\n  api_key: super-secret-inline-key\n",
        encoding="utf-8",
    )
    monkeypatch.setenv("HERMES_HOME", str(home))
    db = open_persistence(profile_scope(), eager=True)
    try:
        with (
            patch.object(subagent_config, "_load_config", return_value={"prewarm": True, "prewarm_count": 2}),
            patch("agent.credential_pool.load_pool", side_effect=AssertionError("prewarm must not touch credential pools")),
        ):
            spec = build_prewarm_spec(profile_home=home, enabled_toolsets=["file"], provider="openrouter", model="stub-model")
            ensure_prewarmed(spec)
            assert wait_for_idle_prewarm(timeout=30.0)
            assert pool_stats(home)["ready"] == 2
            # No phantom session rows published into SQLite before lease.
            rows = db.sessions.list_sessions(SessionQuery(include_hidden=True, include_archived=True))
            assert list(rows) == []
            slot = acquire_prewarmed_slot(spec)
            assert slot is not None
            assert not hasattr(slot, "agent_cfg")
            assert not hasattr(slot, "tools")
            assert _scrub_nonsecret_cfg({"a": 1, "api_key": "secret", "nested": {"token": "t"}}) == {"a": 1, "nested": {}}
    finally:
        db.close()


def test_context_file_cache_invalidates_on_mtime_and_max_chars_change(tmp_path):
    home = tmp_path / "prof_ctx"
    work = tmp_path / "repo"
    home.mkdir(parents=True, exist_ok=True)
    work.mkdir(parents=True, exist_ok=True)
    agents_md = work / "AGENTS.md"
    agents_md.write_text("# Rule v1\n" + ("alpha " * 80) + "\n", encoding="utf-8")

    first = get_cached_context_files_prompt(cwd=str(work), skip_soul=True, profile_home=home)
    assert "alpha" in first
    second = get_cached_context_files_prompt(cwd=str(work), skip_soul=True, profile_home=home)
    assert second == first

    previous_mtime = agents_md.stat().st_mtime_ns
    agents_md.write_text("# Rule v2\nDo beta carefully now.\n", encoding="utf-8")
    os.utime(agents_md, ns=(previous_mtime + 1_000_000_000, previous_mtime + 1_000_000_000))
    third = get_cached_context_files_prompt(cwd=str(work), skip_soul=True, profile_home=home)
    assert "Do beta carefully now." in third

    # Changing context_file_max_chars in config invalidates the cache without changing repo file mtimes.
    agents_md.write_text("# Header\n" + ("Z" * 400) + "\n", encoding="utf-8")
    untruncated = get_cached_context_files_prompt(cwd=str(work), skip_soul=True, profile_home=home)
    assert "Z" * 100 in untruncated
    with patch("agent.prompt_builder._get_context_file_max_chars", return_value=40):
        truncated = get_cached_context_files_prompt(cwd=str(work), skip_soul=True, profile_home=home)
    assert len(truncated) < len(untruncated)


def test_prewarm_respects_verdict_deadline_expiry(tmp_path):
    home = tmp_path / "prof_expiry"
    home.mkdir(parents=True, exist_ok=True)
    with patch.object(subagent_config, "_load_config", return_value={"prewarm": True, "prewarm_count": 2}):
        spec = build_prewarm_spec(profile_home=home, enabled_toolsets=["file"], provider="openrouter", model="m1")
        ensure_prewarmed(spec)
        assert wait_for_idle_prewarm(timeout=30.0)
        slot = acquire_prewarmed_slot(spec)
        assert slot is not None

        # Force verdict_deadline into the past on remaining pooled slot -> acquire rejects expired slot.
        from agent.subagents import prewarm as pw
        with pw._POOL_LOCK:
            for bucket in pw._POOLS.values():
                for item in bucket:
                    item.verdict_deadline = time.monotonic() - 10.0
        assert acquire_prewarmed_slot(spec) is None


def test_prewarm_deferred_refill_preserves_contextvars(tmp_path, monkeypatch):
    from hermes_constants import get_hermes_home_override, reset_hermes_home_override, set_hermes_home_override

    home = tmp_path / "prof_ctxvar"
    home.mkdir(parents=True, exist_ok=True)
    observed_homes: list[str | None] = []

    with patch.object(subagent_config, "_load_config", return_value={"prewarm": True, "prewarm_count": 2}):
        spec = build_prewarm_spec(profile_home=home, enabled_toolsets=["file"], provider="openrouter", model="m1")
        ensure_prewarmed(spec)
        assert wait_for_idle_prewarm(timeout=30.0)

        from agent.subagents import prewarm as pw
        orig_run = pw._run_fill_task

        def spy_run(s, k, ep):
            observed_homes.append(get_hermes_home_override())
            return orig_run(s, k, ep)

        token = set_hermes_home_override(str(home))
        try:
            with patch.object(pw, "_run_fill_task", side_effect=spy_run):
                slot = acquire_prewarmed_slot(spec)
                assert slot is not None
                # Wait >50ms without calling wait_for_idle_prewarm flush first so Timer fires naturally.
                deadline = time.monotonic() + 2.0
                while not observed_homes and time.monotonic() < deadline:
                    time.sleep(0.02)
                assert wait_for_idle_prewarm(timeout=30.0)
        finally:
            reset_hermes_home_override(token)

        assert observed_homes and all(v == str(home) for v in observed_homes)


def test_delegate_task_opt_in_timing_and_prewarm_hit_e2e(tmp_path, monkeypatch, caplog):
    home = tmp_path / "e2e_home"
    work = tmp_path / "e2e_work"
    home.mkdir(parents=True, exist_ok=True)
    work.mkdir(parents=True, exist_ok=True)
    (work / "AGENTS.md").write_text("# Conventions\nBe concise.\n", encoding="utf-8")
    (home / "config.yaml").write_text("model:\n  default: stub-model\n  provider: openrouter\n", encoding="utf-8")

    monkeypatch.setenv("HERMES_HOME", str(home))
    monkeypatch.chdir(work)
    db = open_persistence(profile_scope(), eager=True)
    try:
        from run_agent import AIAgent
        from agent.subagents.spawn import delegate_task

        with (
            patch("agent.process_bootstrap.OpenAI", _StubOpenAI),
            patch.object(subagent_config, "_load_config", return_value={
                "prewarm": True, "prewarm_count": 2, "max_iterations": 3, "max_spawn_depth": 2,
            }),
        ):
            parent = AIAgent(
                api_key="stub-key",
                base_url="https://openrouter.ai/api/v1",
                provider="openrouter",
                model="stub-model",
                quiet_mode=True,
                skip_context_files=True,
                skip_memory=True,
                session_db=db,
                persistence=db,
                enabled_toolsets=["terminal", "file", "delegation"],
            )
            db.sessions.create(NewSession(session_id=parent.session_id, source="cli", model=parent.model))

            # Parent init triggered background prewarm of 2 slots.
            assert wait_for_idle_prewarm(timeout=30.0)
            assert pool_stats(home)["ready"] == 2

            # Opt-in timing OFF by default -> no phase_timings field leaked.
            raw_default = delegate_task(goal="Default check", background=False, parent_agent=parent)
            res_default = json.loads(raw_default)
            assert "phase_timings" not in res_default["results"][0]

            # Flush async refill back to 2, enable opt-in timing, verify prewarm_hit + phase timings + debug log.
            assert wait_for_idle_prewarm(timeout=30.0)
            assert pool_stats(home)["ready"] == 2
            parent._subagent_timing_enabled = True
            with caplog.at_level(logging.DEBUG, logger="agent.subagents.spawn"):
                raw_timed = delegate_task(goal="Timed check", background=False, parent_agent=parent)
            res_timed = json.loads(raw_timed)
            entry = res_timed["results"][0]
            assert entry["status"] == "completed"
            assert entry["summary"] == "stub reply"
            pt = entry["phase_timings"]
            assert pt["prewarm_hit"] is True
            for k in (
                "route_resolution_ms",
                "prompt_setup_ms",
                "schema_tool_resolution_ms",
                "agent_construction_ms",
                "transcript_reservation_ms",
                "time_to_first_request_ms",
            ):
                assert isinstance(pt[k], (int, float))
                assert pt[k] >= 0.0
            assert any("phase_timings" in rec.message for rec in caplog.records)
            parent.close()
    finally:
        db.close()


def test_warm_child_keeps_custom_authorization_header_and_device_surface(tmp_path, monkeypatch):
    home = tmp_path / "auth_home"
    home.mkdir(parents=True, exist_ok=True)
    (home / "config.yaml").write_text(
        "model:\n  default: stub-model\n  provider: openrouter\n"
        "custom_providers:\n  - name: private-gw\n    base_url: https://custom.invalid/v1\n"
        "    api_key: cp-key\n    extra_headers:\n      Authorization: Bearer custom-secret-token\n",
        encoding="utf-8",
    )
    monkeypatch.setenv("HERMES_HOME", str(home))
    seen_client_headers: list[dict] = []

    class _HeaderCaptureOpenAI(_StubOpenAI):
        def __init__(self, **kwargs):
            seen_client_headers.append(dict(kwargs.get("default_headers") or {}))
            super().__init__(**kwargs)

    db = open_persistence(profile_scope(), eager=True)
    try:
        from run_agent import AIAgent
        from agent.subagents.spawn import delegate_task

        with (
            patch("agent.process_bootstrap.OpenAI", _HeaderCaptureOpenAI),
            patch.object(subagent_config, "_load_config", return_value={
                "prewarm": True, "prewarm_count": 2, "max_iterations": 2, "max_spawn_depth": 2,
            }),
        ):
            parent = AIAgent(
                api_key="stub-key",
                base_url="https://custom.invalid/v1",
                provider="custom",
                model="stub-model",
                quiet_mode=True,
                skip_context_files=True,
                skip_memory=True,
                session_db=db,
                persistence=db,
                enabled_toolsets=["file", "delegation"],
            )
            db.sessions.create(NewSession(session_id=parent.session_id, source="cli", model=parent.model))
            assert wait_for_idle_prewarm(timeout=30.0)
            seen_client_headers.clear()

            # Child builds its own tool surface (agent_tool_surface invoked per child) and keeps custom Authorization.
            with patch("tools.toolsets.agent_tool_surface", side_effect=lambda ag, defs: list(defs)) as surf_spy:
                parent._subagent_timing_enabled = True
                res = json.loads(delegate_task(goal="Check headers", background=False, parent_agent=parent))
            assert res["results"][0]["phase_timings"]["prewarm_hit"] is True
            assert surf_spy.call_count == 1
            assert any(h.get("Authorization") == "Bearer custom-secret-token" for h in seen_client_headers)
            parent.close()
    finally:
        db.close()
