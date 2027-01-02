"""Auto mode's first-prompt assessment: which tier of work a new chat is, and which project it belongs to.

One helper-model call answers both (``assess``). ``pick_route`` turns the tier into a model and
effort on the seat ``fork_subscriptions.auto_pick`` chose by quota, using only models the live
catalog offers there. Anything that fails leaves the caller with today's deterministic pick.
"""
from __future__ import annotations

import json
import logging
import os
import re
from dataclasses import dataclass
from pathlib import Path
from typing import Iterable, Optional

from hermes_cli import fork_subscriptions as subscriptions

logger = logging.getLogger(__name__)

# Tier -> (Claude seat model, effort) and (OpenAI route model, effort).
# Sources (December 2026): Anthropic "Choosing the right model"
#   https://platform.claude.com/docs/en/about-claude/models/choosing-a-model
# Anthropic "Effort" https://platform.claude.com/docs/en/build-with-claude/effort
# OpenAI "Model selection" https://platform.openai.com/docs/guides/model-selection
# Opus is the default (medium effort is its default); Sonnet for quick, well-defined work; Fable only
# where Opus at high effort falls short, since it drains a subscription window several times faster.
# OpenAI: Sol medium for bugs and features, Astra at higher effort for open-ended work, Terra for
# visual and computer use. ``lower`` is where a tier falls when its model is not offered on the route.
TIERS: dict[str, dict] = {
    "quick":    {"claude": ("claude-sonnet-5-6", "medium"), "openai": ("gpt-6.2-sol", "low"),     "lower": None},
    "everyday": {"claude": ("claude-opus-5-6", "medium"),   "openai": ("gpt-6.2-sol", "medium"),  "lower": "quick"},
    "visual":   {"claude": ("claude-opus-5-6", "medium"),   "openai": ("gpt-6.1-terra", "medium"), "lower": "everyday"},
    "design":   {"claude": ("claude-opus-5-6", "medium"),   "openai": ("gpt-6.2-astra", "medium"), "lower": "everyday"},
    "hard":     {"claude": ("claude-opus-5-6", "high"),     "openai": ("gpt-6.2-astra", "medium"), "lower": "everyday"},
    "frontier": {"claude": ("claude-fable-5-2", "high"),    "openai": ("gpt-6.2-astra", "xhigh"),  "lower": "hard"},
}

# Same tier, previous release: offered when a seat's Claude Code is too old for the tier's model
# (Opus/Sonnet 5.6 need Claude Code 2.1.354+).
PREDECESSORS = {"claude-opus-5-6": "claude-opus-5-5", "claude-sonnet-5-6": "claude-sonnet-5-5"}

HELPER_TIMEOUT_S = 3.5
_MESSAGE_LIMIT = 4000

SYSTEM_PROMPT = """\
You set up a new chat in Pantheon, a desktop AI agent, from the first message the user sends. Your \
answer decides two things before the agent starts, and nobody waits on anything else, so answer \
directly.

The model tier. The chat keeps one model for its whole life unless the user switches by hand, so \
pick the tier that fits the work the message starts:
- quick: conversation, a factual question, a lookup, a one-line edit, a status check.
- everyday: scoped coding (a bug, a small feature), drafting a document, routine multi-step tool \
work, life admin.
- visual: the work is mainly reading screenshots or charts, or driving a browser or desktop.
- design: UI/UX design and visual polish.
- hard: multi-file features, architecture, a bug that already resisted an attempt, research \
synthesis, long unattended runs.
- frontier: open-ended problems a strong model at high effort would likely still fall short on. It \
uses several times more of the user's subscription, so it is for the rare request that needs it.
Between two tiers the lower one is usually right: the agent can still take on harder work, and the \
user can switch models.

The project. The user groups chats into projects: something they work on again and again, such as \
an app, a repo, a product, or a recurring part of life like workouts or finances. A project only \
labels the chat and gives the agent the project's saved instructions. Say which existing project \
this chat belongs to, or propose a new one when the message is clearly about something the user \
works on repeatedly: it names one of their repos, or it keeps coming up in their recent chat titles. \
A one-off topic gets no project, and when the evidence is thin the answer is none. A new project is \
only for something the message names; its name is as short as possible, usually the app's or area's \
own name.

Reply with one JSON object and nothing else:
{"tier": "<tier>", "reason": "<at most 8 words, shown to the user as a tooltip>", \
"project": {"match": "existing" | "new" | "none", "name": "<project name or empty>"}}"""


@dataclass(frozen=True)
class Assessment:
    tier: Optional[str]
    reason: str
    project_match: str  # existing | new | none
    project_name: str
    helper: dict


@dataclass(frozen=True)
class RouteChoice:
    provider: str
    model: str
    effort: str
    tier: Optional[str]
    reason: str


_THREAD_BRIEF_LIMIT = 8192
_THREAD_DESIGN = re.compile(
    r'\b(?:ui/ux|ui design|ux design|visual (?:design|polish|hierarchy)|wireframes?|mockups?|'
    r'(?:design|redesign|polish)\b[^\n.!?]{0,60}\b(?:ui|ux|layout|screen|interface|dashboard|app)|'
    r'(?:animation|responsive layout|design system))\b', re.IGNORECASE)
_THREAD_HARD = re.compile(
    r'\b(?:race condition|deadlock|concurrency|state machine|cross[- ](?:cutting|platform|service)|'
    r'architecture|migration|security boundary|root[- ]cause|redesign|multi[- ](?:file|service)|'
    r'diagnose|investigate|(?:find|figure out|determine|explain) why|(?:test|benchmark) harness|'
    r'new (?:backend|engine|protocol|pipeline|integration|feature))\b', re.IGNORECASE)
_THREAD_GOAL = re.compile(
    r'^[ \t]*(?:#{1,6}[ \t]+)?(?:\*\*)?(?:goal|task|objective)\b(?:\*\*)?(?:[ \t]*:[ \t]*|[ \t]*\n+)[ \t]*'
    r'\n*[ \t]*(\S[^\n]*)', re.IGNORECASE | re.MULTILINE)
_THREAD_ROUTINE = re.compile(
    r'^[ \t]*(?:[-*][ \t]+|\d+[.)][ \t]+|#{1,6}[ \t]+)?(?:'
    r'(?:check|verify|confirm|look up|look at|find|list|count|report|measure|fetch|show|summarize)\s+\S.{7,}|'
    r'(?:run|rerun|re-run)\s+(?:the\s+)?(?:\S+\s+){0,3}(?:check|test|build|lint|benchmark|script)s?\b|'
    r'(?:fix|change|update|remove|rename|correct|replace|add)\b[^\n.!?]{0,72}\b'
    r'(?:typo|spelling|label|copy|wording|comment|link|version number|one[- ]line)\b|'
    r'(?:in\s+`[^`\n]{1,80}`\s*,\s*)?(?:fix|patch|change|update)\b[^\n]{0,100}\b'
    r'(?:off[- ]by[- ]one|wrong default|missing import|wrong field name|single[- ]file)\b)', re.IGNORECASE | re.MULTILINE)
_THREAD_WORK = re.compile(r'^[ \t]*(?:[-*][ \t]+|\d+[.)][ \t]+)?(?:implement|build|ship|investigate|'
                          r'refactor|rewrite|deploy|migrate|design|redesign)\b[ \t]+\S', re.IGNORECASE | re.MULTILINE)
_THREAD_FOLLOWUP_WORK = re.compile(
    r'(?:^|[.!?;:]\s*|\b(?:and|then|also|next|finally)\s+)'
    r'(?=[ \t]*(?:[-*][ \t]+|\d+[.)][ \t]+)?(?:then\s+|also\s+)?'
    r'((?:add|implement|build|ship|change|update|fix|patch|rewrite|refactor|remove|replace|deploy|migrate|design|'
    r'create|introduce|modify|extend|wire|enable|disable|integrate|write|delete|rename|correct)\s+[^\n.!?;]+))',
    re.IGNORECASE | re.MULTILINE,
)


def assess_thread(brief: str) -> tuple[str, str]:
    """Classify the bounded, already-written brief locally; no inference, I/O or quota cost.

    Routine is an explicit lookup/check, known command, or mechanical edit, not an open-ended
    implementation. Unclear, empty or oversized briefs go to Opus rather than waiting for a helper.
    """
    if not isinstance(brief, str) or not brief or len(brief) > _THREAD_BRIEF_LIMIT:
        return 'hard', 'No bounded brief; defaulted to Opus'
    if _THREAD_DESIGN.search(brief):
        return 'design', 'UI design or visual polish'
    if _THREAD_HARD.search(brief) or _THREAD_WORK.search(brief):
        return 'hard', 'Complex work or implementation'
    # A QA bullet near the end of a large assignment isn't its main task.
    goal = _THREAD_GOAL.search(brief)
    if any(not _THREAD_ROUTINE.match(action[1]) for action in _THREAD_FOLLOWUP_WORK.finditer(brief)):
        return 'hard', 'Complex work or implementation'
    if _THREAD_ROUTINE.match(goal[1] if goal else brief.lstrip()):
        return 'quick', 'Scoped check, lookup or mechanical edit'
    return 'hard', 'Scope unclear; defaulted to Opus'


def base_id(model: str) -> str:
    """``claude-sonnet-5-5[1m]`` -> ``claude-sonnet-5-5``: a bracketed suffix names a variant
    (context window) of the same model."""
    return re.sub(r"\[[^\]]*\]$", "", model or "")


def offered_id(model: str, models: Iterable[str]) -> Optional[str]:
    """The catalog's id for ``model``: the exact id, else a bracketed variant of it."""
    models = list(models or ())
    if model in models:
        return model
    return next((m for m in models if base_id(m) == model), None)


def named_id(text: str, models: Iterable[str]) -> Optional[str]:
    """The catalog's id for a model the way a person says it: "Opus 5.6", "opus", "gpt 5.6 sol".

    Every word must be in the id and the numbers must open its version, so "Opus 6" never lands on
    ``claude-opus-5-6``. Without a number the newest one that fits wins."""
    models = list(models or ())
    if exact := offered_id(text, models):
        return exact

    def parts(name):
        found = re.findall(r"[a-z]+|\d+", name.lower())
        return {item for item in found if item.isalpha()}, [int(item) for item in found if item.isdigit()]

    words, version = parts(text)
    fits = [(model, *parts(base_id(model))) for model in models]
    fits = [(model, names, numbers) for model, names, numbers in fits
            if words and words <= names and numbers[:len(version)] == version]
    if not fits:
        return None
    fewest = min(len(names) for _, names, _ in fits)
    fits = [(model, numbers) for model, names, numbers in fits if len(names) == fewest]
    return (min(fits, key=lambda fit: len(fit[1])) if version else max(fits, key=lambda fit: fit[1]))[0]


def _family(route: str) -> Optional[str]:
    if route in subscriptions.CLAUDE_SEATS:
        return "claude"
    if route == subscriptions.OPENAI_ROUTE:
        return "openai"
    return None


def pick_route(tier: Optional[str], seat: tuple[str, str, str], offered: dict[str, list[str]],
               reason: str = "") -> RouteChoice:
    """The tier's model and effort on ``seat``'s route (``auto_pick``'s answer), descending to the
    nearest lower tier the route's catalog offers. An unknown tier or route keeps ``seat`` as is."""
    route, model, effort = seat
    family = _family(route)
    models = offered.get(route)
    current = tier if tier in TIERS else None
    while current and family:
        candidate, candidate_effort = TIERS[current][family]
        # A route whose catalog is unknown keeps the deterministic pick: never guess an id. The
        # session's current pin stays when it already is this model (no needless route change).
        # A seat whose Claude Code predates the tier's model still serves the tier on its predecessor.
        for name in (candidate, PREDECESSORS.get(candidate)):
            found = name and (model if base_id(model) == name and model in (models or ()) else offered_id(name, models or ()))
            if models and found:
                return RouteChoice(route, found, candidate_effort, current, reason)
        current = TIERS[current]["lower"]
    return RouteChoice(route, model, effort, None, "")


def build_user_prompt(message: str, *, projects: Iterable[dict], repos: Iterable[str], titles: Iterable[str]) -> str:
    project_lines = [f"- {p['name']}" + (f" (also called {', '.join(p['aliases'])})" if p.get("aliases") else "")
                     + (f": {p['instructions'][:160]}" if p.get("instructions") else "")
                     for p in projects]
    text = message if len(message) <= _MESSAGE_LIMIT else message[:_MESSAGE_LIMIT] + " …"
    return "\n".join([
        "Existing projects:", *(project_lines or ["(none yet)"]), "",
        "Repos in the user's dev folders: " + (", ".join(repos) or "(none found)"), "",
        "Recent chat titles:", *([f"- {t}" for t in titles] or ["(none)"]), "",
        "First message of the new chat:", "<message>", text, "</message>",
    ])


def parse(raw: str) -> Optional[dict]:
    match = re.search(r"\{.*\}", raw or "", re.DOTALL)
    if not match:
        return None
    try:
        data = json.loads(match.group(0))
    except ValueError:
        return None
    return data if isinstance(data, dict) else None


def assess(config: dict, message: str, *, projects: list[dict], repos: list[str], titles: list[str],
           quota: Optional[dict] = None, timeout: Optional[float] = None) -> Optional[Assessment]:
    """One helper call for tier and project; None when the helper is unavailable or answers nonsense."""
    from agent import helper_model
    messages = [{"role": "system", "content": SYSTEM_PROMPT},
                {"role": "user", "content": build_user_prompt(message, projects=projects, repos=repos, titles=titles)}]
    try:
        raw, meta = helper_model.complete(config, messages, timeout=timeout or HELPER_TIMEOUT_S, max_tokens=200,
                                          quota=quota)
    except helper_model.HelperUnavailable:
        return None
    data = parse(raw)
    if data is None:
        logger.info("auto route: the helper answered without a JSON verdict (%d chars)", len(raw or ""))
        return None
    tier = data.get("tier") if data.get("tier") in TIERS else None
    project = data.get("project")
    if not isinstance(project, dict):
        project = {}
    match = str(project.get("match") or "")
    if match not in ("existing", "new", "none"):
        match = "none"
    name = " ".join(str(project.get("name") or "").split())[:40]
    reason = " ".join(str(data.get("reason") or "").split())[:80]
    return Assessment(tier, reason, match if name else "none", name, meta)


# ── project evidence ──────────────────────────────────────────────────────────────────────────

_DEV_FOLDERS = ("GitHub", "github", "src", "code", "Projects", "dev")


def dev_repos(config: dict, cached: Iterable[str] = (), limit: int = 200) -> list[str]:
    """Repo names in the user's dev folders: the desktop scan cache, the configured scan roots and the
    usual top-level dev folders (one level deep, a ``.git`` entry marks a repo)."""
    names = [os.path.basename(str(root).rstrip("/\\")) for root in cached if root]
    roots = list((config.get("desktop") or {}).get("repo_scan_roots") or [])
    home = Path.home()
    roots += [str(home / name) for name in _DEV_FOLDERS]
    for root in roots:
        path = Path(os.path.expanduser(str(root)))
        try:
            entries = sorted(path.iterdir()) if path.is_dir() else []
        except OSError:
            continue
        names += [entry.name for entry in entries if (entry / ".git").exists()]
    seen: dict[str, None] = {}
    for name in names:
        if name and not name.startswith(".") and name.casefold() not in {n.casefold() for n in seen}:
            seen[name] = None
    return list(seen)[:limit]


def _norm(text: str) -> str:
    return re.sub(r"[^a-z0-9]+", "", str(text).casefold())


def is_frequent(name: str, *, repos: Iterable[str], titles: Iterable[str]) -> bool:
    """The evidence a new project needs: it is a repo in the dev folders, or it recurs (twice or more)
    in recent chat titles."""
    key = _norm(name)
    if len(key) < 2:
        return False
    if any(_norm(repo) == key for repo in repos):
        return True
    return sum(1 for title in titles if key in _norm(title)) >= 2


def named_in(name: str, message: str) -> bool:
    """Whether the message itself names ``name`` (case, spacing and punctuation aside)."""
    key = _norm(name)
    return len(key) >= 2 and key in _norm(message)


def canonical_name(name: str, repos: Iterable[str]) -> str:
    """The repo's own spelling when the proposed name is a repo, else the proposal."""
    key = _norm(name)
    return next((repo for repo in repos if _norm(repo) == key), name)
