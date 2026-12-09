#!/usr/bin/env python3
"""Build the shared Electron/native feed from the four verified CI archives."""
from __future__ import annotations

import argparse
import hashlib
import json
import re
from datetime import UTC, datetime
from pathlib import Path


def create_manifest(directory: Path, commit: str, repo: str) -> dict:
    if not re.fullmatch(r"[a-f0-9]{40}", commit):
        raise ValueError("full commit sha required")
    archives = sorted(directory.glob("Hermes-fork-*-linux-x64.tar.gz"))
    if len(archives) != 1:
        raise ValueError("expected exactly one Electron Linux archive")
    build = archives[0].name.removeprefix("Hermes-fork-").removesuffix("-linux-x64.tar.gz")
    if not re.fullmatch(r"\d{8}\.\d{4}-[a-f0-9]{7,40}", build) or not commit.startswith(build.split("-")[1]):
        raise ValueError("archive identity does not match commit")
    datetime.strptime(build.split("-")[0], "%Y%m%d.%H%M")
    assets = {}
    for key, client, suffix in (
        ("linux-x64", "fork", "linux-x64.tar.gz"),
        ("win32-x64", "fork", "win32-x64.zip"),
        ("linux-x64-gpui", "gpui", "linux-x64.tar.gz"),
        ("win32-x64-gpui", "gpui", "win32-x64.zip"),
    ):
        name = f"Hermes-{client}-{build}-{suffix}"
        path = directory / name
        size = path.stat().st_size
        if size <= 0:
            raise ValueError(f"empty archive: {name}")
        digest = hashlib.sha256()
        with path.open("rb") as stream:
            for chunk in iter(lambda: stream.read(1024 * 1024), b""):
                digest.update(chunk)
        assets[key] = {"name": name, "url": f"https://github.com/{repo}/releases/download/fork-{build}/{name}",
                       "sha256": digest.hexdigest(), "size": size}
    return {"buildId": build, "commit": commit, "publishedAt": datetime.now(UTC).strftime("%Y-%m-%dT%H:%M:%SZ"), "assets": assets}


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("commit")
    parser.add_argument("repo")
    args = parser.parse_args()
    manifest = create_manifest(args.directory, args.commit, args.repo)
    (args.directory / "latest.json").write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
