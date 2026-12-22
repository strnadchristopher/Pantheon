#!/usr/bin/env -S bash -c 'exec "$BASH" "$(dirname "$0")/run-in-hermes-env" python3 "$0" "$@"'
"""Where past coding threads spent their time: finding code, reading it, editing, checking.

    scripts/thread_timing.py [--days N] [--store PATH] [--checkout NAME ...] [--json]

Read-only over the session store. A thread counts when it edited a file and either ran in a
checkout of this repository or named one in most of its calls that name a path. Delegated
child threads are left out: their parent's wait for them is already in the parent's time.

Time before an assistant message is model time, time before a tool result is tool time, and
time before a user message is waiting on the person, which is in no total. A model gap of over
ten minutes, or one between two assistant messages, is a parked thread: it is printed as idle
and is in no total either. Model time is charged to the calls the message made. A turn whose rows were written together carries no
timing, so it is left out of the time split (its calls still count) and the number left out
is printed. Prints totals only: never message text, commands or paths.
"""

from __future__ import annotations

import argparse
import json
import re
import statistics
import sys
import time
from collections import Counter
from collections.abc import Iterable, Iterator, Mapping, Sequence
from dataclasses import dataclass, field
from itertools import pairwise
from pathlib import Path
from typing import Any

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

LABELS = ("finding", "reading", "editing", "checking", "git/PR", "other")
CHECKOUTS = ("Pantheon", "hermes-agent")  # the repository's checkout folder, now and before its rename
# A model cannot answer this fast: rows this close together were written in one batch.
BATCHED_S = 0.05
# No model call takes this long: the thread was parked (a usage limit, a closed laptop, a job it waited for).
IDLE_S = 600.0

_EDIT_TOOLS = {"patch", "write_file"}
_FIND_TOOLS = {"search_files"}
_CODE_WRITE = re.compile(r"\b(?:write_file|patch)\(|\.write_text\(|\.write_bytes\(|open\([^)\n]*['\"][wa]b?['\"]")
_CODE_READ = re.compile(r"\b(?:read_file|search_files)\(|\.read_text\(|\bopen\(|\brglob\(|\bglob\(")
_SHELL_WRITE = re.compile(r"\bsed\s+(?:-\w+\s+)*-\w*i|\bgit\s+apply\b|\bapply_patch\b|\bperl\s+-\w*i|\btee\s+[^|;&\n]*\.\w+")
_REDIRECT = re.compile(r"\bcat\s*>>?\s*\S+")
_CHECK_HEADS = {"cargo", "pytest", "ruff", "oxlint", "tsc", "vitest", "lane", "quick-check", "run_tests.sh", "mypy",
                "eslint", "clippy-driver", "promote-check", "archie.sh"}
_CHECK_PHRASE = re.compile(
    r"-m\s+(?:pytest|ruff|mypy)\b|scripts/(?:check|run_tests\.sh|quick-check|lane|archie\.sh)\b"
    r"|\b(?:pnpm|npm|yarn|bun)\s+(?:run\s+)?(?:test|lint|typecheck|check|build)\b")
_FIND_HEADS = {"rg", "grep", "egrep", "find", "fd", "ls", "tree", "where", "ast-grep", "sg", "codegraph", "wc"}
_READ_HEADS = {"cat", "sed", "head", "tail", "less", "bat", "nl", "awk"}
_GIT_FIND = {"grep", "ls-files", "ls-tree", "log", "blame"}
_PREFIXES = {"sudo", "env", "time", "timeout", "nohup", "exec", "command", "ssh", "bash", "sh", "then", "do", "else", "if", "!"}
_FILE = re.compile(r"[\w@~./-]*[\w-]\.(?:py|rs|tsx?|jsx?|mjs|sh|md|toml|ya?ml|json|css|html|swift|sql)\b")
_ROOTED = re.compile(r"(?:~|/home/|/Users/|/root/)[\w@./~-]*")


@dataclass
class Call:
    label: str
    files: tuple[str, ...]
    rooted: tuple[str, ...]
    edits: bool = False
    reads: bool = False


@dataclass
class Thread:
    calls: list[Call] = field(default_factory=list)
    seconds: Counter[str] = field(default_factory=Counter)
    model_s: float = 0.0
    tool_s: float = 0.0
    waiting_s: float = 0.0
    idle_s: float = 0.0
    turns: int = 0
    turns_untimed: int = 0

    def counts(self) -> Counter[str]:
        return Counter(call.label for call in self.calls)

    def calls_before_edit(self) -> int | None:
        return next((i for i, call in enumerate(self.calls) if call.edits), None)

    def calls_before_open(self) -> int | None:
        """Calls made before the first one that opens a file the thread goes on to edit."""
        return next((i for i, call in enumerate(self.calls) if call.label == "reading"), None)


def repo_path(path: str, checkouts: Sequence[str]) -> str:
    """``path`` inside its checkout or worktree, so one file reads the same from every worktree."""
    names = "|".join(map(re.escape, checkouts))
    inside = re.search(rf"/\.worktrees/(?:{names})/[^/]+/(.+)$|/(?:{names})(?:-[\w.-]+)?/(.+)$", path)
    return (inside.group(1) or inside.group(2)) if inside else path.removeprefix("./")


def _json(raw: Any) -> Any:
    if not isinstance(raw, str):
        return raw
    try:
        return json.loads(raw)
    except ValueError:
        return None


def _shell_heads(command: str) -> Iterator[tuple[str, str]]:
    """(program, first argument) of each simple command, inside ``ssh``, ``bash -c`` and heredocs too."""
    for part in re.split(r"[;&|\n()]+", command):
        tokens = part.replace("'", " ").replace('"', " ").split()
        while tokens and (tokens[0] in _PREFIXES or re.match(r"^(?:\w+=|-|\d+s?$)", tokens[0])):
            wrapper = tokens.pop(0)
            if wrapper == "ssh":  # its options and host come before the remote command
                while tokens and (tokens[0].startswith("-") or "=" in tokens[0]):
                    tokens.pop(0)
                tokens = tokens[1:]
        if tokens:
            yield tokens[0].rsplit("/", 1)[-1], tokens[1] if len(tokens) > 1 else ""


def _shell_label(command: str) -> tuple[str, bool]:
    """(label, reads a file), the strongest kind of work in the command winning."""
    if _SHELL_WRITE.search(command) or _REDIRECT.search(command) or _CODE_WRITE.search(command):
        return "editing", False
    heads = list(_shell_heads(command))
    names = {head for head, _ in heads}
    if names & _CHECK_HEADS or _CHECK_PHRASE.search(command):
        return "checking", False
    git = {arg for head, arg in heads if head == "git"}
    if "gh" in names or git - _GIT_FIND - {"show", "-C", "rev-parse", "status", "diff"}:
        return "git/PR", False
    reads = bool(names & _READ_HEADS or "show" in git or _CODE_READ.search(command))
    if reads or names & _FIND_HEADS or git & _GIT_FIND:
        return "finding", reads
    return ("git/PR", False) if git else ("other", False)


def _python_label(code: str) -> tuple[str, bool]:
    if _CODE_WRITE.search(code):
        return "editing", False
    if _CHECK_PHRASE.search(code) or re.search(r"\b(?:cargo|pytest|ruff)\s", code):
        return "checking", False
    return ("finding", True) if _CODE_READ.search(code) else ("other", False)


def classify(name: str, args: dict[str, Any], checkouts: Sequence[str]) -> Call:
    """One tool call. Reads stay ``finding`` here; ``settle`` turns the ones that led to an edit into ``reading``."""
    name = name.removeprefix("mcp__hermes__")
    text = str(args.get("command") or args.get("code") or args.get("path") or "")
    if name in _EDIT_TOOLS:
        label, reads = "editing", False
    elif name == "read_file":
        label, reads = "finding", True
    elif name in _FIND_TOOLS:
        label, reads = "finding", False
    elif name == "terminal":
        label, reads = _shell_label(text)
    elif name == "execute_code":
        label, reads = _python_label(text)
    else:
        label, reads, text = "other", False, ""
    found = [text] if name in _EDIT_TOOLS or name == "read_file" else _FILE.findall(text)
    return Call(label, tuple(dict.fromkeys(repo_path(f, checkouts) for f in found)), tuple(_ROOTED.findall(text)),
                edits=label == "editing", reads=reads)


def unpack(raw: Any, checkouts: Sequence[str]) -> Iterator[tuple[str, Call]]:
    """(call id, call) for each call of an assistant row."""
    calls = _json(raw)
    for entry in calls if isinstance(calls, list) else ():
        function = entry.get("function") if isinstance(entry, dict) else None
        if isinstance(function, dict):
            args = _json(function.get("arguments"))
            yield str(entry.get("id")), classify(str(function.get("name")), args if isinstance(args, dict) else {}, checkouts)


def _same_file(a: str, b: str) -> bool:
    return a == b or a.endswith("/" + b) or b.endswith("/" + a)


def settle(calls: Sequence[Call]) -> None:
    """Reading a file the thread edits later is ``reading``; every other read was part of the search."""
    edited: set[str] = set()
    for call in reversed(calls):
        if call.edits:
            edited.update(call.files)
        elif call.reads and any(_same_file(f, e) for f in call.files for e in edited):
            call.label = "reading"


def turns(rows: Iterable[Any]) -> Iterator[list[Any]]:
    turn: list[Any] = []
    for row in rows:
        if row.role == "user" and turn:
            yield turn
            turn = []
        turn.append(row)
    if turn:
        yield turn


def is_timed(turn: Sequence[Any]) -> bool:
    """The rows were stamped as they happened: in order, and not together."""
    gaps = [(row.role, row.timestamp - before.timestamp) for before, row in pairwise(turn)]
    model = [gap for role, gap in gaps if role == "assistant"]
    return all(gap >= 0 for _, gap in gaps) and 2 * sum(gap < BATCHED_S for gap in model) < max(len(model), 1)


def _charge(thread: Thread, turn: Sequence[Any], made: dict[int, list[Call]], by_id: dict[str, Call]) -> None:
    for before, row in pairwise(turn):
        gap = row.timestamp - before.timestamp
        if row.role == "assistant" and (gap > IDLE_S or before.role == "assistant"):
            thread.idle_s += gap
        elif row.role == "assistant":
            thread.model_s += gap
            calls = made.get(id(row), [])
            for call in calls:
                thread.seconds[call.label] += gap / len(calls)
            if not calls:
                thread.seconds["other"] += gap
        elif row.role == "tool":
            thread.tool_s += gap
            call = by_id.get(str(row.tool_call_id))
            thread.seconds[call.label if call else "other"] += gap


def measure(rows: Iterable[Any], checkouts: Sequence[str] = CHECKOUTS) -> Thread:
    """One thread's calls and time from its stored rows, oldest first."""
    kept = [r for r in rows if r.role in ("user", "assistant", "tool") and not r.compressed_summary]
    thread = Thread()
    made: dict[int, list[Call]] = {}
    by_id: dict[str, Call] = {}
    for row in kept:
        if row.role == "assistant" and row.tool_calls:
            named = list(unpack(row.tool_calls, checkouts))
            made[id(row)] = [call for _, call in named]
            by_id.update(named)
            thread.calls.extend(made[id(row)])
    settle(thread.calls)
    previous = None
    for turn in turns(kept):
        if previous is not None:
            thread.waiting_s += max(turn[0].timestamp - previous.timestamp, 0.0)
        previous = turn[-1]
        if len(turn) == 1:
            continue
        thread.turns += 1
        if is_timed(turn):
            _charge(thread, turn, made, by_id)
        else:
            thread.turns_untimed += 1
    return thread


def in_repo(thread: Thread, home: str, checkouts: Sequence[str]) -> bool:
    names = re.compile(rf"/(?:{'|'.join(map(re.escape, checkouts))})(?:[-/]|$)")
    if names.search(home):
        return True
    rooted = [call.rooted for call in thread.calls if call.rooted]
    return bool(rooted) and 2 * sum(any(map(names.search, paths)) for paths in rooted) >= len(rooted)


def load(store: Path, since: float, checkouts: Sequence[str]) -> Iterator[tuple[str, float, Thread]]:
    from persistence.conversation.messages import TranscriptRead, TranscriptView
    from persistence.conversation.sessions import SessionQuery, SessionWindow
    from persistence_assembly import open_persistence_reader

    query = SessionQuery(include_archived=True, include_hidden=True)
    request = TranscriptRead(view=TranscriptView.DISPLAY, include_lineage=True)
    with open_persistence_reader(store) as reader:
        for entry in reader.sessions.list_sessions(query, SessionWindow(limit=None), compact_rows=True, include_preview=False):
            session = entry.session
            if session.started_at < since or not session.tool_call_count:
                continue
            thread = measure(reader.messages.read_transcript(session.session_id, request), checkouts)
            home = session.git_repo_root or session.cwd or ""
            if thread.calls_before_edit() is not None and in_repo(thread, home, checkouts):
                yield str(session.session_id), session.started_at, thread


def _shares(amounts: Counter[str]) -> dict[str, float] | None:
    total = sum(amounts.values())
    return {label: amounts[label] / total for label in LABELS} if total else None


def _median(values: Iterable[float | None]) -> float | None:
    known = [v for v in values if v is not None]
    return statistics.median(known) if known else None


def summarize(threads: Sequence[Thread]) -> dict[str, Any]:
    timed = [s for s in (_shares(t.seconds) for t in threads) if s]
    called = [s for s in (_shares(t.counts()) for t in threads) if s]
    all_time = sum((t.seconds for t in threads), Counter())
    all_calls = sum((t.counts() for t in threads), Counter())
    return {
        "threads": len(threads),
        "turns": sum(t.turns for t in threads),
        "turns_untimed": sum(t.turns_untimed for t in threads),
        "model_hours": sum(t.model_s for t in threads) / 3600,
        "tool_hours": sum(t.tool_s for t in threads) / 3600,
        "idle_hours": sum(t.idle_s for t in threads) / 3600,
        "time_share_median": {label: _median(s[label] for s in timed) for label in LABELS},
        "time_share_all": _shares(all_time),
        "call_share_median": {label: _median(s[label] for s in called) for label in LABELS},
        "call_share_all": _shares(all_calls),
        "calls_before_first_edit": _median(t.calls_before_edit() for t in threads),
        "calls_before_first_open": _median(t.calls_before_open() for t in threads),
    }


def _cells(shares: Mapping[str, float | None] | None) -> str:
    return "".join(f"{'-' if not shares or shares[label] is None else format(shares[label], '.0%'):>10}" for label in LABELS)


def _count(value: float | None) -> str:
    return "-" if value is None else f"{value:g}"


def report(rows: Sequence[tuple[str, float, Thread]], total: dict[str, Any]) -> str:
    header = "".join(f"{label:>10}" for label in LABELS)
    out = [f"{'thread':24}{'calls':>7}{'hours':>7}{header}{'to edit':>9}{'to open':>9}"]
    for session_id, started, thread in rows:
        name = f"{time.strftime('%m-%d', time.localtime(started))} {session_id[-8:]}"
        hours = (thread.model_s + thread.tool_s) / 3600
        out.append(f"{name:24}{len(thread.calls):7}{hours:7.1f}{_cells(_shares(thread.seconds))}"
                   f"{_count(thread.calls_before_edit()):>9}{_count(thread.calls_before_open()):>9}")
    out += [
        "",
        f"{total['threads']} threads, {total['turns']} turns; {total['turns_untimed']} turns written in one batch "
        "are not in the time split.",
        f"model {total['model_hours']:.1f} h, tools {total['tool_hours']:.1f} h; parked {total['idle_hours']:.1f} h, not counted",
    ]
    if 2 * total["turns_untimed"] > total["turns"]:
        out.append("Most turns carry no usable timing: read the call shares only.")
    out.append(f"{'':38}{header}")
    for title, key in (("time, median thread", "time_share_median"), ("time, all threads together", "time_share_all"),
                       ("calls, median thread", "call_share_median"), ("calls, all threads together", "call_share_all")):
        out.append(f"{title:38}{_cells(total[key])}")
    out.append(f"calls before the first edit (median): {_count(total['calls_before_first_edit'])}")
    out.append(f"calls before opening the first file it edits (median): {_count(total['calls_before_first_open'])}")
    return "\n".join(out)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--days", type=float, default=30)
    parser.add_argument("--store", type=Path, help="a state.db; default: the current profile's")
    parser.add_argument("--checkout", action="append", help=f"checkout folder name (default: {', '.join(CHECKOUTS)})")
    parser.add_argument("--json", action="store_true", help="print the medians and totals as JSON")
    args = parser.parse_args(argv)
    store = args.store
    if store is None:
        from hermes_constants import get_hermes_home
        store = get_hermes_home() / "state.db"
    rows = list(load(store, time.time() - args.days * 86400, tuple(args.checkout or CHECKOUTS)))
    total = summarize([thread for _, _, thread in rows])
    print(json.dumps(total, indent=2) if args.json else report(rows, total))
    return 0


if __name__ == "__main__":
    sys.exit(main())
