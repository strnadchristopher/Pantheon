"""What a forced backend update is about to cut off, and what became of it afterwards.

The update worker (``fork_runtime_update``) runs outside the gateway it replaces, so everything here
reads the stores read-only. ``running_threads`` is taken from the admissions ledger, which is also what
the gateway itself continues from (``gateway.session_restart_resume``): the record can never name a
thread the gateway does not know, and ``outcomes`` can prove each one continued once.

``holding`` names the threads whose current command would be damaged by a cut instead of paused: a
release, a migration or a system install. It judges the command that is running now, read from the
transcript, because a remote one (``ssh host '...'``) is not visible in this machine's process list.

``between_steps`` and ``pause`` are for an update nobody forced that has waited long enough on a busy
system (``scripts/fork-runtime/pantheon-switch-when-idle``): it may go in only at a moment when every
running turn is between two steps, so no command is cut and each turn continues on the new version.
"""
from __future__ import annotations

import ast
import contextlib
import json
import re
import sqlite3
import time
from pathlib import Path
from typing import Any
from urllib.parse import quote

from hermes_cli.sqlite_safe_read import connect_tracked

RESUME_PREFIX = "restart-resume:"
KEEP_RECORDS = 10
_DOING_CHARS = 200
_NESTED_DEPTH = 4
_CHILD_ACTIVE_S = 2 * 3600

# Matched against one command, from its executable on.
_PROTECTED = {
    "release": (
        r"gh release (?:create|upload|edit|delete)\b", r"(?:npm|pnpm|yarn|bun|cargo|poetry|uv) publish\b",
        r"twine upload\b", r"(?:docker|podman) push\b", r"fastlane\b", r"xcrun (?:altool|notarytool)\b",
        r"xcodebuild\b.* -exportArchive\b", r"git push\b.*(?:--tags|--follow-tags|refs/tags/|\sv\d+\.)",
        r"(?:\S*/)?(?:release|publish|deploy)[\w.-]*\.(?:sh|py|mjs|js)\b", r"(?:make|just|npm run|pnpm run) (?:release|publish|deploy)\b",
    ),
    "migration": (
        r"alembic (?:upgrade|downgrade)\b", r"\S*manage\.py migrate\b", r"(?:pnpm )?prisma (?:migrate|db push)\b",
        r"(?:rails|rake) db:migrate\b", r"pg_(?:restore|upgrade)\b", r"(?:\S*/)?migrat[\w.-]*\.(?:sh|py|sql)\b",
        r"(?:make|just|npm run|pnpm run) migrat\w*\b",
    ),
    "install": (
        r"(?:apt|apt-get|dnf|yum|zypper|brew|flatpak|snap)\b.* ?\b(?:install|upgrade|full-upgrade|dist-upgrade|remove|refresh|update)\b",
        r"(?:pacman|yay|paru) -[A-Za-z]*[SUR]", r"(?:dpkg|rpm) -[A-Za-z]*[iU]", r"pantheon update\b",
        r"adb\b.* install\b", r"(?:xcrun )?devicectl device install\b", r"ideviceinstaller\b", r"make install\b",
        r"(?:\S*/)?install[\w.-]*\.(?:sh|py|ps1)\b", r"(?:docker|podman)[ -]compose\b.* up\b", r"msiexec\b",
    ),
}
_PROTECTED = {kind: re.compile("(?:" + "|".join(patterns) + ")") for kind, patterns in _PROTECTED.items()}
_SHELLS = frozenset({"sh", "bash", "zsh", "dash", "fish", "ssh", "hostsh", "eval", "su"})
_RUNNERS = re.compile(r"^(?:(?:\S*/)?(?:bash|sh|zsh|python[\d.]*|node|npx) |(?:uv|poetry|pdm) run |pnpm (?:exec|dlx) )+")


def _commands(text: str, depth: int = 0):
    """Each command *text* runs, wrappers peeled, following strings handed to a shell or to ssh."""
    from cron.lifecycle_guard import _executed_command_index, _iter_command_segments

    for segment in _iter_command_segments(text):
        index = _executed_command_index(segment)
        if index is None:
            continue
        command = segment[index:]
        yield " ".join(command)
        if depth < _NESTED_DEPTH and Path(command[0]).name in _SHELLS:
            for argument in command[1:]:
                if " " in argument:
                    yield from _commands(argument, depth + 1)
            if Path(command[0]).name == "ssh" and len(command) > 2:
                yield from _commands(" ".join(command[2:]), depth + 1)


def _code_strings(code: str) -> list[str]:
    try:
        return [node.value for node in ast.walk(ast.parse(code))
                if isinstance(node, ast.Constant) and isinstance(node.value, str) and " " in node.value]
    except (SyntaxError, ValueError):
        return []


def protected_step(tool: str, arguments: str) -> tuple[str, str] | None:
    """``(kind, command)`` when this tool call must not be cut part-way, else None."""
    try:
        given = json.loads(arguments or "{}")
    except ValueError:
        return None
    if not isinstance(given, dict):
        return None
    name = tool.rsplit("__", 1)[-1]
    texts = [str(given.get("command") or "")] if name == "terminal" else (
        _code_strings(str(given.get("code") or "")) if name == "execute_code" else [])
    for text in texts:
        for command in _commands(text):
            bare = _RUNNERS.sub("", command)
            for kind, pattern in _PROTECTED.items():
                if pattern.match(command) or pattern.match(bare):
                    return kind, command[:_DOING_CHARS]
    return None


def _query(path: Path, sql: str, args: tuple = ()) -> list[sqlite3.Row]:
    if not path.is_file():
        return []
    with contextlib.closing(connect_tracked(f"file:{quote(str(path))}?mode=ro", tracking_path=path,
                                            uri=True, timeout=10)) as db:
        db.row_factory = sqlite3.Row
        return db.execute(sql, args).fetchall()


def _optional(path: Path, sql: str, args: tuple = ()) -> list[sqlite3.Row]:
    """A lookup that only adds a name: an older or absent table leaves the record without it."""
    try:
        return _query(path, sql, args)
    except sqlite3.Error:
        return []


def pending_calls(state: Path, session_id: str) -> list[tuple[str, str]]:
    """``(tool, arguments)`` for the calls at the end of the transcript that have no result yet."""
    answered = set()
    for row in _query(state, "SELECT role, tool_call_id, tool_calls FROM messages WHERE session_id = ? "
                             "AND role NOT IN ('session_meta', 'system') ORDER BY id DESC LIMIT 64", (session_id,)):
        if row["role"] == "tool":
            answered.add(row["tool_call_id"])
            continue
        try:
            calls = json.loads(row["tool_calls"] or "[]") if row["role"] == "assistant" else []
        except ValueError:
            calls = []
        found = []
        for call in calls if isinstance(calls, list) else []:
            function = call.get("function") or {}
            if str(call.get("id") or call.get("call_id") or "") not in answered:
                found.append((str(function.get("name") or call.get("name") or "unknown"),
                              str(function.get("arguments") or "")))
        return found
    return []


def _segment(state: Path, session_id: str) -> str:
    """The session the conversation writes to now: a compressed one continues in its newest child."""
    for _ in range(100):
        rows = _query(state, "SELECT c.id FROM sessions p JOIN sessions c ON c.parent_session_id = p.id "
                             "WHERE p.id = ? AND p.end_reason = 'compression' ORDER BY c.started_at DESC LIMIT 1",
                      (session_id,))
        if not rows:
            break
        session_id = rows[0]["id"]
    return session_id


def _child_step(state: Path, parent: str) -> tuple[str, str] | None:
    """The protected step a live subagent of *parent* is inside. Recent calls only: a child that died
    long ago leaves its last call unanswered for good."""
    for row in _optional(state, "SELECT id FROM sessions WHERE parent_session_id = ? AND ended_at IS NULL "
                                "AND COALESCE(last_activity_at, started_at) > ?",
                         (parent, time.time() - _CHILD_ACTIVE_S)):
        for call in pending_calls(state, row["id"]):
            if step := protected_step(*call):
                return step
    return None


def _doing(calls: list[tuple[str, str]]) -> str:
    return "; ".join(f"{name} {arguments}".strip() for name, arguments in calls)[:_DOING_CHARS]


def running_threads(home: Path) -> list[dict[str, Any]]:
    """Every turn running in *home* now: its admission, session, project, agent and current action."""
    state, projects = home / "state.db", home / "projects.db"
    threads = []
    for row in _query(state, "SELECT admission_id, request_id, principal_id, target_session_id AS sid "
                             "FROM session_admissions WHERE status = 'started' ORDER BY seq"):
        sid = row["sid"]
        title = _optional(state, "SELECT title FROM sessions WHERE id = ?", (sid,))
        card = _optional(projects, "SELECT p.name AS project, c.title FROM project_cards c "
                                   "JOIN projects p ON p.id = c.project_id WHERE c.session_id = ?", (sid,))
        agent = _optional(projects, "SELECT name FROM thread_agents WHERE session_id = ?", (sid,))
        segment = _segment(state, sid)
        calls = pending_calls(state, segment)
        held = next((step for call in calls if (step := protected_step(*call))), None) or _child_step(state, segment)
        threads.append({
            "admission_id": row["admission_id"], "session_id": sid, "home": str(home),
            "project": card[0]["project"] if card else None, "agent": agent[0]["name"] if agent else None,
            "title": (card[0]["title"] if card else None) or (title[0]["title"] if title else None),
            "doing": _doing(calls), "protected": {"kind": held[0], "command": held[1]} if held else None,
        })
    return threads


def label(thread: dict[str, Any]) -> str:
    title = thread.get("title") or "Untitled chat"
    return f"{thread['agent']}: {title}" if thread.get("agent") else title


def holding(threads: list[dict[str, Any]]) -> list[str]:
    """One line per thread that must not be cut now, naming it and the step that holds it."""
    article = {"release": "a release", "migration": "a migration", "install": "an install"}
    return [f"{label(t)} is partway through {article[t['protected']['kind']]} ({t['protected']['command']})"
            for t in threads if t["protected"]]


def between_steps(homes: list[Path]) -> bool:
    """Whether every running turn could stop right now with no command part-way, and would be continued."""
    from gateway.session_restart_resume import _continues

    for home in homes:
        if any(thread["doing"] or thread["protected"] for thread in running_threads(home)):
            return False
        for row in _query(home / "state.db", "SELECT request_id, principal_id, payload_json FROM "
                                             "session_admissions WHERE status = 'started'"):
            if not _continues({**dict(row), "payload": json.loads(row["payload_json"] or "{}")}, True):
                return False
    return True


def pause(run_id: str, seconds: float) -> None:
    """Stop every turn now, marked so that the version started next continues each one."""
    from gateway import force_update
    from gateway.control_socket import pause_gateway_for_update
    from hermes_constants import get_default_hermes_root

    home = get_default_hermes_root()
    force_update.begin(run_id, seconds, home=home)
    pause_gateway_for_update(home, timeout=10, force=True)


def save(root: Path, run_id: str, record: dict[str, Any]) -> Path:
    from hermes_cli.fork_runtime_release import _atomic_json

    directory = root / "force-updates"
    directory.mkdir(mode=0o700, exist_ok=True)
    path = directory / f"{run_id}.json"
    _atomic_json(path, record)
    for old in sorted(directory.glob("*.json"))[:-KEEP_RECORDS]:
        with contextlib.suppress(OSError):
            old.unlink()
    return path


def collect(homes: list[Path], *, previous: str | None, target: str, work: list[dict[str, Any]]) -> dict[str, Any]:
    """The whole record: versions, running threads, and the work that is not a thread."""
    return {
        "recorded_at": time.time(), "previous": previous, "target": target,
        "threads": [thread for home in homes for thread in running_threads(home)],
        "other_work": [unit for unit in work if unit.get("kind") not in ("chat", "managed", "session")],
    }


def outcomes(threads: list[dict[str, Any]]) -> list[dict[str, Any]]:
    """What became of each recorded thread. ``state`` is ``continued``, ``finished`` (it completed before
    the stop reached it), ``pending`` (nothing decided yet) or ``not_continued`` with the ledger's word."""
    results = []
    for thread in threads:
        state, admission, continuations = Path(thread["home"]) / "state.db", thread["admission_id"], 0
        # A rollback stops the new version's continuation too, so follow the chain to its end.
        while rows := _query(state, "SELECT admission_id FROM session_admissions WHERE target_session_id = ? "
                                    "AND request_id = ?", (thread["session_id"], RESUME_PREFIX + admission)):
            admission, continuations = rows[0]["admission_id"], continuations + 1
        last = _query(state, "SELECT status, outcome FROM session_admissions WHERE admission_id = ?", (admission,))
        status, outcome = (last[0]["status"], last[0]["outcome"]) if last else ("missing", None)
        if continuations and outcome != "interrupted":
            verdict = "continued"
        elif outcome == "completed":
            verdict = "finished"
        elif status == "started":
            verdict = "pending"
        else:
            verdict = "not_continued"
        results.append({**thread, "state": verdict, "continuations": continuations, "ledger": outcome or status})
    return results


if __name__ == "__main__":
    import sys

    if sys.argv[1] == "between-steps":
        from hermes_cli.web_routers.update_wait import _candidate_gateway_homes
        # Said in words: a release without this check would run the module, do nothing and exit 0.
        print("yes" if between_steps(_candidate_gateway_homes()) else "no")
    elif sys.argv[1] == "pause":
        pause(sys.argv[2], float(sys.argv[3]))
