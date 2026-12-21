"""Which Claude subscription seat can run which model: the one answer every seat choice asks.

Seat catalogs come from live discovery, and every seat lists every Claude model, including the ones
its plan refuses (Fable on a seat without usage credits answers ``credits_required``). So the
catalog alone cannot say where a model runs. This module keeps a learned map of refusals: when a
provider rejects a model on a seat, :func:`record_refusal` writes (seat, model) with an expiry, and
:func:`can_run` / :func:`seat_for` never choose that seat for that model until it expires. Nothing is
hard-coded per model: a plan that later gains the model is tried again once the entry expires.

The map lives in the profile home, so the gateway, a managed worker and the catalog read one truth.
"""
from __future__ import annotations

import logging
import re
import time
from pathlib import Path
from threading import Lock
from typing import Iterable, NamedTuple, Optional

from hermes_constants import get_hermes_home
from utils.files import atomic_json_write, read_json_or_empty

logger = logging.getLogger(__name__)

#: How long a learned refusal holds. Plans change (credits are bought, a seat is upgraded), and a
#: stale entry only costs one automatically retried request on that seat.
REFUSAL_TTL_S = 3 * 24 * 3600
_LOCK = Lock()


class SeatChoice(NamedTuple):
    seat: str
    switched: bool  # True when ``seat`` differs from the seat the caller asked for


def base_model(model: str) -> str:
    """``claude-fable-5-2[1m]`` -> ``claude-fable-5-2``: a plan grants a model, not a context variant."""
    return re.sub(r"\[[^\]]*\]$", "", str(model or "").strip())


def _path() -> Path:
    return Path(get_hermes_home()) / "fork_subscriptions" / "seat_refusals.json"


def refusals(now: Optional[float] = None) -> dict[str, dict[str, float]]:
    """``{seat: {base model: until}}`` for refusals still in force."""
    now = time.time() if now is None else now
    out: dict[str, dict[str, float]] = {}
    for seat, models in read_json_or_empty(_path()).items():
        if not isinstance(models, dict):
            continue
        live = {str(m): float(u) for m, u in models.items()
                if isinstance(u, (int, float)) and not isinstance(u, bool) and u > now}
        if live:
            out[str(seat)] = live
    return out


def record_refusal(seat: str, model: str, *, now: Optional[float] = None, ttl: float = REFUSAL_TTL_S) -> None:
    """Remember that ``seat``'s plan refused ``model``. Never raises: learning must not fail a turn."""
    now = time.time() if now is None else now
    key = base_model(model)
    if not seat or not key:
        return
    try:
        with _LOCK:
            current = refusals(now)
            current.setdefault(seat, {})[key] = now + ttl
            path = _path()
            path.parent.mkdir(parents=True, exist_ok=True)
            atomic_json_write(path, current)
    except OSError:
        logger.warning("could not record that %s refused %s", seat, key, exc_info=True)


def unavailable_models(seat: str, models: Iterable[str], *, now: Optional[float] = None) -> list[str]:
    """The ids in ``models`` (a seat's catalog) that ``seat`` is known not to run."""
    refused = refusals(now).get(seat, {})
    return [m for m in models if base_model(m) in refused]


def _offers(models: Optional[Iterable[str]], model: str) -> bool:
    if models is None:
        return True  # catalog unknown: never refuse on a guess
    key = base_model(model)
    return any(base_model(m) == key for m in models)


def _catalog(config: dict) -> Optional[dict[str, list[str]]]:
    from hermes_cli import fork_subscriptions as subscriptions
    try:
        snapshot = subscriptions._cached_catalog(subscriptions.bindings(config), refresh=False, non_blocking=True)
    except Exception:  # health: allow BLE001 -- an unreadable catalog leaves the seat choice to the learned map
        logger.debug("seat catalog unavailable", exc_info=True)
        return None
    return None if snapshot is None else dict(snapshot.models)


def can_run(seat: str, model: str, *, catalog: Optional[dict] = None, now: Optional[float] = None) -> bool:
    """Whether ``seat`` may be chosen for ``model``: its catalog offers the model (or is unknown) and
    the seat has not refused it recently."""
    if catalog is not None and seat in catalog and not _offers(catalog.get(seat), model):
        return False
    return base_model(model) not in refusals(now).get(seat, {})


def capable_seats(config: dict, model: str, *, exclude: Iterable[str] = (), now: Optional[float] = None) -> list[str]:
    """Bound seats that can run ``model``, in seat order."""
    from hermes_cli import fork_subscriptions as subscriptions
    bound = subscriptions.bindings(config)
    catalog = _catalog(config)
    skip = set(exclude)
    return [seat for seat, binding in zip(subscriptions.CLAUDE_SEATS, bound.claude)
            if binding is not None and seat not in skip and can_run(seat, model, catalog=catalog, now=now)]


def _rank(config: dict, seats: list[str]) -> list[str]:
    """``seats`` by quota: not spent first, then the most known headroom, then seat order (Max first)."""
    from hermes_cli import fork_subscriptions as subscriptions
    try:
        rows = {row.get("id"): row for row in subscriptions.summary(config).get("accounts") or ()}
    except Exception:  # health: allow BLE001 -- no reading keeps seat order
        rows = {}

    def key(seat: str):
        row = rows.get(seat) or {}
        spent = subscriptions._spent(row, "five_hour") or subscriptions._spent(row, "weekly")
        known = [w["remaining_pct"] for w in (row.get("five_hour") or {}, row.get("weekly") or {})
                 if w.get("status") == "known" and isinstance(w.get("remaining_pct"), (int, float))]
        return (spent, -(min(known) if known else -1), seats.index(seat))
    return sorted(seats, key=key)


def seat_for(config: dict, model: str, current: Optional[str], *, exclude: Iterable[str] = (),
             now: Optional[float] = None) -> Optional[SeatChoice]:
    """The seat ``model`` should run on, starting from ``current``.

    ``current`` stays when it can run the model (no needless move, the cached prefix stays warm).
    Otherwise the best capable seat by quota. None when ``current`` is not a Claude seat (other
    routes keep their own rules) or no seat can run the model."""
    from hermes_cli import fork_subscriptions as subscriptions
    if current not in subscriptions.CLAUDE_SEATS:
        return None
    skip = set(exclude)
    if current not in skip and can_run(current, model, catalog=_catalog(config), now=now):
        return SeatChoice(current, False)
    seats = capable_seats(config, model, exclude=skip | {current}, now=now)
    if not seats:
        return None
    return SeatChoice(_rank(config, seats)[0], True)


def model_name(model: str) -> str:
    """``claude-fable-5-2[1m]`` -> ``Fable 5.2``: the name Christopher reads."""
    words: list[str] = []
    for word in base_model(model).split("/")[-1].removeprefix("claude-").split("-"):
        if len(word) == 8 and word.isdigit():
            continue  # a dated snapshot id names the same model
        if word.isdigit() and words and all(p.isdigit() for p in words[-1].split(".")) and words[-1].count(".") < 2:
            words[-1] += "." + word
        elif word:
            words.append(word.capitalize() if not word.isdigit() else word)
    return " ".join(words) or str(model)


def seat_label(seat: str) -> str:
    from hermes_cli.fork_subscriptions import LABELS
    return LABELS.get(seat, seat)


def switch_note(seat: str, model: str) -> str:
    """The one quiet line a seat switch shows: ``Switched to Claude Max for Fable 5.2``."""
    return f"Switched to {seat_label(seat)} for {model_name(model)}"


def no_seat_note(model: str) -> str:
    """One sentence when no subscription can run the model, with the closest choice."""
    return (f"None of your Claude subscriptions can run {model_name(model)} right now. "
            "Opus 5.5 runs on all of them.")
