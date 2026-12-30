#!/usr/bin/env python3
"""Require a release-age buffer for dependencies outside the CA trust store."""

from __future__ import annotations

import re
import tomllib
from pathlib import Path


def invalid_exemptions(project: dict) -> list[str]:
    entries = project.get("tool", {}).get("uv", {}).get("exclude-newer-package", {})
    return sorted(name for name in entries if re.sub(r"[-_.]+", "-", name.lower()) != "certifi")


def main(config: Path) -> int:
    unexpected = invalid_exemptions(tomllib.loads(config.read_text(encoding="utf-8-sig")))
    if unexpected:
        print(
            f"Remove {', '.join(unexpected)} from [tool.uv] exclude-newer-package and run "
            "`pantheon pm lock`. This exemption is reserved for the certifi CA trust store."
        )
    return int(bool(unexpected))


if __name__ == "__main__":
    raise SystemExit(main(Path("pyproject.toml")))
