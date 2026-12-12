#!/usr/bin/env python3
"""Fail-closed source mtime restoration for cached Cargo target directories.

GitHub Actions ``actions/checkout`` stamps every checked-out file with ``now``,
which makes Cargo treat unchanged sources as newer than a restored ``target/``
cache. This helper records ``(sha256, mtime_ns)`` for each tracked compile input
after a build (``save``) and restores the recorded ``mtime_ns`` before the next
build (``restore``) *only* when the file's SHA-256 still matches byte-for-byte.

Any modified, added, or unlisted file keeps its fresh checkout mtime so Cargo
always recompiles it (fail-closed).
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path

DEFAULT_STATE_NAME = ".cargo-source-mtimes.json"


def _iter_files(repo: Path, roots: list[str]) -> list[tuple[str, Path]]:
    found: dict[str, Path] = {}
    for item in roots:
        path = repo / item
        if path.is_file() and not path.is_symlink():
            rel = path.relative_to(repo).as_posix()
            found[rel] = path
        elif path.is_dir():
            for child in path.rglob("*"):
                if child.is_file() and not child.is_symlink():
                    rel = child.relative_to(repo).as_posix()
                    found[rel] = child
    return sorted(found.items())


def _sha256(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(65536), b""):
            digest.update(chunk)
    return digest.hexdigest()


def save_state(repo: Path, state_file: Path, roots: list[str]) -> int:
    entries: dict[str, list[object]] = {}
    for rel, path in _iter_files(repo, roots):
        st = path.stat()
        entries[rel] = [_sha256(path), st.st_mtime_ns]
    state_file.parent.mkdir(parents=True, exist_ok=True)
    tmp = state_file.with_suffix(".tmp")
    tmp.write_text(json.dumps({"version": 1, "files": entries}, separators=(",", ":")), encoding="utf-8")
    tmp.replace(state_file)
    return len(entries)


def restore_state(repo: Path, state_file: Path, roots: list[str]) -> tuple[int, int]:
    if not state_file.is_file():
        return 0, 0
    try:
        payload = json.loads(state_file.read_text(encoding="utf-8-sig"))
    except (OSError, ValueError):
        return 0, 0
    if not isinstance(payload, dict) or payload.get("version") != 1:
        return 0, 0
    saved = payload.get("files")
    if not isinstance(saved, dict):
        return 0, 0

    restored = 0
    changed = 0
    for rel, path in _iter_files(repo, roots):
        entry = saved.get(rel)
        if not (isinstance(entry, list) and len(entry) == 2):
            changed += 1
            continue
        expected_sha, mtime_ns = entry
        if not isinstance(expected_sha, str) or not isinstance(mtime_ns, int):
            changed += 1
            continue
        if _sha256(path) == expected_sha:
            os.utime(path, ns=(mtime_ns, mtime_ns))
            restored += 1
        else:
            changed += 1
    return restored, changed


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=["save", "restore"])
    parser.add_argument("--repo", type=Path, default=Path.cwd())
    parser.add_argument("--state", type=Path, required=True)
    parser.add_argument("roots", nargs="+", help="Repo-relative files or directories to track")
    args = parser.parse_args(argv)
    repo = args.repo.resolve()
    if args.action == "save":
        count = save_state(repo, args.state, args.roots)
        print(f"cargo_mtime_cache: saved {count} file fingerprints to {args.state}")
    else:
        restored, changed = restore_state(repo, args.state, args.roots)
        print(f"cargo_mtime_cache: restored {restored} unchanged file mtimes ({changed} changed/new)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
