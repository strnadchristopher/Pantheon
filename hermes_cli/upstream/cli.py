"""The `pantheon upstream` review commands and weekly briefing registration."""

from __future__ import annotations

import argparse
import json
import subprocess
from pathlib import Path
from typing import TYPE_CHECKING, Any

from hermes_cli._startup_fast import project_root_str
from hermes_cli.upstream.ledger import Group, State
from utils.files import atomic_write_text

if TYPE_CHECKING:
    from hermes_cli.upstream.intake import Intake

JOB_NAME = "Upstream briefing"
JOB_SCRIPT = "pantheon-upstream-briefing.py"
JOB_SCHEDULE = "0 9 * * 0"
JOB_ZONE = "America/Chicago"


def briefing(groups: list[Group]) -> str:
    if not groups:
        return ""
    counts = [sum(group.category == state for group in groups)
              for state in (State.RECOMMENDED, State.CONSIDER, State.CONFLICTS)]
    lines = [f"Upstream briefing · {len(groups)} new groups",
             f"{counts[0]} take now · {counts[1]} consider · {counts[2]} conflicts", ""]
    for group in groups:
        category = "take now" if group.category == State.RECOMMENDED else group.category
        conflict = " · cherry-pick conflict" if group.conflict else ""
        lines.append(f"- {group.id} [{category}{conflict}] {group.title} — {group.why}")
    return "\n".join(lines)


def register_weekly(intake: Intake) -> str:
    from agent.runtime_scope import bind_profile_scope
    from cron.jobs import create_job, list_jobs, update_job

    # Share the scan lock so two installers cannot create two weekly jobs.
    with bind_profile_scope(intake.directory.parent, hydrate_secrets=False), intake.locked():
        url, branch = intake.target()
        script = intake.directory.parent / "scripts" / JOB_SCRIPT
        script.parent.mkdir(parents=True, exist_ok=True)
        atomic_write_text(
            script,
            "import sys\n"
            f"sys.path.insert(0, {project_root_str()!r})\n"
            "from pathlib import Path\n"
            "from hermes_cli.upstream.cli import briefing\n"
            "from hermes_cli.upstream.intake import Intake\n"
            f"text = briefing(Intake(repo=Path({str(intake.checkout())!r}), url={url!r}, "
            f"branch={branch!r}).scan())\n"
            "if text:\n"
            "    print(text)\n",
            mode=0o600,
        )
        options: dict[str, Any] = dict(script=JOB_SCRIPT, no_agent=True, deliver="local", timezone=JOB_ZONE)
        existing = next((job for job in list_jobs(include_disabled=True)
                         if job.get("script") == JOB_SCRIPT), None)
        if existing:
            changes = {key: value for key, value in options.items() if existing.get(key) != value}
            if existing.get("name") != JOB_NAME:
                changes["name"] = JOB_NAME
            if existing["schedule"].get("expr") != JOB_SCHEDULE:
                changes["schedule"] = JOB_SCHEDULE
            job = update_job(existing["id"], changes) if changes else existing
            if job is None:
                raise ValueError("The upstream briefing job was removed during registration")
        else:
            job = create_job("", JOB_SCHEDULE, name=JOB_NAME, **options)
        return job["id"]


def command(args: argparse.Namespace) -> None:
    from hermes_cli.upstream.intake import Intake

    intake = Intake(repo=args.repo, url=args.url, branch=args.branch)
    try:
        if args.action == "scan":
            groups = intake.scan(use_llm=not args.no_llm)
            if args.json:
                print(json.dumps(intake.status(), ensure_ascii=True))
            elif groups:
                print(briefing(groups))
        elif args.action == "status":
            print(json.dumps(intake.status(), ensure_ascii=True, indent=2))
        elif args.action == "register-weekly":
            print(f"Registered {JOB_NAME} ({register_weekly(intake)})")
        else:
            snapshot = intake.decide(
                args.group, State({"take": "taken", "skip": "skipped", "adapt": "adapted"}[args.action]),
                getattr(args, "reason", ""), getattr(args, "commit", None),
            )
            print(next(group["reason"] for group in snapshot["groups"] if group["id"] == args.group))
    except (ValueError, OSError, TimeoutError, subprocess.TimeoutExpired) as exc:
        raise SystemExit(f"Upstream: {exc}") from exc


def register_parser(subparsers: argparse._SubParsersAction) -> None:
    parser = subparsers.add_parser("upstream", help="Review and selectively take upstream changes")
    parser.add_argument("--repo", type=Path, help="Pantheon checkout (or upstream.checkout in config.yaml)")
    parser.add_argument("--url", help="Upstream remote URL (or upstream.url in config.yaml)")
    parser.add_argument("--branch", help="Upstream branch (default main, or upstream.branch in config.yaml)")
    actions = parser.add_subparsers(dest="action", required=True)
    scan = actions.add_parser("scan", help="Fetch and produce a briefing for new groups")
    scan.add_argument("--no-llm", action="store_true", help="Use deterministic summaries")
    scan.add_argument("--json", action="store_true", help="Return the complete briefing as JSON")
    actions.add_parser("status", help="Read the saved briefing as JSON")
    actions.add_parser("register-weekly", help="Register the Sunday morning local briefing")
    actions.add_parser("take", help="Cherry-pick and test a group on a new review branch").add_argument("group")
    skip = actions.add_parser("skip", help="Record the decision to skip a group")
    skip.add_argument("group")
    skip.add_argument("--reason", required=True)
    adapt = actions.add_parser("adapt", help="Record a Pantheon commit that adapts a group")
    adapt.add_argument("group")
    adapt.add_argument("--commit", required=True)
    adapt.add_argument("--reason", required=True)
    parser.set_defaults(func=command)
