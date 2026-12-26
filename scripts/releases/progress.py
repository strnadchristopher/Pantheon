"""Progress logging for release automation.

Everything goes to stderr, flushed, so stdout stays the machine-readable
result (the sequencer prints its steps as JSON there).
"""
from __future__ import annotations

import sys


def log(message: str) -> None:
    print(message, file=sys.stderr, flush=True)
