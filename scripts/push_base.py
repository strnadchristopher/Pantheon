#!/usr/bin/env python3
"""The commit a branch's work is measured from: what a push, or a worktree, adds to its target.

One owner for that decision. `scripts/pre_push.py` judges a push from it and the native
desktop's `lane verify` sizes its checks from it. Standard library only, so a cold shell and a
build machine can run it.

A commit counts as already checked only where the work is going: on an integration branch
(``INTEGRATION_BRANCHES``, where branches are cut from and merged into) of the remote being
pushed to. A commit that merely sits on some other remote branch (a scratch branch, an earlier
push under another name) is still part of the work.

    scripts/push_base.py [--repo DIR] [--remote NAME] [TIP]

prints the base commit, or exits 1 when no integration branch is known here.
"""

from __future__ import annotations

import argparse
import subprocess
import sys
from pathlib import Path

# Where work is cut from and merged into. The remote's default branch is added to these.
INTEGRATION_BRANCHES = ("beta", "main")


def _git(repo: Path, *args: str) -> str:
    proc = subprocess.run(
        ["git", *args],
        cwd=repo,
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        stdin=subprocess.DEVNULL,
        timeout=60,
        check=False,
    )
    return proc.stdout.strip() if proc.returncode == 0 else ""


def integration_refs(repo: Path, remote: str = "origin") -> list[str]:
    """The integration branches ``remote`` has; every remote's when that one has none."""
    names = set(INTEGRATION_BRANCHES)
    head = _git(repo, "symbolic-ref", "--quiet", f"refs/remotes/{remote}/HEAD")
    refs = _git(repo, "for-each-ref", "--format=%(refname)", f"refs/remotes/{remote}/").split()
    found = [ref for ref in refs if ref == head or ref.split("/", 3)[-1] in names]
    if found:
        return found
    refs = _git(repo, "for-each-ref", "--format=%(refname)", "refs/remotes/").split()
    return [ref for ref in refs if ref.split("/", 3)[-1] in names]


def integration_base(repo: Path, tip: str, remote: str = "origin") -> str | None:
    """Where ``tip`` left the integration branches: the boundary of the commits none of them has.

    ``tip`` itself when they already have all of it; the common ancestor when the work was cut
    from more than one of them; None when this clone tracks no integration branch.
    """
    refs = integration_refs(repo, remote)
    if not refs:
        return None
    listing = _git(repo, "rev-list", "--boundary", tip, "--not", *refs)
    if not listing:
        return tip
    boundary = [line[1:] for line in listing.split() if line.startswith("-")]
    if len(boundary) == 1:
        return boundary[0]
    if boundary:
        return _git(repo, "merge-base", "--octopus", *boundary) or None
    return None  # unrelated history: nothing published to measure from


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=(__doc__ or "").split("\n", 1)[0])
    parser.add_argument("--repo", type=Path, default=Path.cwd())
    parser.add_argument("--remote", default="origin")
    parser.add_argument("tip", nargs="?", default="HEAD")
    args = parser.parse_args(argv)
    tip = _git(args.repo, "rev-parse", "--verify", "--quiet", f"{args.tip}^{{commit}}")
    base = integration_base(args.repo, tip, args.remote) if tip else None
    if not base:
        return 1
    print(base)
    return 0


if __name__ == "__main__":
    sys.exit(main())
