#!/usr/bin/env python3
"""Benchmark subagent spawn latency (cold vs warm pool) using a stubbed OpenAI provider.

Measures per-phase medians (route resolution, prompt setup, schema/tool resolution,
AIAgent construction, transcript reservation) and end-to-end ``delegate_task``-to-first-request
latency with zero network calls in an isolated temporary ``HERMES_HOME``.
"""

from __future__ import annotations

import argparse
import json
import logging
import os
import statistics
import sys
import tempfile
import time
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

logger = logging.getLogger(__name__)

_REPO_ROOT = Path(__file__).resolve().parent.parent
if str(_REPO_ROOT) not in sys.path:
    sys.path.insert(0, str(_REPO_ROOT))


class _StubCompletions:
    def create(self, **kwargs):
        if kwargs.get("stream"):
            delta = SimpleNamespace(content="ok", tool_calls=None, reasoning_content=None, reasoning=None)
            choice = SimpleNamespace(index=0, delta=delta, finish_reason="stop")
            usage = SimpleNamespace(prompt_tokens=12, completion_tokens=2)
            return iter([
                SimpleNamespace(choices=[choice], model=kwargs.get("model", "stub-model"), usage=None),
                SimpleNamespace(choices=[], model=kwargs.get("model", "stub-model"), usage=usage),
            ])
        msg = SimpleNamespace(content="ok", tool_calls=None, reasoning_content=None)
        choice = SimpleNamespace(index=0, message=msg, finish_reason="stop")
        usage = SimpleNamespace(prompt_tokens=12, completion_tokens=2)
        return SimpleNamespace(choices=[choice], model=kwargs.get("model", "stub-model"), usage=usage)


class _StubChat:
    def __init__(self):
        self.completions = _StubCompletions()


class _StubOpenAI:
    def __init__(self, **kwargs):
        self.base_url = kwargs.get("base_url") or "https://stub.invalid/v1"
        self.api_key = kwargs.get("api_key") or "stub-key"
        self._http_client = kwargs.get("http_client")
        self.chat = _StubChat()

    def is_closed(self):
        return False

    def close(self):
        if self._http_client is not None:
            try:
                self._http_client.close()
            except (OSError, RuntimeError):
                logger.debug("Benchmark HTTP client close failed", exc_info=True)


_PHASES = (
    "route_resolution_ms",
    "prompt_setup_ms",
    "schema_tool_resolution_ms",
    "agent_construction_ms",
    "transcript_reservation_ms",
    "time_to_first_request_ms",
)


def run_benchmark(*, runs: int, prewarm: bool, pause_between_s: float) -> dict:
    with tempfile.TemporaryDirectory(prefix="hermes-subagent-bench-") as tmpdir:
        tmp = Path(tmpdir)
        home_dir = tmp / "hermes_home"
        work_dir = tmp / "workspace"
        home_dir.mkdir(parents=True, exist_ok=True)
        work_dir.mkdir(parents=True, exist_ok=True)
        (work_dir / "AGENTS.md").write_text("# Workspace Rules\nKeep edits minimal.\n", encoding="utf-8")
        (home_dir / "config.yaml").write_text(
            f"model:\n  default: stub-model\n  provider: openrouter\ndelegation:\n  prewarm: {'true' if prewarm else 'false'}\n  prewarm_count: 2\n  phase_timing: true\n",
            encoding="utf-8",
        )

        old_home = os.environ.get("HERMES_HOME")
        old_tmpdir = os.environ.get("TMPDIR")
        old_cwd = os.getcwd()
        os.environ["HERMES_HOME"] = str(home_dir)
        os.chdir(work_dir)
        try:
            from persistence.conversation.sessions import NewSession
            from persistence.core.identity import SessionId
            from persistence_assembly import open_persistence, profile_scope
            from run_agent import AIAgent
            from agent.subagents.spawn import delegate_task
            from agent.subagents import config as subagent_config

            db = open_persistence(profile_scope(), eager=True)
            with (
                patch("agent.process_bootstrap.OpenAI", _StubOpenAI),
                patch.object(subagent_config, "_load_config", return_value={
                    "prewarm": prewarm,
                    "prewarm_count": 2,
                    "phase_timing": True,
                    "max_iterations": 4,
                    "max_spawn_depth": 2,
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
                db.sessions.create(NewSession(session_id=SessionId(str(getattr(parent, "session_id", ""))), source="cli", model=getattr(parent, "model", "")))
                parent._subagent_timing_enabled = True

                # Wait briefly after parent init when prewarm=True so background slots finish filling.
                if prewarm:
                    try:
                        from agent.subagents.prewarm import wait_for_idle_prewarm
                        wait_for_idle_prewarm(timeout=5.0)
                    except ImportError:
                        time.sleep(0.1)

                samples: list[dict] = []
                wall_times_ms: list[float] = []
                for idx in range(runs):
                    t0 = time.perf_counter()
                    raw = delegate_task(
                        goal=f"Inspect task {idx}",
                        background=False,
                        parent_agent=parent,
                    )
                    wall_ms = (time.perf_counter() - t0) * 1000.0
                    wall_times_ms.append(wall_ms)
                    payload = json.loads(raw)
                    results = payload.get("results") or []
                    if not results or "phase_timings" not in results[0]:
                        raise RuntimeError(f"Unexpected delegate_task payload: {payload}")
                    samples.append(results[0]["phase_timings"])
                    if prewarm and pause_between_s > 0 and idx + 1 < runs:
                        # Give background refill a short realistic think gap between parent delegations.
                        try:
                            from agent.subagents.prewarm import wait_for_idle_prewarm
                            wait_for_idle_prewarm(timeout=pause_between_s)
                        except ImportError:
                            time.sleep(pause_between_s)

                parent.close()
                db.close()

            medians = {}
            for key in _PHASES:
                vals = [s[key] for s in samples if isinstance(s.get(key), (int, float))]
                medians[key] = round(statistics.median(vals), 3) if vals else None
            medians["delegate_wall_ms"] = round(statistics.median(wall_times_ms), 3)
            hits = sum(1 for s in samples if s.get("prewarm_hit") is True)
            return {
                "prewarm": prewarm,
                "runs": runs,
                "prewarm_hits": hits,
                "medians_ms": medians,
                "first_run": samples[0] if samples else None,
                "samples": samples,
            }
        finally:
            try:
                from agent.subagents.prewarm import shutdown_prewarm_pool
                shutdown_prewarm_pool()
            except (ImportError, RuntimeError):
                logger.debug("Benchmark prewarm cleanup failed", exc_info=True)
            os.chdir(old_cwd)
            tempfile.tempdir = None
            if old_tmpdir is None:
                os.environ.pop("TMPDIR", None)
            else:
                os.environ["TMPDIR"] = old_tmpdir
            if old_home is None:
                os.environ.pop("HERMES_HOME", None)
            else:
                os.environ["HERMES_HOME"] = old_home


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--runs", type=int, default=10, help="Number of sequential delegations per mode")
    parser.add_argument("--mode", choices=["cold", "warm", "both"], default="both")
    parser.add_argument("--pause-ms", type=float, default=500.0, help="Refill wait budget between warm spawns (ms)")
    parser.add_argument("--json", action="store_true", help="Emit JSON output")
    args = parser.parse_args()

    out = {}
    if args.mode in ("cold", "both"):
        out["before_cold"] = run_benchmark(runs=args.runs, prewarm=False, pause_between_s=0.0)
    if args.mode in ("warm", "both"):
        out["after_warm"] = run_benchmark(runs=args.runs, prewarm=True, pause_between_s=max(0.0, args.pause_ms / 1000.0))

    if args.json:
        # Omit per-sample dump unless verbose
        compact = {
            k: {sk: sv for sk, sv in v.items() if sk != "samples"}
            for k, v in out.items()
        }
        print(json.dumps(compact, indent=2))
    else:
        for label, report in out.items():
            print(f"=== {label} (runs={report['runs']}, hits={report['prewarm_hits']}) ===")
            for k, val in report["medians_ms"].items():
                print(f"  {k:28s}: {val} ms")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
