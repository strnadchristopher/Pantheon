"""Briefs: the plugin's `templates/*.json`, each a short brief of what a kind of dashboard covers ("Security posture:
risk, exposure, detection, compliance"). The model designs the page itself; a brief only says what belongs on it.

A brief: {"name", "about", "cover": [3-6 short topics], "best_for"}.
"""

import json
from pathlib import Path

PLUGIN = Path(__file__).resolve().parents[2]


def load_all() -> dict[str, dict]:
    """Every shipped brief, by file name: {"executive": {...}, ...}. A file that doesn't load is skipped."""
    found = {}
    for path in sorted((PLUGIN / "templates").glob("*.json")):
        try:
            found[path.stem] = json.loads(path.read_text(encoding="utf-8-sig"))
        except (OSError, ValueError):
            continue
    return found
