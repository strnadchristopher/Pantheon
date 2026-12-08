#!/usr/bin/env python3
"""Check development filenames and keep new memory providers out of the bundled tree."""

from __future__ import annotations

import argparse
import re
import sys
from pathlib import Path, PurePosixPath

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from hermes_agent.compat.paths import original_path
from scripts.code_health import gitio

_GENERIC_UTILS = frozenset({"misc", "common", "helpers", "shared", "base", "core", "compat"})
_ISSUE_PREFIX = re.compile(r"^test_\d{4,}(?:_|\.|$)")


def path_findings(path: str) -> dict[str, str]:
    parts = PurePosixPath(original_path(path)).parts
    name = parts[-1]
    findings = {}
    subject = parts[-2] if name == "__init__.py" and len(parts) > 2 else PurePosixPath(name).stem
    if parts[0] == "utils" and name.endswith(".py") and subject in _GENERIC_UTILS:
        findings[f"utils:{subject}"] = "Name the utility module for its specific subject, or keep the code in its owning package."
    if parts[0] == "tests" and name.endswith(".py") and _ISSUE_PREFIX.match(name):
        findings[f"tests:{name}"] = "Name the test file for the behavior and cite the issue in its module docstring."
    if (
        parts[:2] == ("plugins", "memory") and len(parts) == 4
        and not parts[2].startswith(("_", "."))
        and name in {"__init__.py", "plugin.yaml", "plugin.yml"}
    ):
        provider = parts[2]
        findings[f"memory-provider:{provider}"] = (
            "Move the memory provider to a standalone plugin repository and submit it to the plugin catalog."
        )
    return findings


def main(repo: Path, base: str | None, head: str | None) -> int:
    if base is None:
        tip = (gitio.commit_or_none(repo, head) if head else None) or "HEAD"
        base = gitio.default_base(repo, tip)
    failed = False
    for change in gitio.changed_files(repo, base, head):
        if change.new is None:
            continue
        old = path_findings(change.old) if change.old else {}
        for rule, fix in path_findings(change.new).items():
            if rule not in old:
                print(f"{change.new}: {fix}")
                failed = True
    return int(failed)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base")
    parser.add_argument("--head")
    args = parser.parse_args()
    raise SystemExit(main(Path.cwd(), args.base, args.head))
