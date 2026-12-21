"""Plain-language guard for anything a routine says to the person.

A notice has a ``subject`` that names the action ("Time for a new qBittorrent port") and a ``body``
that says what to do in one or two short sentences ("Get one from Windscribe."). Routine slugs,
exit codes, stack traces and words like "failed" or "error" belong in the routine's details, never
in the notice. :func:`problems` is the lint (tests and the repair verdict use it); :func:`ensure`
is the runtime gate that swaps unusable copy for a plain fallback instead of shouting jargon.
"""

from __future__ import annotations

import re

SUBJECT_LIMIT = 80
BODY_LIMIT = 240

# A token made of lowercase words joined by - or _ ("qbittorrent-windscribe-port-guard",
# "source_incomplete"), or a bare hex id. Hyphenated English ("re-run", "follow-up") is allowed.
_SLUG = re.compile(r"(?<![\w/.])(?:[a-z0-9]+(?:[-_][a-z0-9]+){2,}|[a-z0-9]+_[a-z0-9_]+|[0-9a-f]{12,})(?![\w/])")
_EXIT_CODE = re.compile(r"\bexit(?:ed)?\s*(?:with\s*)?(?:code|status)\b|\breturn\s*code\b|\bexit\s+[0-9]+\b", re.IGNORECASE)
_TRACEBACK = re.compile(
    r"Traceback \(most recent call last\)|^\s*File \"[^\"]+\", line \d+|\b[A-Z]\w*(?:Error|Exception):|\bstderr\b|\bstdout\b",
    re.MULTILINE,
)
_NOISE = re.compile(r"\b(?:failed|failure|fails|error|errors|errored|busted|broken|crash(?:ed)?)\b", re.IGNORECASE)


def problems(subject: str | None, body: str | None) -> list[str]:
    """Why this subject/body is not plain enough to show the person (empty list: it is)."""
    found: list[str] = []
    subject = (subject or "").strip()
    body = (body or "").strip()
    if not subject:
        found.append("subject is empty")
    if not body:
        found.append("body is empty")
    if len(subject) > SUBJECT_LIMIT:
        found.append(f"subject is longer than {SUBJECT_LIMIT} characters")
    if len(body) > BODY_LIMIT:
        found.append(f"body is longer than {BODY_LIMIT} characters")
    if "\n" in subject:
        found.append("subject has more than one line")
    if body.count("\n") > 1:
        found.append("body has more than two lines")
    for label, text in (("subject", subject), ("body", body)):
        if slug := _SLUG.search(text):
            found.append(f"{label} contains a slug-like name ({slug.group(0)!r})")
        if _EXIT_CODE.search(text):
            found.append(f"{label} mentions an exit code")
        if _TRACEBACK.search(text):
            found.append(f"{label} contains a traceback or raw output")
        if noise := _NOISE.search(text):
            found.append(f"{label} says {noise.group(0)!r} instead of what to do")
    return found


def is_plain(subject: str | None, body: str | None) -> bool:
    return not problems(subject, body)


def fallback(title: str | None) -> tuple[str, str]:
    """Plain copy for when nothing better is known: name the routine, point at its page."""
    name = (title or "").strip()
    if not name or _SLUG.search(name) or len(name) > SUBJECT_LIMIT - 20 or not is_plain(name, "Open it."):
        return "A routine needs a hand", "Pantheon couldn't sort it out alone. Open the routine to see what it tried."
    return f"“{name}” needs a hand", "Pantheon couldn't sort it out alone. Open the routine to see what it tried."


def ensure(subject: str | None, body: str | None, *, title: str | None = None) -> tuple[str, str, bool]:
    """``(subject, body, plain)``: the given copy when it passes :func:`problems`, else the fallback."""
    subject = " ".join((subject or "").split())
    body = (body or "").strip()
    if is_plain(subject, body):
        return subject, body, True
    plain_subject, plain_body = fallback(title)
    return plain_subject, plain_body, False
