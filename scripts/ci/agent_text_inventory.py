#!/usr/bin/env python3
"""List agent-facing development text and enforce the AGENTS.md budgets."""

from __future__ import annotations

import argparse
import ast
import os
import subprocess
from pathlib import Path, PurePosixPath

ROOT_MAX_BYTES = 4_000
AREA_MAX_BYTES = 6_000
CHAIN_MAX_CHARS = 30_600  # Allow room for the prompt loader's headings and separators.
_PATHS = ("AGENTS.md", "*/AGENTS.md", "CONTRIBUTING.md", "website/docs/developer-guide/")


def inventory_paths(repo: Path) -> list[str]:
    result = subprocess.run(
        ["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard", "--", *_PATHS],
        cwd=repo, stdout=subprocess.PIPE, check=True, stdin=subprocess.DEVNULL, timeout=60,
    )
    paths = os.fsdecode(result.stdout).split("\0")
    return sorted({rel for rel in paths if rel and (repo / rel).is_file()})


def _hint_cap(repo: Path) -> int:
    source = repo / "agent/subdirectory_hints.py"
    if not source.is_file():
        source = repo / "hermes_agent/agent/subdirectory_hints.py"
    if source.is_file():
        for node in ast.parse(source.read_text(encoding="utf-8-sig")).body:
            if isinstance(node, ast.Assign) and any(
                isinstance(target, ast.Name) and target.id == "_MAX_HINT_CHARS" for target in node.targets
            ):
                return int(ast.literal_eval(node.value))
    raise SystemExit("Locate _MAX_HINT_CHARS in the subdirectory hint loader and update the inventory guard.")


def _chain(rel: str, sizes: dict[str, int]) -> list[str]:
    ancestors = [str(parent / "AGENTS.md") for parent in PurePosixPath(rel).parents]
    return [path for path in reversed(ancestors) if path in sizes and path != rel] + [rel]


def _budget_findings(repo: Path, sizes: dict[str, int]) -> list[str]:
    instructions = {rel: size for rel, size in sizes.items() if PurePosixPath(rel).name == "AGENTS.md"}
    chars = {rel: len((repo / rel).read_text(encoding="utf-8-sig")) for rel in instructions}
    hint_cap = _hint_cap(repo) if instructions.keys() - {"AGENTS.md"} else 0
    findings = []
    for rel, size in instructions.items():
        cap = ROOT_MAX_BYTES if rel == "AGENTS.md" else AREA_MAX_BYTES
        if size > cap:
            findings.append(f"{rel}: {size} bytes > {cap} byte cap")
        if rel != "AGENTS.md" and chars[rel] > hint_cap:
            findings.append(f"{rel}: {chars[rel]} chars > {hint_cap} hint cap")
        chain = _chain(rel, chars)
        total = sum(chars[path] for path in chain)
        if len(chain) > 1 and total > CHAIN_MAX_CHARS:
            findings.append(f"{' + '.join(chain)}: {total} chars > {CHAIN_MAX_CHARS} chain cap")
    return findings


def main(repo: Path) -> int:
    sizes = {rel: (repo / rel).stat().st_size for rel in inventory_paths(repo)}
    for rel, size in sizes.items():
        print(f"{rel}: {size} bytes")
    findings = _budget_findings(repo, sizes)
    if findings:
        print("\n".join(findings))
        print("Trim AGENTS.md to the decisions that need judgment. Put long-form guidance in website/docs/developer-guide/.")
    return int(bool(findings))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("repo", nargs="?", type=Path, default=Path(__file__).resolve().parents[2])
    raise SystemExit(main(parser.parse_args().repo))
