"""The `deliverable` tool: declare and update a chat's measurable or visible outcome.

The tool keeps no state. Every call is one update in the transcript, and Hermes Desktop folds a chat's calls into its
Deliverables panel (upstream's Electron client, apps/desktop/src/lib/deliverables.ts upstream). Checking here is
only so the model hears about a bad call while it can still fix it; the ack is tiny because the arguments already
carry the data.
"""

from __future__ import annotations

import json
import math
import os
import re
from typing import Any

TOOLSET = "hermes_deliverables"
NAME = "deliverable"

MAX_ID = 64
MAX_DOMAIN = 48
MAX_LABEL = 60
MAX_UNIT = 16
MAX_CAPTION = 140
MAX_STATS = 8
MAX_IMAGE = 2048

STATUSES = ("active", "done")
# Which way is better. "down"/"up" are accepted for models that think in directions.
BETTER = {"lower": "lower", "higher": "higher", "down": "lower", "up": "higher"}

_NUMBER_RE = re.compile(r"^[+-]?(?:\d+(?:[,_]\d{3})*|\d*)(?:\.\d+)?$")

DESCRIPTION = (
    "Live progress of a measurable or visible outcome, shown beside the chat. "
    "When a request has an outcome you can count or see (tests removed, lines of code, FPS, a page being built), "
    "call this early with the starting value, then again after each meaningful step; Hermes Desktop draws each id "
    "as a widget grouped by domain, with its history. A metric takes value (the first value is the baseline), plus "
    "unit, target and better; several numbers at once go in stats; a screenshot goes in image (an absolute path or "
    "a URL, a new file each time). Send status done when it is finished. Keep id and domain the same on every update."
)

SCHEMA: dict[str, Any] = {
    "name": NAME,
    "description": DESCRIPTION,
    "parameters": {
        "type": "object",
        "properties": {
            "id": {"type": "string", "description": "Stable id for this deliverable, e.g. \"tests\"."},
            "domain": {"type": "string", "description": "Short group label, e.g. \"Pantheon tests\" or \"Gimme\"."},
            "label": {"type": "string", "description": "What is measured or shown, e.g. \"Tests\"."},
            "value": {"type": "number", "description": "The metric's current value."},
            "unit": {"type": "string", "description": "Unit after the number, e.g. \"ms\"."},
            "baseline": {"type": "number", "description": "Starting value, if not the first value sent."},
            "target": {"type": "number", "description": "The value you are aiming for."},
            "better": {"type": "string", "enum": ["lower", "higher"], "description": "Which way is better."},
            "stats": {
                "type": "array",
                "description": "Several named numbers updated together, e.g. avg FPS, 1% low, hitches.",
                "items": {
                    "type": "object",
                    "properties": {
                        "name": {"type": "string"},
                        "value": {"type": "number"},
                        "unit": {"type": "string"},
                        "better": {"type": "string", "enum": ["lower", "higher"]},
                    },
                    "required": ["name", "value"],
                },
            },
            "image": {"type": "string", "description": "Absolute path or URL of a screenshot of the work so far."},
            "caption": {"type": "string", "description": "One line about this image."},
            "status": {"type": "string", "enum": list(STATUSES), "description": "done once it is finished."},
        },
        "required": ["id", "domain"],
    },
}

# Only the Desktop app (and the browser-hosted Webapp, which is the same renderer) draws the panel.
DRAWING_PLATFORMS = frozenset({"desktop", "local", "webapp"})

TEXT_RULE = "This chat surface can't show deliverables, so don't call the deliverable tool."

# On a drawing surface the tool is usually deferred behind tool_search, where the model sees one clipped line. This
# says when to reach for it, so a countable or visible outcome is published without the user asking.
DESKTOP_RULE = (
    "When a request has an outcome you can count or see (tests, lines of code, FPS, a page being built), publish it "
    "with the deliverable tool: first the baseline, then after each step."
)


def prompt_rule(session: dict) -> str:
    """When to publish on a surface that draws the panel; a one-line "don't call it" everywhere else.

    {"platform": "desktop"} → DESKTOP_RULE;  {"platform": "telegram"} → TEXT_RULE;  {} → TEXT_RULE
    """
    platform = str(session.get("platform") or "").strip().lower()
    return DESKTOP_RULE if platform in DRAWING_PLATFORMS else TEXT_RULE


class DeliverableError(ValueError):
    """A call the model should fix; the message is what it reads."""


def _text(params: dict, key: str, limit: int, *, required: bool = False) -> str | None:
    raw = params.get(key)
    if raw is None or raw == "":
        if required:
            raise DeliverableError(f"{key} is required")
        return None
    if isinstance(raw, bool) or not isinstance(raw, (str, int, float)):
        raise DeliverableError(f"{key} must be text")
    value = " ".join(str(raw).split())
    if not value:
        if required:
            raise DeliverableError(f"{key} is required")
        return None
    if len(value) > limit:
        raise DeliverableError(f"{key} must be at most {limit} characters")
    return value


def number(raw: Any, key: str) -> float | int:
    """A finite number from a JSON number or a numeric string ("1,240" → 1240). Booleans are not numbers."""
    if raw is None or isinstance(raw, bool):
        raise DeliverableError(f"{key} must be a number")
    if isinstance(raw, str):
        text = raw.strip()
        if not text or not _NUMBER_RE.match(text) or text in {"+", "-", "."}:
            raise DeliverableError(f"{key} must be a number")
        raw = float(text.replace(",", "").replace("_", ""))
    if not isinstance(raw, (int, float)) or not math.isfinite(raw):
        raise DeliverableError(f"{key} must be a finite number")
    return int(raw) if isinstance(raw, float) and raw.is_integer() and abs(raw) < 2**53 else raw


def _better(raw: Any, key: str) -> str | None:
    if raw is None or raw == "":
        return None
    better = BETTER.get(str(raw).strip().lower())
    if better is None:
        raise DeliverableError(f'{key} must be "lower" or "higher"')
    return better


def _stats(raw: Any) -> list[dict]:
    if not isinstance(raw, list) or not raw:
        raise DeliverableError("stats must be a non-empty list of {name, value}")
    if len(raw) > MAX_STATS:
        raise DeliverableError(f"stats takes at most {MAX_STATS} entries")
    out, seen = [], set()
    for index, item in enumerate(raw):
        where = f"stats[{index}]"
        if not isinstance(item, dict):
            raise DeliverableError(f"{where} must be an object with name and value")
        name = _text(item, "name", MAX_LABEL, required=True)
        if name in seen:
            raise DeliverableError(f"{where}.name repeats {name!r}")
        seen.add(name)
        stat = {"name": name, "value": number(item.get("value"), f"{where}.value")}
        if unit := _text(item, "unit", MAX_UNIT):
            stat["unit"] = unit
        if better := _better(item.get("better"), f"{where}.better"):
            stat["better"] = better
        out.append(stat)
    return out


def _image(raw: Any) -> str:
    if not isinstance(raw, str) or not raw.strip():
        raise DeliverableError("image must be an absolute path or an http(s) URL")
    image = raw.strip()
    if len(image) > MAX_IMAGE:
        raise DeliverableError(f"image must be at most {MAX_IMAGE} characters")
    if re.match(r"^https?://", image, re.IGNORECASE):
        return image
    if image.startswith("data:"):
        raise DeliverableError("image must be a file path or URL, not inline data: save it to a file first")
    path = image.removeprefix("file://")
    path = os.path.expanduser(path)
    if not os.path.isabs(path):
        raise DeliverableError("image must be an absolute path or an http(s) URL")
    if not os.path.isfile(path):
        raise DeliverableError(f"image file not found: {path}")
    return image


def parse(params: Any) -> dict:
    """The checked update for one call, or DeliverableError naming the first thing to fix."""
    if isinstance(params, str):
        try:
            params = json.loads(params)
        except ValueError as exc:
            raise DeliverableError("arguments must be a JSON object") from exc
    if not isinstance(params, dict):
        raise DeliverableError("arguments must be a JSON object")

    update: dict[str, Any] = {
        "id": _text(params, "id", MAX_ID, required=True),
        "domain": _text(params, "domain", MAX_DOMAIN, required=True),
    }
    for key, limit in (("label", MAX_LABEL), ("unit", MAX_UNIT), ("caption", MAX_CAPTION)):
        if (value := _text(params, key, limit)) is not None:
            update[key] = value
    for key in ("value", "baseline", "target"):
        if params.get(key) is not None and params.get(key) != "":
            update[key] = number(params[key], key)
    if better := _better(params.get("better", params.get("direction")), "better"):
        update["better"] = better
    if params.get("stats") is not None:
        update["stats"] = _stats(params["stats"])
    if params.get("image") is not None:
        update["image"] = _image(params["image"])
    if params.get("status") is not None:
        status = str(params["status"]).strip().lower()
        if status not in STATUSES:
            raise DeliverableError('status must be "active" or "done"')
        update["status"] = status

    shown = [kind for kind, key in (("metric", "value"), ("stats", "stats"), ("image", "image")) if key in update]
    if len(shown) > 1:
        raise DeliverableError("send one of value, stats or image per call")
    if not shown and "status" not in update and "label" not in update:
        raise DeliverableError("nothing to show: pass value, stats, image or status")
    return update


def deliverable(params: Any, **_kwargs: Any) -> str:
    """Handler: a short JSON ack, or the reason the call was refused. Never raises."""
    try:
        update = parse(params)
    except DeliverableError as exc:
        return json.dumps({"ok": False, "error": str(exc)})
    ack: dict[str, Any] = {"ok": True, "id": update["id"]}
    for kind, key in (("metric", "value"), ("stats", "stats"), ("image", "image")):
        if key in update:
            ack["kind"] = kind
    return json.dumps(ack)
