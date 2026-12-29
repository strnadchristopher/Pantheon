#!/usr/bin/env python3
"""
Monitor a running video-production kanban. Polls `pantheon kanban list` and
`show` for a tenant and surfaces issues (stuck tasks, missing heartbeats,
overlong runs, repeated failures).

Usage:
    monitor.py --tenant <project-slug> [--interval 30]

Outputs a periodic snapshot to stdout. Sends alerts via stderr when issues
are detected. Designed to run alongside the kanban — kill with Ctrl-C when
you're satisfied (or scripted to stop on completion).

This is best-effort observability. It does not auto-restart tasks; intervention
decisions should remain human/AI-overseen.
"""
from __future__ import annotations

import argparse
import json
import shutil
import subprocess
import sys
import time
from collections import defaultdict
from datetime import datetime

# Workers heartbeat at most once a minute, so two minutes of silence is a missed beat.
HEARTBEAT_LIMIT_S = 120
FAILED_OUTCOMES = {"crashed", "gave_up", "reclaimed", "spawn_failed", "stale", "timed_out"}


def cli_name() -> str | None:
    """The installed command: ``pantheon``, or its ``hermes`` alias on an older install."""
    return next((name for name in ("pantheon", "hermes") if shutil.which(name)), None)


def kanban_list(tenant: str) -> list[dict]:
    """Returns parsed task rows. Falls back to plain stdout parsing if JSON
    output isn't supported by the installed hermes CLI."""
    try:
        out = subprocess.run(
            [cli_name() or "pantheon", "kanban", "list", "--tenant", tenant, "--json"],
            stdin=subprocess.DEVNULL, capture_output=True, text=True, encoding='utf-8', errors='replace', check=False,
        )
        if out.returncode == 0 and out.stdout.strip().startswith("["):
            return json.loads(out.stdout)
    except (FileNotFoundError, json.JSONDecodeError):
        pass
    # Fallback: textual parse of `pantheon kanban list`
    out = subprocess.run(
        [cli_name() or "pantheon", "kanban", "list", "--tenant", tenant],
        stdin=subprocess.DEVNULL, capture_output=True, text=True, encoding='utf-8', errors='replace', check=False,
    )
    rows = []
    for line in out.stdout.splitlines():
        line = line.strip()
        if not line or line.startswith("#") or "STATUS" in line.upper():
            continue
        parts = line.split()
        if len(parts) >= 4 and parts[0].startswith("t_"):
            rows.append({
                "id": parts[0],
                "status": parts[1] if len(parts) > 1 else "?",
                "assignee": parts[2] if len(parts) > 2 else "?",
                "title": " ".join(parts[3:]) if len(parts) > 3 else "",
            })
    return rows


def kanban_show(task_id: str) -> dict | None:
    out = subprocess.run(
        [cli_name() or "pantheon", "kanban", "show", task_id, "--json"],
        stdin=subprocess.DEVNULL, capture_output=True, text=True, encoding='utf-8', errors='replace', check=False,
    )
    if out.returncode != 0:
        return None
    try:
        return json.loads(out.stdout)
    except json.JSONDecodeError:
        return None


def detect_issues(tasks: list[dict]) -> list[str]:
    """Return a list of issue strings, one per concern.

    `kanban list` has no heartbeat or retry data, so each task that has started
    is looked up with `kanban show`. All timestamps are epoch seconds."""
    now = time.time()
    issues: list[str] = []
    for t in tasks:
        status = str(t.get("status", "")).lower()
        if status in ("done", "archived") or not (status == "running" or t.get("started_at")):
            continue
        detail = kanban_show(t["id"])
        if not detail:
            continue
        who = f"{t['id']} ({t.get('assignee') or '?'})"
        runs = detail.get("runs") or []

        # `started_at` on the task is its first ever start; the cap applies to the current run
        run = next((r for r in reversed(runs) if not r.get("ended_at")), None)
        if status == "running" and run:
            started = run["started_at"]
            beats = [e["created_at"] for e in detail.get("events") or []
                     if e.get("kind") == "heartbeat" and e.get("run_id") == run["id"]]
            silent = now - max(beats, default=started)
            if silent > HEARTBEAT_LIMIT_S:
                issues.append(f"STUCK: {who} — no heartbeat in {silent:.0f}s")
            max_rt = (detail.get("task") or {}).get("max_runtime_seconds")
            if max_rt and now - started > max_rt:
                issues.append(f"OVERTIME: {who} — running {now - started:.0f}s, cap was {max_rt}s")

        failed = sum(r.get("outcome") in FAILED_OUTCOMES for r in runs)
        if failed >= 2:
            issues.append(f"FLAPPING: {who} — {failed} failed runs — fix root cause before next run")

    return issues


def snapshot(tenant: str) -> tuple[list[dict], list[str]]:
    tasks = kanban_list(tenant)
    issues = detect_issues(tasks)
    return tasks, issues


def print_snapshot(tasks: list[dict], issues: list[str]):
    counts = defaultdict(int)
    for t in tasks:
        counts[str(t.get("status", "?")).lower()] += 1

    print(f"\n[{datetime.now().strftime('%H:%M:%S')}] "
          f"Total: {len(tasks)} | "
          + " | ".join(f"{k}: {v}" for k, v in sorted(counts.items())))

    for t in tasks:
        bar = "✓" if str(t.get("status", "")).lower() == "done" else \
              "▶" if str(t.get("status", "")).lower() == "running" else \
              "·" if str(t.get("status", "")).lower() == "ready" else \
              "✗" if str(t.get("status", "")).lower() == "failed" else "?"
        print(f"  {bar} {t.get('id', '?'):14} {t.get('assignee', '?'):20}  "
              f"{t.get('title', '')[:60]}")

    if issues:
        print("\n  ⚠  ISSUES:", file=sys.stderr)
        for i in issues:
            print(f"     {i}", file=sys.stderr)


def main():
    ap = argparse.ArgumentParser(description=__doc__,
                                  formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--tenant", required=True,
                    help="Project tenant slug to monitor")
    ap.add_argument("--interval", type=int, default=30,
                    help="Poll interval in seconds (default: 30)")
    ap.add_argument("--once", action="store_true",
                    help="Print one snapshot and exit (no polling loop)")
    args = ap.parse_args()

    if cli_name() is None:
        print("ERROR: 'pantheon' CLI not found in PATH", file=sys.stderr)
        sys.exit(1)

    if args.once:
        tasks, issues = snapshot(args.tenant)
        print_snapshot(tasks, issues)
        sys.exit(0 if not issues else 2)

    print(f"Monitoring tenant '{args.tenant}' every {args.interval}s. "
          "Ctrl-C to exit.")
    try:
        while True:
            tasks, issues = snapshot(args.tenant)
            print_snapshot(tasks, issues)
            time.sleep(args.interval)
    except KeyboardInterrupt:
        print("\nStopped.")


if __name__ == "__main__":
    main()
