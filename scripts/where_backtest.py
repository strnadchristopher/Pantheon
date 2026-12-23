#!/usr/bin/env python3
"""Score `where` on real past changes: does it find the files a change went on to touch?

    scripts/where_backtest.py [--limit N] [--area DIR] [--where PATH] [--whole]

For each past commit: check out its parent, search the area the commit worked in with the
commit's own title, and see whether the files it touched come back. The searched tree is the
parent, so the answer is never in it. Read-only: it works in a temporary worktree.

--whole searches the whole repository each time, as someone who names no area does. To score
another repository, run this inside a clone of it with --where pointing at this one's `where`.
"""
from __future__ import annotations

import argparse
import importlib.machinery
import importlib.util
import os
import re
import subprocess
import sys
import tempfile
from collections import Counter, defaultdict
from pathlib import Path

REPO = Path(subprocess.check_output(["git", "rev-parse", "--show-toplevel"], encoding="utf-8", timeout=30).strip())
ENV = {**os.environ, "GIT_LFS_SKIP_SMUDGE": "1"}
CODE = (".py", ".rs", ".ts", ".tsx", ".js", ".jsx", ".mjs", ".sh", ".swift")
NOISE = re.compile(
    r"(^|/)([Tt]ests?|tests-js|__tests__|node_modules|vendor|website)/|(^|/)test_|_tests?\.|\.test\.|\.spec\.|Tests?\.swift$"
    r"|generated|fixture|shell_acceptance|\.lane/")
SKIP = re.compile(r"(test|docs|chore|ci|style|Merge|Revert|WIP)")


def git(*args: str, cwd: Path = REPO) -> str:
    return subprocess.run(["git", "-c", "core.hooksPath=/dev/null", *args], cwd=cwd, env=ENV, check=True,
                          capture_output=True, encoding="utf-8", errors="replace", timeout=300).stdout


def area(path: str) -> str:
    parts = path.split("/")
    deep = parts[0] in ("apps", "plugins", "optional-skills") and len(parts) > 2
    return "/".join(parts[:2]) if deep else (parts[0] if len(parts) > 1 else ".")


def cases(only: str | None, limit: int):
    log = git("log", "--no-merges", "--no-renames", "--name-only", "--format=%x01%H%x02%P%x02%s%x03", "HEAD")
    found = 0
    for record in log.split("\x01")[1:]:
        head, files = record.split("\x03", 1)
        _sha, parent, title = head.split("\x02")
        touched = [f for f in files.split("\n") if f.endswith(CODE) and not NOISE.search(f)]
        if not parent or SKIP.match(title) or not 1 <= len(touched) <= 12:
            continue
        where = Counter(map(area, touched)).most_common(1)[0][0]
        if where == "." or (only and where != only):
            continue
        yield parent, re.sub(r"^\w+(\([^)]*\))?!?:", "", title).strip(), where, touched
        found += 1
        if found == limit:
            return


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--limit", type=int, default=200)
    ap.add_argument("--area")
    ap.add_argument("--where", type=Path, default=REPO / "scripts/where")
    ap.add_argument("--whole", action="store_true")
    args = ap.parse_args()
    loader = importlib.machinery.SourceFileLoader("where", str(args.where))
    spec = importlib.util.spec_from_loader("where", loader)
    module = importlib.util.module_from_spec(spec)
    sys.modules["where"] = module
    loader.exec_module(module)
    scores = defaultdict(list)
    with tempfile.TemporaryDirectory(prefix="where-backtest-") as tmp:
        tree = Path(tmp) / "tree"
        git("worktree", "add", "-q", "--detach", str(tree), "HEAD")
        try:
            for parent, title, where, touched in cases(args.area, args.limit):
                git("checkout", "-q", "--force", parent, cwd=tree)
                gold = {f for f in touched if (tree / f).exists()}
                if not gold or not (tree / where).is_dir():
                    continue
                inside = "" if args.whole else f"{where}/"
                files = list(dict.fromkeys(inside + hit[1] for hit in module.search(title, tree / inside, 40)))
                top = set(files[:10])
                scores[where].append((bool(files) and files[0] in gold, bool(gold & top), len(gold & top) / len(gold)))
        finally:
            git("worktree", "remove", "--force", str(tree))
    rows = sorted(scores.items(), key=lambda kv: -len(kv[1]))
    if not args.area:
        rows.append(("ALL", [s for v in scores.values() for s in v]))
        rows.append(("ALL BUT GPUI", [s for k, v in scores.items() if k != "apps/desktop-gpui" for s in v]))
    print(f"{'area':28}{'n':>5}{'first':>8}{'top10':>8}{'recall':>8}")
    for name, got in rows:
        if got:
            print(f"{name:28}{len(got):5}" + "".join(f"{sum(s[i] for s in got) / len(got):8.0%}" for i in range(3)))
    return 0


if __name__ == "__main__":
    sys.exit(main())
