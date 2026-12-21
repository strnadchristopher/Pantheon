"""What a repair run is told: a dossier file with the evidence, and a fixed prompt that points at it.

Raw script output never enters the prompt (the assembled prompt is scanned for injection, and output
is untrusted); it goes into the dossier under the profile's ``cron/repairs/<routine id>/``, which the
agent reads first. The prompt carries only the routine's own definition and the rules.
"""

from __future__ import annotations

from pathlib import Path

from cron import routine_outcomes as outcomes, routine_store as store

_SOURCE_LIMIT = 40_000
_OUTPUT_LIMIT = 20_000
_KEEP = 10

RULES = """\
You are Pantheon's routine repair. One of Christopher's routines just stopped working. Find out why,
fix what you safely can, prove the fix, and report. Read the dossier first: {dossier}

Routine: "{title}" (internal id {routine_id}, internal name {name})

What you may do:
- Fix a bug in the routine's own script (back the file up first, next to it, with a .bak-repair suffix).
- Repair a moved path, clear a stale cache or lock file, restart a service the routine depends on.
- For a passing glitch (network blip, busy service), just run it again.

Never: delete data, sign in or change passwords, keys or tokens, buy anything, publish or send anything
outside this machine, or change other routines. If the fix needs any of that, ask Christopher instead.

After a fix, run the routine exactly as the scheduler does and check that it succeeds:
{command}

Some scripts use a non-zero exit to mean "nothing to do" or "condition found", not a fault. If that is
what happened, say so (outcome not_failure) and name those exit codes.

You have at most {max_turns} steps. End your reply with one JSON object in a ```json block:
{{"outcome": "fixed" | "needs_you" | "not_failure",
  "cause": "what was wrong, one plain sentence",
  "changed": "what you changed, one plain sentence (empty if nothing)",
  "verified": true or false (the routine ran clean after your change),
  "quiet_exit_codes": [exit codes that mean nothing to do] (not_failure only),
  "subject": "needs_you only: the action he must take, e.g. Log in to X again",
  "body": "needs_you only: what to do, one or two short sentences",
  "actions": [{{"label": "Open X", "url": "https://..."}}] (optional)}}

Subject and body are a phone notification for Christopher: plain words, sentence case, saying what to
do. Never include the routine's internal name or id, file names, exit codes, error text, or the words
failed, error or broken. Good: subject "Time for a new qBittorrent port", body "Get one from Windscribe."
"""


def _command(job: dict) -> str:
    if not job.get("script"):
        return "(an agent routine: re-run its prompt's work by hand and check the result)"
    try:
        from cron.scheduler_script import _resolve_script_path, _script_argv

        path, _ = _resolve_script_path(job["script"])
        argv, _, _ = _script_argv(path, job.get("interpreter")) if path else (None, None, None)
    except Exception:  # health: allow BLE001 -- the dossier still names the script
        argv = None
    workdir = job.get("workdir") or "(the scripts folder's parent)"
    return f"{' '.join(argv) if argv else job['script']}   (working directory: {workdir})"


def prompt(job: dict, dossier: Path, max_turns: int) -> str:
    from cron.routine_titles import title_for

    return RULES.format(dossier=dossier, title=title_for(job), routine_id=job["id"], name=job.get("name"),
                        command=_command(job), max_turns=max_turns)


def _read(path: Path | None, limit: int) -> str:
    if path is None:
        return "(none)"
    try:
        text = path.read_text(encoding="utf-8-sig", errors="replace")
    except OSError as exc:
        return f"(could not read {path}: {exc.strerror})"
    return text if len(text) <= limit else text[:limit] + f"\n… ({len(text) - limit} more characters in {path})"


def _outputs(home: Path, job_id: str) -> tuple[Path | None, Path | None]:
    """``(latest, latest good)`` saved run outputs."""
    folder = home / "cron" / "output" / job_id
    files = sorted(folder.glob("*.md"), reverse=True) if folder.is_dir() else []
    good = None
    for path in files:
        head = _read(path, 4000)
        if "script failed" not in head and "(FAILED)" not in head:
            good = path
            break
    return (files[0] if files else None), good


def _history(home: Path, job_id: str) -> str:
    lines = []
    try:
        from cron.executions import list_executions

        rows = list_executions(job_id=job_id, limit=_KEEP)
    except Exception:  # health: allow BLE001 -- history is context, not a requirement
        rows = []
    for row in rows:
        error = " ".join(str(row.get("error") or "").split())[:160]
        lines.append(f"- {row.get('finished_at') or row.get('claimed_at')}: {row.get('status')}{f' — {error}' if error else ''}")
    with store.ledger(home) as conn:
        for row in store.history(conn, job_id)[:_KEEP]:
            lines.append(f"- {row['at']}: {row['status']} — {(row['summary'] or '')[:160]}")
    return "\n".join(lines) or "(no earlier runs recorded)"


def dossier(home: Path, job: dict, kind: str, error: str) -> Path:
    from cron.jobs import _ensure_cron_dir, _secure_dir, _secure_file

    folder = home / "cron" / "repairs" / job["id"]
    _ensure_cron_dir(folder)
    _secure_dir(folder)
    latest, good = _outputs(home, job["id"])
    script = None
    if job.get("script"):
        from cron.scheduler_script import _resolve_script_path

        script, _ = _resolve_script_path(job["script"])
    fields = {key: job.get(key) for key in ("name", "title", "about", "schedule_display", "no_agent", "script",
                                            "interpreter", "workdir", "deliver", "model", "provider",
                                            "failure_streak", "last_run_at", "last_status")}
    body = "\n".join([
        f"# Repair dossier: {job.get('title') or job.get('name')}",
        "",
        f"Failure kind: {kind}",
        "",
        "## Definition",
        *(f"- {key}: {value}" for key, value in fields.items() if value not in (None, "")),
        "",
        "## Purpose (the routine's prompt)",
        job.get("prompt") or "(none: a script-only routine)",
        "",
        f"## The failing run{f' (full output: {latest})' if latest else ''}",
        "```", error[:_OUTPUT_LIMIT], "```",
        "",
        f"## Last good run{f' ({good})' if good else ''}",
        "```", _read(good, _OUTPUT_LIMIT) if good else "(no successful run on record)", "```",
        "",
        "## Recent history (newest first)",
        _history(home, job["id"]),
        "",
        f"## Script source{f' ({script})' if script else ''}",
        "```", _read(script, _SOURCE_LIMIT) if script else "(no script)", "```",
    ])
    path = folder / f"{outcomes.utc_now().replace(':', '-')}.md"
    path.write_text(body, encoding="utf-8")
    _secure_file(path)
    for old in sorted(folder.glob("*.md"), reverse=True)[_KEEP:]:
        old.unlink(missing_ok=True)
    return path
