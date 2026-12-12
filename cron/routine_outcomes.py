"""Normalize settled producer output into plain-text routine results."""

import hashlib
import re
import unicodedata
from dataclasses import dataclass
from datetime import UTC, datetime

from cron.jobs_error_text import sanitize_persisted_error
from gateway.response_filters import is_autonomous_silence_response

NOTIFY = ("changes", "failures", "off")
LIFETIMES = ("ongoing", "review", "briefing", "once")

_NO_CHANGE = re.compile(
    r"(?:(?:(?:this |the )?(?:cron )?job (?:ran|completed) successfully[.,;:] )?nothing happened"
    r"|no[ _-]?(?:op|changes?)|(?:no (?:changes?|updates?|new (?:items|events)|issues)"
    r"|nothing (?:new|to report|(?:has )?changed))(?: (?:detected|found|since (?:the )?last run))?"
    r"|(?:all|everything) (?:clear|ok|fine|looks good|is fine|is ok)"
    r"|(?:status: )?(?:ok|done|success(?:ful(?:ly)?)?|passed)"
    r"|(?:(?:check|job|run|script|task) )?(?:(?:completed|finished|ran) successfully|successfully completed)"
    r"|(?:check|job|run|script|task) (?:complete|completed|succeeded))"
)


def instant(value, *, fallback: str | None = None) -> str | None:
    if isinstance(value, str):
        try:
            return (
                datetime.fromisoformat(value)
                .astimezone(UTC)
                .isoformat(timespec="microseconds")
            )
        except (ValueError, OverflowError, OSError):
            pass
    return fallback


def utc_now() -> str:
    return datetime.now(UTC).isoformat(timespec="microseconds")


def _clean(text: str) -> str:
    # Keep the input to the redactor bounded and avoid cutting through a credential.
    if len(text) > 8192:
        head = text[:8192]
        parts = head.rsplit(None, 1)
        text = parts[0] if len(parts) == 2 else ""
    text = "".join(
        char for char in text if char.isspace() or unicodedata.category(char)[0] != "C"
    )
    return " ".join((sanitize_persisted_error(text) or "").split())


def preview(text, limit: int = 420) -> str | None:
    clean = _clean(text) if isinstance(text, str) else ""
    if len(clean) > limit:
        return clean[: limit - 1].rstrip() + "…"
    return clean or None


@dataclass(frozen=True)
class Outcome:
    status: str
    summary: str | None = None
    fingerprint: str | None = None


def classify(success: bool, text: str | None, *, quiet: bool = False) -> Outcome:
    raw = text if isinstance(text, str) else ""
    if success and (quiet or is_autonomous_silence_response(raw[:8192])):
        return Outcome("quiet")
    clean = _clean(raw)
    if success:
        phrases = re.split(r"(?<=[.!?])\s+", clean.casefold())
        phrases = [phrase.strip(" .!?`*_#[]✅✓") for phrase in phrases]
        if all(not phrase or _NO_CHANGE.fullmatch(phrase) for phrase in phrases):
            return Outcome("quiet")
    summary = clean if len(clean) <= 420 else clean[:419].rstrip() + "…"
    fingerprint = hashlib.sha256(clean.encode()).hexdigest()
    return Outcome(
        "change" if success else "failure", summary or "Run failed.", fingerprint
    )
