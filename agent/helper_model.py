"""The desktop's helper model: one small model for Auto routing, project detection and prompt enhancement.

It runs only on the fork's subscription routes (a Claude seat through its CLI login, or the
ChatGPT-bound Codex route), never on a per-token API key. The choice lives in the profile config as
``auxiliary.helper.{provider, model}``; ``provider: auto`` follows availability: Haiku on the first
Claude seat with 5-hour headroom, then Luna on OpenAI while its quota is not spent.

Every call has a hard deadline and raises :class:`HelperUnavailable` on any failure, so callers
fall back to their deterministic answer.
"""
from __future__ import annotations

import concurrent.futures
import logging
import threading
import time
from contextvars import copy_context
from typing import Callable, Optional

from hermes_cli import fork_subscriptions as subscriptions

logger = logging.getLogger(__name__)

AUTO = "auto"
# Small models a route may offer, best first. Only ids the live catalog lists are used.
SMALL_MODELS = {
    "claude": ("claude-haiku-5-5", "claude-haiku-5", "claude-haiku-4-5"),
    subscriptions.OPENAI_ROUTE: ("gpt-6-luna", "gpt-6.2-luna", "gpt-6.1-luna"),
}
_LABELS = {"claude-haiku-5-5": "Haiku 5.5", "claude-haiku-5": "Haiku 5", "claude-haiku-4-5": "Haiku 4.5",
           "gpt-6-luna": "GPT-6 Luna", "gpt-6.2-luna": "GPT-6.2 Luna", "gpt-6.1-luna": "GPT-6.1 Luna"}
# The live catalog costs a CLI round trip per seat; the helper choice does not need it fresher.
_CATALOG_TTL = 600.0
_catalog_cache: dict[str, tuple[float, dict]] = {}
_runtime_cache: dict[tuple[str, str], tuple[float, dict]] = {}
_cache_lock = threading.Lock()
# Helper calls run on their own small pool so a hung route cannot hold the caller past its deadline.
_pool = concurrent.futures.ThreadPoolExecutor(max_workers=4, thread_name_prefix="helper-model")


class HelperUnavailable(RuntimeError):
    """No helper route answered in time; the caller uses its deterministic choice."""


# Tests replace this with a fake: ``backend(route, model, config, messages, max_tokens) -> str``.
_backend: Optional[Callable[..., str]] = None


def set_backend(backend: Optional[Callable[..., str]]) -> None:
    global _backend
    _backend = backend


def helper_setting(config: dict) -> tuple[str, str]:
    raw = ((config.get("auxiliary") or {}).get("helper") or {}) if isinstance(config, dict) else {}
    provider = str(raw.get("provider") or AUTO).strip() or AUTO
    return provider, str(raw.get("model") or "").strip()


def _family(route: str) -> str:
    return "claude" if route in subscriptions.CLAUDE_SEATS else route


def _catalog_key(config: dict) -> str:
    return repr(subscriptions.bindings(config))


def _read_catalog(config: dict, key: str) -> dict[str, list[str]]:
    try:
        rows = subscriptions.catalog(config).get("providers") or []
    except Exception:  # health: allow BLE001 -- an unreadable catalog offers nothing
        logger.debug("helper catalog read failed", exc_info=True)
        rows = []
    models = {row["slug"]: list(row.get("models") or []) for row in rows if row.get("slug")}
    with _cache_lock:
        _catalog_cache[key] = (time.monotonic(), models)
    return models


def _assumed_catalog(config: dict) -> dict[str, list[str]]:
    """Before the first catalog read lands: each bound route's preferred small model."""
    bound = subscriptions.bindings(config)
    if not bound.enabled:
        return {}
    rows = {route: [SMALL_MODELS["claude"][0]] for route, seat in zip(subscriptions.CLAUDE_SEATS, bound.claude) if seat}
    if bound.openai_sha256:
        rows[subscriptions.OPENAI_ROUTE] = [SMALL_MODELS[subscriptions.OPENAI_ROUTE][0]]
    return rows


def _catalog_models(config: dict, *, block: bool = True) -> dict[str, list[str]]:
    """``{route: [model ids]}`` the live catalog offers, cached. ``block=False`` never waits for the
    catalog (it costs a CLI round trip per seat): a cold cache answers with the assumed small models
    and refreshes in the background."""
    key = _catalog_key(config)
    with _cache_lock:
        cached = _catalog_cache.get(key)
    if cached and time.monotonic() - cached[0] < _CATALOG_TTL:
        return cached[1]
    if block:
        return _read_catalog(config, key)
    _pool.submit(copy_context().run, _read_catalog, config, key)
    return cached[1] if cached else _assumed_catalog(config)


def _offered(model: str, models) -> Optional[str]:
    from agent.auto_route import offered_id
    return offered_id(model, models)


def options(config: dict, quota: Optional[dict] = None) -> dict:
    """``helper.options``: the current setting, what Automatic resolves to now, and the choices."""
    provider, model = helper_setting(config)
    offered = _catalog_models(config)
    rows = [{"provider": AUTO, "model": "", "label": "Automatic (first available)"}]
    for route, models in offered.items():
        if route not in (*subscriptions.CLAUDE_SEATS, subscriptions.OPENAI_ROUTE):
            continue
        for candidate in SMALL_MODELS.get(_family(route), ()):
            found = _offered(candidate, models)
            if found:
                seat = subscriptions.LABELS.get(route if route != subscriptions.OPENAI_ROUTE else subscriptions.CODEX, route)
                rows.append({"provider": route, "model": found, "label": f"{_LABELS.get(candidate, candidate)} · {seat}"})
    chain = candidates(config, quota, offered=offered)
    effective = {"provider": chain[0][0], "model": chain[0][1]} if chain else None
    return {"current": {"provider": provider, "model": model}, "effective": effective, "options": rows}


def _headroom(quota: Optional[dict]) -> dict[str, Optional[bool]]:
    """Route -> True (fresh headroom), False (spent) or None (unknown)."""
    out: dict[str, Optional[bool]] = {}
    for row in (quota or {}).get("accounts") or ():
        key = row.get("id")
        route = subscriptions.OPENAI_ROUTE if key == subscriptions.CODEX else key
        windows = [row.get("five_hour") or {}, row.get("weekly") or {}]
        if any(w.get("status") == "known" and w.get("remaining_pct", 100) <= 2 for w in windows):
            out[route] = False
        elif (row.get("five_hour") or {}).get("status") == "known":
            out[route] = True
        else:
            out[route] = None
    return out


def candidates(config: dict, quota: Optional[dict] = None, *, offered: Optional[dict] = None) -> list[tuple[str, str]]:
    """``[(route, model)]`` to try in order. A pinned setting comes first; Automatic orders the small
    models by quota headroom (known headroom, then unknown; spent routes last)."""
    provider, model = helper_setting(config)
    offered = _catalog_models(config, block=False) if offered is None else offered
    room = _headroom(quota)
    chain: list[tuple[str, str]] = []
    if provider != AUTO and model:
        chain.append((provider, model))
    pool = []
    for route in (*subscriptions.CLAUDE_SEATS, subscriptions.OPENAI_ROUTE):
        models = offered.get(route) or []
        pick = next((found for m in SMALL_MODELS.get(_family(route), ()) if (found := _offered(m, models))), None)
        if pick:
            pool.append((route, pick))
    rank = {True: 0, None: 1, False: 2}
    pool.sort(key=lambda item: rank[room.get(item[0])])  # stable: seat order breaks ties
    chain.extend(item for item in pool if item not in chain)
    return chain


def _runtime(route: str, config: dict, model: str) -> dict:
    """``pinned_runtime`` for the helper, cached briefly: a Claude seat verifies its login with a CLI
    call that should not sit on every first turn."""
    now = time.monotonic()
    with _cache_lock:
        cached = _runtime_cache.get((route, model))
        if cached and now - cached[0] < _CATALOG_TTL:
            return cached[1]
    runtime = subscriptions.pinned_runtime(route, config, model)
    if not runtime:
        raise HelperUnavailable(f"{route} is not a subscription route")
    with _cache_lock:
        _runtime_cache[(route, model)] = (now, runtime)
    return runtime


def _call_route(route: str, model: str, config: dict, messages: list, max_tokens: int) -> str:
    if route == subscriptions.OPENAI_ROUTE:
        _runtime(route, config, model)  # verifies the ChatGPT binding before the aux router uses it
        from agent.auxiliary_client import call_llm
        response = call_llm(task="helper", provider="openai-codex", model=model, messages=messages,
                            max_tokens=max_tokens, temperature=None)
    else:
        runtime = _runtime(route, config, model)
        from providers import get_provider_profile
        profile = get_provider_profile(runtime["provider"])
        if profile is None:
            raise HelperUnavailable("Claude subscription profile is unavailable")
        client = profile.create_client(api_key=runtime["api_key"], base_url=runtime["base_url"],
                                       command=runtime.get("command"), args=list(runtime.get("args") or []))
        if client is None:
            raise HelperUnavailable("Claude subscription client could not be created")
        response = client.chat.completions.create(model=model, messages=messages, max_tokens=max_tokens)
    content = response.choices[0].message.content
    if isinstance(content, list):
        content = "".join(part.get("text", "") if isinstance(part, dict) else str(part) for part in content)
    return str(content or "")


# A route that answered "rate limited" / "limit reached" sits out this long, so every later prompt
# does not spend its deadline on a route that is out of quota.
BENCH_S = 900.0
_benched: dict[str, float] = {}


def _bench_if_limited(route: str, exc: BaseException) -> None:
    text = str(exc).lower()
    if "429" in text or "rate limit" in text or "usage limit" in text or "weekly limit" in text:
        with _cache_lock:
            _benched[route] = time.monotonic() + BENCH_S


def _is_benched(route: str) -> bool:
    with _cache_lock:
        until = _benched.get(route)
    return until is not None and until > time.monotonic()


# A helper route that has not answered after this long gets a hedge: the next route starts too and the
# first answer wins. The Claude CLI's per-call start-up makes single calls range from ~1 s to past 4 s.
HEDGE_AFTER_S = 1.5


def complete(config: dict, messages: list, *, timeout: float, max_tokens: int = 800,
             quota: Optional[dict] = None) -> tuple[str, dict]:
    """Run ``messages`` on the helper routes and return the first answer that arrives before ``timeout``
    (seconds, total). A failing route hands over to the next at once; a slow one is hedged after
    ``HEDGE_AFTER_S`` by starting the next route alongside it.

    Returns ``(text, {"provider", "model", "ms"})``; raises :class:`HelperUnavailable` otherwise."""
    started = time.monotonic()
    deadline = started + timeout
    backend = _backend or _call_route
    chain = [item for item in candidates(config, quota) if not _is_benched(item[0])]
    if not chain:
        raise HelperUnavailable("no helper model is offered on any subscription route")
    running: dict = {}
    last: Optional[BaseException] = None

    def launch():
        route, model = chain.pop(0)
        future = _pool.submit(copy_context().run, backend, route, model, config, messages, max_tokens)
        running[future] = (route, model)

    launch()
    while running:
        now = time.monotonic()
        if now >= deadline:
            break
        hedge_at = started + HEDGE_AFTER_S * len(running)
        wait = deadline - now if not chain else max(0.0, min(deadline, hedge_at) - now)
        done, _ = concurrent.futures.wait(list(running), timeout=wait, return_when=concurrent.futures.FIRST_COMPLETED)
        for future in done:
            route, model = running.pop(future)
            try:
                text = future.result()
            except Exception as exc:  # health: allow BLE001 -- any route failure tries the next route
                logger.info("helper %s/%s failed: %s", route, model, exc)
                _bench_if_limited(route, exc)
                last = exc
                continue
            for other in running:
                other.cancel()
            return text, {"provider": route, "model": model, "ms": int((time.monotonic() - started) * 1000)}
        if chain and (not running or time.monotonic() >= hedge_at):
            launch()
    for future in running:
        future.cancel()
    raise HelperUnavailable(str(last or f"helper gave no answer within {timeout:.1f}s"))


def warm(config: dict, quota: Optional[dict] = None) -> None:
    """Off the hot path, before a chat's first prompt: read the catalog and verify the first helper
    route's login (a CLI round trip), so the first prompt's helper call pays only for the model."""
    def run():
        try:
            _catalog_models(config, block=True)
            chain = candidates(config, quota)
            if chain:
                _runtime(chain[0][0], config, chain[0][1])
        except Exception:  # health: allow BLE001 -- warming is best-effort
            logger.debug("helper warm-up failed", exc_info=True)
    _pool.submit(copy_context().run, run)

