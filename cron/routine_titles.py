"""Plain titles for routines: what the routine does for the person, in a few words, sentence case.

A routine keeps its internal ``name`` (the slug the CLI and scripts use) and may carry a ``title``
and a one-line ``about``. :func:`title_for` is what every surface shows: the stored title, else the
name when it already reads as words, else a deterministic rewrite of the slug by :func:`humanize`
("qbittorrent-windscribe-port-guard" -> "Keep the qBittorrent Windscribe port open").
:func:`propose` drives ``pantheon cron titles`` (dry run by default).
"""

from __future__ import annotations

import json
import re
from pathlib import Path

TITLE_LIMIT = 60
ABOUT_LIMIT = 140

# Words with their own spelling. Lowercase keys; looked up per token.
BRANDS = {
    "qbittorrent": "qBittorrent", "windscribe": "Windscribe", "noah": "Noah", "plex": "Plex", "outyet": "OutYet",
    "gimme": "Gimme", "x": "X", "tv": "TV", "ai": "AI", "pr": "PR", "gpu": "GPU", "api": "API", "url": "URL",
    "vpn": "VPN", "github": "GitHub", "hermes": "Hermes", "pantheon": "Pantheon", "shiva": "Shiva",
    "archie": "Archie", "maya": "Maya", "ios": "iOS", "iphone": "iPhone", "macos": "macOS", "ci": "CI",
    "dns": "DNS", "ssl": "SSL", "tls": "TLS", "ssh": "SSH", "nas": "NAS", "tmdb": "TMDB", "imdb": "IMDb",
    "instagram": "Instagram", "kanban": "Kanban", "slack": "Slack", "telegram": "Telegram", "discord": "Discord",
    "gmail": "Gmail", "youtube": "YouTube", "sql": "SQL", "llm": "LLM", "rss": "RSS", "cpu": "CPU", "ram": "RAM",
    "christopher": "Christopher", "neon": "Neon", "hyperstash": "Hyper-Stash",
}
JOINED = {("hyper", "stash"): "Hyper-Stash", ("home", "assistant"): "Home Assistant", ("out", "yet"): "OutYet"}
PEOPLE = {"noah", "christopher"}
LEADING_VERBS = {
    "watch": "Watch", "check": "Check", "sync": "Sync", "refresh": "Refresh", "backup": "Back up",
    "clean": "Clean up", "cleanup": "Clean up", "send": "Send", "fetch": "Fetch", "update": "Update",
    "notify": "Notify", "import": "Import", "export": "Export", "build": "Build", "deploy": "Deploy",
    "post": "Post", "collect": "Collect", "review": "Review", "rotate": "Rotate", "prune": "Prune",
    "archive": "Archive", "renew": "Renew", "restart": "Restart", "scan": "Scan", "verify": "Verify",
    "report": "Report on", "track": "Track", "remind": "Remind me about", "summarize": "Summarize",
}
WATCHERS = {"watch", "watcher", "watchdog", "monitor", "check", "checker", "health", "probe"}
GUARDS = {"guard", "guardian", "keeper", "keepalive"}
AGENT_NOUNS = {
    "investigator": "Investigate", "collector": "Collect", "reporter": "Report on", "syncer": "Sync",
    "importer": "Import", "exporter": "Export", "cleaner": "Clean up", "notifier": "Send alerts for",
    "fetcher": "Fetch", "builder": "Build", "refresher": "Refresh", "reviewer": "Review", "writer": "Write",
}
TRAILING_VERBS = {"sync": "Sync", "backup": "Back up", "cleanup": "Clean up", "refresh": "Refresh",
                  "update": "Update", "import": "Import", "export": "Export", "audit": "Audit", "retry": "Retry",
                  "retries": "Retry", "review": "Review", "rotation": "Rotate", "prune": "Prune"}
REPORTS = {"digest": "digest", "report": "report", "summary": "summary", "brief": "briefing", "briefing": "briefing"}
_SPLIT = re.compile(r"[-_\s]+")


def is_slug(name: str | None) -> bool:
    """Reads like an identifier, not words: no spaces, and lowercase or joined by - / _."""
    text = str(name or "").strip()
    return bool(text) and " " not in text and (bool(re.search(r"[-_]", text)) or text == text.lower())


def _words(tokens: list[str]) -> list[str]:
    out, i = [], 0
    while i < len(tokens):
        pair = tuple(tokens[i:i + 2])
        if pair in JOINED:
            out.append(JOINED[pair])
            i += 2
            continue
        token = tokens[i]
        out.append(BRANDS.get(token, token))
        i += 1
    return out


def _possessive(words: list[str]) -> list[str]:
    """``Noah email`` -> ``Noah's email``."""
    out = list(words)
    for i, word in enumerate(out[:-1]):
        if word.lower() in PEOPLE:
            out[i] = word + "'s"
    return out


def _phrase(words: list[str], *, article: bool) -> str:
    words = _possessive(words)
    text = " ".join(words)
    if article and words and words[0].lower() not in PEOPLE and not words[0].endswith("'s"):
        text = "the " + text
    return text


def _sentence(text: str) -> str:
    text = " ".join(text.split())
    if not text:
        return text
    first = text.split(" ", 1)[0]
    if first in BRANDS.values() or first in JOINED.values():
        return text
    return text[0].upper() + text[1:]


def humanize(name: str) -> str:
    """Deterministic plain title for a slug-like name (non-slugs come back unchanged)."""
    if not is_slug(name):
        return " ".join(str(name or "").split())
    tokens = [token for token in _SPLIT.split(str(name).lower()) if token]
    tokens = [token for token in tokens if not re.fullmatch(r"\d+|v\d+", token)] or tokens
    if not tokens:
        return "Routine"
    head, last = tokens[0], tokens[-1]
    if last in GUARDS and len(tokens) > 1:
        obj = _words(tokens[:-1])
        if obj[-1] == "port":
            return _sentence(f"Keep {_phrase(obj, article=True)} open")
        if obj[-1] == "disk":
            return _sentence(f"Keep {_phrase(obj, article=True)} from filling up")
        return _sentence(f"Keep {_phrase(obj, article=True)} healthy")
    if last in WATCHERS and len(tokens) > 1:
        rest = tokens[:-1]
        if rest[-1] == "backup":
            return _sentence(f"Check {_phrase(_words(rest[:-1]) + ['backup'], article=True)}")
        return _sentence(f"Watch {_phrase(_words(rest), article=not rest[0] in LEADING_VERBS)}")
    if last in AGENT_NOUNS and len(tokens) > 1:
        return _sentence(f"{AGENT_NOUNS[last]} {_phrase(_words(tokens[:-1]), article=True)}")
    if last in REPORTS and len(tokens) > 1:
        return _sentence(f"Send {_phrase(_words(tokens[:-1]) + [REPORTS[last]], article=True)}")
    if last in TRAILING_VERBS and len(tokens) > 1:
        return _sentence(f"{TRAILING_VERBS[last]} {_phrase(_words(tokens[:-1]), article=False)}")
    if head in LEADING_VERBS and len(tokens) > 1:
        return _sentence(f"{LEADING_VERBS[head]} {_phrase(_words(tokens[1:]), article=False)}")
    return _sentence(" ".join(_possessive(_words(tokens))))


_SCRIPT_ONLY = re.compile(r"\s*(?:[—–-]+\s*|\(\s*)?script[- ]only\s*\)?\s*$", re.IGNORECASE)
_ARROW = re.compile(r"\s*(?:→|->|=>)\s*")
_DASH = re.compile(r"\s+[—–]\s+")


def tidy(name: str) -> str:
    """Light rewrite of a name that is already words: ``X bookmarks → collector`` -> ``Collect X
    bookmarks``; a leading slug before a dash and a trailing "script only" are dropped."""
    text = _SCRIPT_ONLY.sub("", " ".join(str(name or "").split())).strip()
    parts = _DASH.split(text, maxsplit=1)
    if len(parts) == 2 and is_slug(parts[0]) and re.search(r"\d|[-_]", parts[0]):
        text = parts[1]
    arrow = _ARROW.split(text, maxsplit=1)
    if len(arrow) == 2 and arrow[0] and arrow[1]:
        source, target = arrow
        noun = target.strip().lower()
        if noun in AGENT_NOUNS:
            text = f"{AGENT_NOUNS[noun]} {source}"
        else:
            text = f"Send {source} to {target}"
    return _sentence(text)


def clean(title: str | None) -> str | None:
    text = " ".join(str(title or "").split())[:TITLE_LIMIT].strip()
    return _sentence(text) if text else None


def title_for(job: dict) -> str:
    """What every surface shows for this routine."""
    stored = clean(job.get("title"))
    if stored:
        return stored
    name = str(job.get("name") or "").strip()
    return (humanize(name) if is_slug(name) else tidy(name))[:120] or "Routine"


def about_for(job: dict) -> str | None:
    text = " ".join(str(job.get("about") or "").split())
    return text[:ABOUT_LIMIT] or None


# -- proposals ---------------------------------------------------------------------------------------

def _ai_title(job: dict) -> str | None:
    """One title from the auxiliary title model (the one that already names chats), or None."""
    from agent.auxiliary_client import call_llm

    context = {"name": job.get("name"), "script": job.get("script"), "schedule": job.get("schedule_display"),
               "prompt": str(job.get("prompt") or "")[:1200]}
    response = call_llm("title_generation", timeout=20, max_tokens=40, messages=[
        {"role": "system", "content": "Name a scheduled routine for its owner: what it does for him, 2 to 7 "
         "words, sentence case, plain words, no ids, no file names, no punctuation at the end. Examples: "
         "'Keep the qBittorrent port open', 'Check the Hyper-Stash backup'. Reply with the title only."},
        {"role": "user", "content": json.dumps(context)},
    ])
    choices = getattr(response, "choices", None) or ()
    content = getattr(getattr(choices[0], "message", None), "content", None) if choices else None
    title = clean(str(content or "").strip().strip("\"'.")) if content else None
    from cron import plain_notice

    return title if title and plain_notice.is_plain(title, "Open it.") else None


def propose(jobs: list[dict], *, reviewed: dict | None = None, ai: bool = False) -> list[dict]:
    """``[{id, name, current, proposed, source}]`` for every routine (``reviewed``: id or name -> title)."""
    rows = []
    for job in jobs:
        if job.get("repair_of"):
            continue
        current = clean(job.get("title"))
        proposed, source = None, None
        about = None
        for key in (job["id"], job.get("name")):
            if reviewed and key in reviewed:
                entry = reviewed[key]
                entry = entry if isinstance(entry, dict) else {"title": entry}
                proposed, source = clean(entry["title"]), "reviewed"
                about = " ".join(str(entry.get("about") or "").split())[:ABOUT_LIMIT] or None
                break
        if proposed is None and ai:
            try:
                proposed, source = _ai_title(job), "model"
            except Exception:  # health: allow BLE001 -- the humaniser is the fallback
                proposed = None
        if proposed is None:
            proposed, source = title_for(dict(job, title=None)), "derived"
        rows.append({"id": job["id"], "name": job.get("name"), "current": current, "proposed": proposed,
                     "about": about, "source": source})
    return rows


def load_reviewed(path: Path) -> dict:
    """``{id or name: title}`` or ``{id or name: {"title": ..., "about": ...}}``."""
    data = json.loads(path.read_text(encoding="utf-8-sig"))
    if not isinstance(data, dict) or not all(
            isinstance(value, str) or (isinstance(value, dict) and isinstance(value.get("title"), str))
            for value in data.values()):
        raise ValueError("The titles file must map routine ids or names to a title (or {title, about}).")
    return data
