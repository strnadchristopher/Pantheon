"""Behavioral and regression tests for subagent spawn, parallel delegation, and SQLite commit optimizations."""

from __future__ import annotations

import json
import threading
from types import SimpleNamespace
from unittest.mock import patch

import pytest

from agent.subagents import resumable
from agent.tool_dispatch_helpers import _plan_tool_batch_segments
from agent.tool_executor import execute_tool_calls_concurrent
from persistence.conversation.sessions import NewSession
from persistence.core.identity import SessionId
from persistence_assembly import open_persistence, profile_scope


def _tc(name: str, args: dict, call_id: str):
    return SimpleNamespace(
        id=call_id,
        type="function",
        function=SimpleNamespace(name=name, arguments=json.dumps(args)),
    )


class TestParallelDelegateTaskBatching:
    def test_multiple_spawn_delegate_tasks_plan_as_single_parallel_segment(self):
        calls = [
            _tc("delegate_task", {"goal": "inspect auth"}, "d1"),
            _tc("delegate_task", {"goal": "inspect billing"}, "d2"),
            _tc("delegate_task", {"goal": "inspect search"}, "d3"),
        ]
        segments = _plan_tool_batch_segments(calls)
        assert [kind for kind, _ in segments] == ["parallel"]
        assert [c.id for c in segments[0][1]] == ["d1", "d2", "d3"]

    def test_control_actions_remain_sequential_barriers(self):
        calls = [
            _tc("delegate_task", {"goal": "task A"}, "d1"),
            _tc("delegate_task", {"goal": "task B"}, "d2"),
            _tc("delegate_task", {"action": "status", "subagent_id": "sa-1"}, "d3"),
            _tc("delegate_task", {"action": "stop", "subagent_id": "sa-1"}, "d4"),
        ]
        segments = _plan_tool_batch_segments(calls)
        assert [kind for kind, _ in segments] == ["parallel", "sequential"]
        assert [c.id for c in segments[0][1]] == ["d1", "d2"]
        assert [c.id for c in segments[1][1]] == ["d3", "d4"]

    def test_delegate_task_respects_writer_ordering_boundary(self, tmp_path):
        target = str(tmp_path / "app.py")
        calls = [
            _tc("write_file", {"path": target, "content": "x = 1\n"}, "w1"),
            _tc("delegate_task", {"goal": "test app.py"}, "d1"),
            _tc("delegate_task", {"goal": "lint app.py"}, "d2"),
        ]
        segments = _plan_tool_batch_segments(calls, execution_cwd=tmp_path)
        assert [kind for kind, _ in segments] == ["sequential", "parallel"]
        assert [c.id for c in segments[0][1]] == ["w1"]
        assert [c.id for c in segments[1][1]] == ["d1", "d2"]

    def test_concurrent_delegate_tasks_overlap_in_wall_clock_time(self):
        barrier = threading.Barrier(3, timeout=2.0)
        seen: list[str] = []
        seen_lock = threading.Lock()

        def fake_dispatch(agent, tool_name, function_args, **kwargs):
            assert tool_name == "delegate_task"
            # All 3 calls MUST be active concurrently to pass the barrier.
            barrier.wait()
            with seen_lock:
                seen.append(function_args["goal"])
            return json.dumps({"status": "completed", "summary": function_args["goal"]})

        calls = [
            _tc("delegate_task", {"goal": "g1"}, "c1"),
            _tc("delegate_task", {"goal": "g2"}, "c2"),
            _tc("delegate_task", {"goal": "g3"}, "c3"),
        ]
        assistant_msg = SimpleNamespace(tool_calls=calls)
        messages = [{"role": "assistant", "content": None, "tool_calls": []}]

        agent = SimpleNamespace(
            quiet_mode=True,
            _current_tool=None,
            _touch_activity=lambda *a, **kw: None,
            _active_turn_id="turn-1",
            session_id="parent-1",
            _session_db=None,
            _persist_disabled=True,
            _iteration_budget=None,
            _interrupt_requested=False,
            _is_interrupted=lambda: False,
            _tool_progress_callback=None,
            tool_progress_callback=None,
            _tool_result_budget_config=None,
            _handle_tool_call=lambda *a, **kw: None,
        )

        # Verify timeout exemption and real concurrent barrier passage via execute_tool_calls_concurrent.
        observed_timeout = []

        class _CaptureBatch:
            def __init__(self, a, m, tid, parsed, timeout_s):
                observed_timeout.append(timeout_s)
                self.parsed_calls = parsed

            def run(self):
                threads = []
                results = [None] * len(self.parsed_calls)

                def _worker(idx, pc):
                    results[idx] = fake_dispatch(agent, pc.name, pc.args)

                for i, pc in enumerate(self.parsed_calls):
                    t = threading.Thread(target=_worker, args=(i, pc))
                    threads.append(t)
                    t.start()
                for t in threads:
                    t.join(timeout=3.0)
                assert all(r is not None for r in results)

        with (
            patch("agent.tool_executor._ConcurrentBatch", _CaptureBatch),
            patch("agent.tool_executor._start_quiet_tool_spinner", return_value=None),
            patch("agent.tool_executor.ConcurrentBatchLanding.finish", return_value=True),
            patch("agent.tool_executor._finalize_tool_batch", return_value=None),
        ):
            execute_tool_calls_concurrent(agent, assistant_msg, messages, "task-1")

        assert observed_timeout == [None]
        assert sorted(seen) == ["g1", "g2", "g3"]


class TestSingleTransactionPersistence:
    def test_update_token_counts_and_system_prompt_pin_are_single_commits(self, tmp_path):
        from persistence.sqlite._holder import StoreHolder
        from persistence.sqlite.conversation._store.usage import update_token_counts

        home = tmp_path / "hermes_home"
        home.mkdir()
        with open_persistence(profile_scope(home=home), eager=True) as store:
            sid = SessionId("sess-single-txn")
            store.sessions.create(NewSession(session_id=sid, source="cli", model="m1"))

            orig_write = StoreHolder._execute_write
            write_calls = []

            def counting_write(holder_self, fn, *args, **kwargs):
                write_calls.append(fn)
                return orig_write(holder_self, fn, *args, **kwargs)

            holder = store.usage._store.holder()
            with patch.object(StoreHolder, "_execute_write", counting_write):
                update_token_counts(
                    holder,
                    sid,
                    input_tokens=100,
                    output_tokens=20,
                    cache_read_tokens=50,
                    cache_write_tokens=10,
                    reasoning_tokens=5,
                    model="m1",
                )
            assert len(write_calls) == 1

            write_calls.clear()
            pin = {"schema_version": 1, "tool_names": ["read_file"]}
            with patch.object(StoreHolder, "_execute_write", counting_write):
                store.sessions.update_system_prompt(sid, "You are helpful.", tool_pin=pin)
            assert len(write_calls) == 1

            row = store.sessions.get(sid)
            assert row is not None
            assert row.system_prompt == "You are helpful."
            assert row.tool_pin == pin


class TestResumableFastPaths:
    def test_non_git_workspace_skips_git_subprocess(self, tmp_path):
        work = tmp_path / "plain_dir"
        work.mkdir()
        # Ensure tmp_path itself is outside any git repo (otherwise skip assertion).
        if resumable._has_git_marker(str(work)):
            pytest.skip("tmp_path sits inside a git repository")
        with patch.object(resumable, "run_git", side_effect=AssertionError("must not spawn git")) as mock_git:
            assert resumable._worktrees_of(str(work)) == []
            assert resumable._toplevel(str(work)) is None
            mock_git.assert_not_called()

    def test_record_start_reuses_open_persistence_and_skips_duplicate_worktree_probe(self, tmp_path):
        home = tmp_path / "hermes_home"
        work = tmp_path / "work"
        home.mkdir()
        work.mkdir()
        with open_persistence(profile_scope(home=home), eager=True) as store:
            parent = SimpleNamespace(session_id="parent-1", _session_db=store)
            child = SimpleNamespace(
                session_id="child-sess-1",
                model="stub-model",
                _parent_session_id="parent-1",
                _delegation_id="deleg-1",
                _delegate_resume={
                    "goal": "do work",
                    "context": "",
                    "toolsets": ["file"],
                    "endpoint": ("openrouter", "hash"),
                    "route": SimpleNamespace(request=None),
                },
            )
            run = SimpleNamespace(
                child=child,
                parent_agent=parent,
                subagent_id="sa-fast-1",
                child_task_id="task-fast-1",
                worktree_info=None,
            )
            wt_calls = []

            def fake_worktrees(cwd):
                wt_calls.append(cwd)
                return []

            with (
                patch.object(resumable, "_child_cwd", return_value=str(work)),
                patch.object(resumable, "_worktrees_of", side_effect=fake_worktrees),
                patch("persistence_assembly.open_persistence", side_effect=AssertionError("should reuse open Persistence")),
            ):
                resumable.record_start(run)
                resumable.record_stop(run, {"status": "completed", "exit_reason": "completed"})

            # _worktrees_of called once for start_cwd, never duplicated when cwd == start_cwd.
            assert len(wt_calls) == 1
            saved = store.coordination.get_subagent(subagent_id="sa-fast-1")
            assert saved is not None
            assert saved.state.value == "completed"


class TestFastConfigCopy:
    def test_copy_config_tree_isolates_nested_structures_and_preserves_subclasses(self):
        from hermes_cli.config_backend import copy_config_tree
        from hermes_cli.config_read_errors import FailedConfigRead

        src = {"model": {"default": "m1", "tags": ["a", {"b": 2}]}, "flag": True, "n": None}
        cloned = copy_config_tree(src)
        assert cloned == src
        assert cloned is not src
        assert cloned["model"] is not src["model"]
        assert cloned["model"]["tags"] is not src["model"]["tags"]
        cloned["model"]["tags"][1]["b"] = 99
        assert src["model"]["tags"][1]["b"] == 2

        err = ValueError("broken yaml")
        failed = FailedConfigRead({"nested": [1, 2]}, error=err)
        cloned_failed = copy_config_tree(failed)
        assert isinstance(cloned_failed, FailedConfigRead)
        assert cloned_failed.read_error is err or str(cloned_failed.read_error) == "broken yaml"
        cloned_failed["nested"].append(3)
        assert failed["nested"] == [1, 2]
