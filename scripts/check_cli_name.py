#!/usr/bin/env python3
"""The command is ``pantheon``: fail on text that tells someone to run it under its old name.

    scripts/check_cli_name.py [PATH ...]          every tracked file, or just these
    scripts/check_cli_name.py --count             matches per top-level directory, allowed ones too
    scripts/check_cli_name.py --fix [PATH ...]    rewrite what it would report

``hermes`` stays installed as an alias, so nothing breaks when someone types it. Paths
(``~/.hermes``), ``HERMES_*`` variables, unit names, Python modules and links are not commands and
never match. A line that needs the old name (it matches or documents the alias) says so with
``cli-name: allow -- <why>``; a file that is wholly out of scope is in ``EXCLUDED``.
"""

from __future__ import annotations

import argparse
import re
import subprocess
import sys
from collections import Counter
from collections.abc import Iterator
from fnmatch import fnmatch
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
OLD, NEW = "hermes", "pantheon"
WAIVER = "cli-name: allow"

# path glob -> why the old name stays there
EXCLUDED = {
    "tests/*": "tests also cover the alias; a stale assertion fails by itself",
    "*/tests/*": "as tests/",
    "*/__tests__/*": "as tests/",
    "*.test.ts": "as tests/",
    "*.test.tsx": "as tests/",
    "tests-js/*": "as tests/",
    "evals/*": "recorded evaluation inputs",
    "plugin-catalog/*.yaml": "third-party authors' own descriptions, pinned to their release",
    "contributors/*": "attribution",
    "website/src/data/userStories.json": "quotes from users",
    "*LICENSE*": "attribution",
    "*CHANGELOG*": "history",
    "*.lock": "generated",
    "*package-lock.json": "generated",
    "*pnpm-lock.yaml": "generated",
    "scripts/check_cli_name.py": "defines the old name",
}

# Subcommands distinctive enough to match in running text. Inside backticks any word counts.
COMMANDS = (
    "acp approvals auth backup bundles chat checkpoints claw clipboard codex-runtime command completion computer-use "
    "config connectors console cron curator dashboard debug desktop doctor dump egress fallback "
    "fork-runtime gateway gui honcho hooks import import-agent insights journey kanban login logout logs lsp mcp "
    "mcp-serve memory memory-graph migrate moa model models monitoring pairing pause peer pets photon plugins pm portal "
    "profile project prompt-size proxy resume secrets security send serve sessions setup skills skin slack "
    "status talk-like-me teams-pipeline tools uninstall update usage vault version webapp webhook "
    "whatsapp whatsapp-cloud worktree"
).split()
# After an opening backtick these name something else: a Unix user, a home, the product.
_NOT_COMMANDS = "agent cli group home process root s6-svscan user via pid session"

_COMMAND = "(?:" + "|".join(sorted(map(re.escape, COMMANDS), key=len, reverse=True)) + r")(?![A-Za-z0-9_-])"
_FLAG = r"--?[A-Za-z]"
_PLACEHOLDER = r"(?:<[a-z]|\[[a-z-]|\.\.\.|…)"
_FORMATTED = r"(?:\$?\{['\" A-Za-z0-9_]|\$\()"
_ANY_WORD = rf"(?!(?:{'|'.join(_NOT_COMMANDS.split())})\b)[a-z][a-z-]*"
_WRAP = r"[ \t]*\n[ \t]*(?:(?:#|//[/!]?|\*|>)[ \t]*)?"
# Not inside a path, an identifier or a variable, and not the container's Unix user. The literal comes
# first in every branch so the scan skips straight to it.
_FREE = rf"(?:(?<![A-Za-z0-9_./@$\\-]{OLD})|(?<=\\n{OLD})|(?<=\\t{OLD}))(?<!requires {OLD})(?<!-u {OLD})(?<!-o {OLD})(?<!-user {OLD})(?<!setuidgid {OLD})"
PATTERN = re.compile(
    rf"{OLD}(?:{_FREE}(?=[ \t]+(?:{_FLAG}|{_COMMAND}|{_FORMATTED}|\[(?:-|command|options|global)))"
    rf"|{_FREE}(?<!exec {OLD})(?<!=1 {OLD})(?=[ \t]+<[a-z])"  # `docker exec hermes <cmd>` names the container
    rf"|(?<=  {OLD})(?=[ \t]{{2,}}(?:#|[A-Z]))"
    rf"|(?:(?<=[Rr]un: {OLD})|(?<=to use {OLD}))(?=['\"]|: |, or )"
    rf"|(?<=[`'\"]{OLD})(?=[ \t]+{_PLACEHOLDER})"
    rf"|(?<=`{OLD})(?=[ \t]+{_ANY_WORD}|{_WRAP}(?:{_FLAG}|{_COMMAND})|[ \t]\"[ \t]*\n)"
    rf"|(?<=`{OLD})(?=`+ (?:commands?|CLI|subcommands?|invocations?|launch|launcher|REPL|session)\b)"
    rf"|(?<=^{OLD})(?=[ \t]*(?:#.*)?$)"
    rf"|(?<=[Rr]un `{OLD})(?=`)|(?<=[Rr]un '{OLD})(?='))",
    re.MULTILINE,
)


def excluded(path: str) -> str | None:
    return next((why for glob, why in EXCLUDED.items() if fnmatch(path, glob)), None)


def matches(text: str) -> Iterator[tuple[int, bool]]:
    """``(offset of the old name, allowed by a waiver on its line)`` for each match."""
    for match in PATTERN.finditer(text):
        end = text.find("\n", match.end())
        start = text.rfind("\n", 0, match.end()) + 1
        yield match.end() - len(OLD), WAIVER in text[start:end if end >= 0 else len(text)]


def rewrite(text: str) -> str:
    out, last = [], 0
    for offset, allowed in matches(text):
        if not allowed:
            out += [text[last:offset], NEW]
            last = offset + len(OLD)
    return "".join([*out, text[last:]])


def tracked(repo: Path) -> list[str]:
    proc = subprocess.run(["git", "ls-files", "-z"], cwd=repo, capture_output=True, text=True, encoding="utf-8",
                          stdin=subprocess.DEVNULL, timeout=60, check=True)
    return [p for p in proc.stdout.split("\0") if p]


def read(path: Path) -> str | None:
    if path.is_symlink() or not path.is_file():
        return None
    data = path.read_bytes()
    if OLD.encode() not in data or b"\0" in data:
        return None
    try:
        return data.decode("utf-8")
    except UnicodeDecodeError:
        return None


def main(argv: list[str] | None = None, repo: Path = REPO) -> int:
    parser = argparse.ArgumentParser(description=(__doc__ or "").split("\n", 1)[0])
    parser.add_argument("paths", nargs="*", help="repository-relative files (default: every tracked file)")
    parser.add_argument("--count", action="store_true", help="print matches per area and exit 0")
    parser.add_argument("--fix", action="store_true", help="rewrite the matches")
    parser.add_argument("--include-excluded", action="store_true", help="with PATHs: ignore the EXCLUDED table")
    parser.add_argument("--root", type=Path, default=repo, help=argparse.SUPPRESS)
    args = parser.parse_args(argv)
    repo = args.root

    counts: dict[str, Counter[str]] = {"to change": Counter(), "allowed": Counter()}
    found = []
    for path in args.paths or tracked(repo):
        text = read(repo / path)
        if text is None:
            continue
        skip = not args.include_excluded and excluded(path)
        area = path.split("/", 1)[0] if "/" in path else "(root)"
        hits = list(matches(text))
        for offset, allowed in hits:
            counts["allowed" if skip or allowed else "to change"][area] += 1
            if not (skip or allowed):
                line = text.count("\n", 0, offset) + 1
                found.append(f"{path}:{line}: {text.splitlines()[line - 1].strip()[:140]}")
        if args.fix and hits and not skip:
            (repo / path).write_bytes(rewrite(text).encode("utf-8"))
    if args.count:
        for name, counter in counts.items():
            print(f"{name}: {sum(counter.values())}")
            print("".join(f"  {area}: {n}\n" for area, n in counter.most_common()), end="")
        return 0
    if args.fix:
        print(f"check_cli_name: rewrote {len(found)} occurrence(s)")
        return 0
    if found:
        print("\n".join(found))
        print(f"\n{len(found)} place(s) call the command `{OLD}`; it is `{NEW}`. "
              f"Fix: scripts/check_cli_name.py --fix PATH. A line that needs the old name: `{WAIVER} -- <why>`.")
        return 1
    print("check_cli_name: OK")
    return 0


if __name__ == "__main__":
    sys.exit(main())
