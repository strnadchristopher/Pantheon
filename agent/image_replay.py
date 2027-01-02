"""Re-attach images on turns whose history was rebuilt from the session DB.

The DB stores rows as text (``session_rules.turns._durable_content``): an image part becomes a
``[screenshot]`` line at its position (``[screenshot detail=low]`` when the caller chose a detail).
A turn rebuilt from the DB (every API-server request, ``--resume``, a gateway restart) therefore
showed the model that placeholder instead of the photo the user asked about one message earlier.
The bytes are not gone: the session-authority attach paths (CLI, the shared-gateway TUI, messaging
gateway, API server) commit them under the profile's content-addressed ``native-inputs/<sha256>/<name>``
and name that path in the same row (``[Image attached at: <path>]``,
written by ``image_routing.build_native_content_parts`` / ``session_api_media.restore_api_images``).

A native embed in a tool result (``vision_analyze``, the browser screenshot twin) is history too:
``retain_tool_image`` commits the bytes the model saw as ``tool_<sha256[:32]><ext>`` in the same
store and the tool names that path in its text part, so the tool row replays like a user row. The
window below does not apply to it: a live turn re-sends every tool image until
``image_eviction_policy`` retires it, so a rebuilt turn does too, or the cached prefix ends at the
first one. ``sweep_settled_media`` ages the files out like chat media.

On the WIRE COPY only, when this turn sends images natively, the ``vision.replay_recent_images``
newest images (default 3, 0 = off) go back as ``image_url`` parts; older ones drop in whole
batches of that size (``replay_frontier``), so the cached prefix is rewritten at most once per
batch rather than on every new photo. The data URL comes from the same
``_file_to_data_url`` the live turn used, so the rebuilt row is byte-identical to the request that
first sent it and the prompt-cache prefix holds. Only retained bytes under this profile's
``native-inputs`` whose digest still matches are replayed; remote URLs (they can expire and 400
every later turn), missing files (the gateway's settled-media sweep collects them after
``MEDIA_CACHE_MAX_AGE_HOURS``) and anything outside the window keep their ``[screenshot]`` text.
"""

from __future__ import annotations

import base64
import hashlib
import logging
import math
import os
import re
import stat
import tempfile
import time
from pathlib import Path
from typing import Any, Optional
from session_rules.turns import _IMAGE_PART_TYPES

logger = logging.getLogger(__name__)

DEFAULT_REPLAY_RECENT_IMAGES = 3
_HINT_RE = re.compile(r"^\[Image attached(?P<local> at)?: (?P<ref>.+)\]$")
# ``session_rules.turns._image_marker``: the live part's ``detail`` rides on its marker.
_MARKER_RE = re.compile(r"^\[screenshot(?: detail=(?P<detail>low|high|auto))?\]$")


_REPLAY_ROLES = ("user", "tool")
_TOOL_IMAGE_EXT = {"image/png": ".png", "image/jpeg": ".jpg", "image/gif": ".gif", "image/webp": ".webp"}


def retain_tool_image(data_url: str) -> tuple[str, Optional[str]]:
    """Keep an image a tool hands the model so a turn rebuilt from the session DB can send it again.

    Commits the bytes as ``native-inputs/<sha256>/tool_<sha256[:32]><ext>`` and returns the data URL
    to send plus the ``[Image attached at: <path>]`` hint for the tool's text part. The URL is
    re-encoded from the committed file by the same ``_file_to_data_url`` the replay uses, so the live
    request and every replay carry the same bytes. Bytes that are no supported image, or a store that
    cannot be written, return the URL unchanged and no hint: the row then stays text on rebuilt turns."""
    from agent.image_routing import _file_to_data_url
    from gateway.session_ingress_media import capture_native_media, sniff_image_mime

    header, _, encoded = data_url.partition(",")
    try:
        data = base64.b64decode(encoded, validate=True) if header.lower().endswith(";base64") else b""
    except ValueError:
        data = b""
    ext = _TOOL_IMAGE_EXT.get(sniff_image_mime(data) or "")
    if ext is None:
        return data_url, None
    try:
        with tempfile.TemporaryDirectory(prefix="hermes-tool-image-") as folder:
            staged = Path(folder) / f"tool_{hashlib.sha256(data).hexdigest()[:32]}{ext}"
            staged.write_bytes(data)
            path = Path(capture_native_media([staged])[0]["path"])
    except (OSError, ValueError) as exc:
        logger.warning("image_replay: could not keep a tool image for later turns: %s", exc)
        return data_url, None
    url = _file_to_data_url(path)
    return (url, f"[Image attached at: {path}]") if url else (data_url, None)


def resolve_replay_recent_images(cfg: dict) -> int:
    """``vision.replay_recent_images`` as an int >= 0; an unusable value warns and disables replay."""
    vision = (cfg or {}).get("vision")
    raw = (vision if isinstance(vision, dict) else {}).get("replay_recent_images", DEFAULT_REPLAY_RECENT_IMAGES)
    if raw is None:
        return DEFAULT_REPLAY_RECENT_IMAGES
    if isinstance(raw, int) and not isinstance(raw, bool) and raw >= 0:
        return raw
    logger.warning("vision.replay_recent_images=%r is not a non-negative integer (0 = off, default %d); "
                   "not replaying earlier images", raw, DEFAULT_REPLAY_RECENT_IMAGES)
    return 0


def _split_rebuilt_row(content: str) -> Optional[list[tuple[str, Any]]]:
    """A DB-rebuilt user row as its original parts, in order: ``("text", str)`` for each text run and
    ``("image", (ref, detail, marker_line))`` per ``[screenshot]`` line, the markers pairing 1:1 in order
    with the row's ``[Image attached…]`` hints wherever the image sat (API callers put it first;
    turn-time memory/hook context follows it). ``None`` when the counts disagree (a typed marker)."""
    lines = content.split("\n")
    markers = [(i, m.group("detail")) for i, line in enumerate(lines) if (m := _MARKER_RE.match(line))]
    hints = [m for line in lines if (m := _HINT_RE.match(line))]
    if not markers or len(hints) != len(markers):
        return None
    parts: list[tuple[str, Any]] = []
    start = 0
    for (i, detail), hint in zip(markers, hints):
        if i > start:
            parts.append(("text", "\n".join(lines[start:i])))
        parts.append(("image", (hint.group("ref") if hint.group("local") else "", detail, lines[i])))
        start = i + 1
    if start < len(lines):
        parts.append(("text", "\n".join(lines[start:])))
    return parts


def has_replayable_images(content: Any) -> bool:
    """True for a tool row rebuilt from the session DB as text whose images the wire copy re-attaches."""
    return isinstance(content, str) and "[screenshot" in content and _split_rebuilt_row(content) is not None


def retire_replayable_images(content: str) -> str:
    """``content`` without its marker lines: the saved path no longer pairs, so later turns leave the row as text."""
    return "\n".join(value if kind == "text" else "[screenshot removed to save context]"
                     for kind, value in _split_rebuilt_row(content) or ())


# A write in the same clock tick as an earlier one leaves the same change time: a file this young is not kept.
_SETTLED_NS = 2_000_000_000


def _file_state(path: Path) -> Optional[tuple]:
    """What changes whenever a regular file's bytes or its accepted encodings do (the change time cannot be set
    back, unlike the modification time); None for a symlink, a directory or a missing file."""
    from agent.image_routing import _accepted_mimes

    try:
        st = os.lstat(path)
    except (OSError, ValueError):
        return None
    if not stat.S_ISREG(st.st_mode):
        return None
    return st.st_ctime_ns, st.st_mtime_ns, st.st_size, st.st_ino, st.st_dev, st.st_mode, _accepted_mimes()


def _retained_data_url(ref: str, held: dict[str, tuple[tuple, str]]) -> Optional[str]:
    """Data URL for a retained local image this profile still holds unchanged, else ``None``. ``held`` keeps
    the ones already read, each with the file state it was read at."""
    if not ref:
        return None
    from agent.image_routing import _file_to_data_url
    from gateway.session_ingress_media import native_inputs_root

    path = Path(ref)
    state = _file_state(path)
    known = held.get(ref)
    if known is not None and known[0] == state and path.parent.parent == native_inputs_root():
        return known[1]
    try:
        if path.parent.parent != native_inputs_root() or path.is_symlink() or not path.is_file():
            return None
        if hashlib.sha256(path.read_bytes()).hexdigest() != path.parent.name:
            return None
    except OSError:
        return None
    url = _file_to_data_url(path)
    if url and state and time.time_ns() - state[0] > _SETTLED_NS and _file_state(path) == state:
        held[ref] = (state, url)
    return url


def replay_frontier(total: int, keep: int) -> int:
    """Oldest image slot still replayed when the request holds ``total`` images.

    The frontier moves forward only in whole batches of ``keep``: the newest ``keep`` to
    ``2 * keep - 1`` images replay, and an image that drops out stays dropped as the session
    grows. A strict newest-``keep`` window would turn one early row back into ``[screenshot]``
    text on every new photo, rewriting the cached prefix each time; this rewrites it at most once
    per ``keep`` new images. Counted by slot position (missing or changed files hold their slot),
    so a swept file never moves the frontier."""
    return (total - keep) // keep * keep if total > keep else 0


class Held(dict[str, tuple[tuple, str]]):
    """One turn's encoded files by reference, and the first slot its requests replay."""

    frontier: float = math.inf


def replay_recent_images(api_messages: list[dict[str, Any]], keep: int,
                         held: Optional[Held] = None) -> int:
    """Rebuild retained images at or after ``replay_frontier`` in place on ``api_messages`` (wire
    copies); images still live in the conversation hold slots too. Every retained tool image goes back,
    outside that window (``image_eviction_policy`` bounds them). Returns the number re-attached. ``held``
    carries the encoded files from one request of a turn to the next, and the window's start: a picture that joins
    the turn never moves it past rows the provider already read, unless the request would then hold more user images
    than any request may (nothing later removes those)."""
    from agent.image_eviction_policy import OUTBOUND_IMAGE_LIMIT
    held = Held() if held is None else held
    slots = 0
    rows: list[tuple[dict[str, Any], list[tuple[str, Any]], float]] = []
    for msg in api_messages:
        if msg.get("role") not in _REPLAY_ROLES:
            continue
        content = msg.get("content")
        if isinstance(content, list):
            slots += sum(1 for p in content if isinstance(p, dict) and p.get("type") in _IMAGE_PART_TYPES) if msg["role"] == "user" else 0
            continue
        parts = _split_rebuilt_row(content) if isinstance(content, str) else None
        if parts is None:
            continue
        if msg["role"] == "tool":
            rows.append((msg, parts, math.inf))
            continue
        rows.append((msg, parts, slots))
        slots += sum(1 for kind, _ in parts if kind == "image")
    fresh = replay_frontier(slots, keep)
    frontier = min(held.frontier, fresh)
    frontier = held.frontier = fresh if slots - frontier > OUTBOUND_IMAGE_LIMIT else frontier
    attached = 0
    sent: set[str] = set()
    for msg, parts, slot in rows:
        rebuilt: list[dict[str, Any]] = []
        urls = 0
        for kind, value in parts:
            if kind == "text":
                rebuilt.append({"type": "text", "text": value})
                continue
            url = _retained_data_url(value[0], held) if slot >= frontier else None
            slot += 1
            sent |= {value[0]} if url else set()
            if url:
                rebuilt.append({"type": "image_url", "image_url": {"url": url, **({"detail": value[1]} if value[1] else {})}})
                urls += 1
            else:
                rebuilt.append({"type": "text", "text": value[2]})
        if urls:
            msg["content"] = rebuilt
            attached += urls
    for ref in held.keys() - sent:
        del held[ref]
    return attached


def _turn_replay_window(agent: Any) -> tuple[int, bool]:
    """User images to replay this turn (0 unless the model takes images natively) and whether the route
    also takes them inside tool results. Resolved once per turn (keyed on the turn's frozen admission
    clock and the model), not per tool-loop request."""
    provider = (getattr(agent, "provider", "") or "").strip()
    model = (getattr(agent, "model", "") or "").strip()
    key = (getattr(agent, "_current_turn_timestamp", None), provider, model)
    cached = getattr(agent, "_image_replay_window", None)
    if cached is not None and cached[0] == key:
        return cached[1]
    from agent.image_routing import decide_image_input_mode
    from hermes_cli.config import load_config_readonly
    from tools.vision_tools import _accepts_tool_result_images

    cfg = load_config_readonly()
    keep = resolve_replay_recent_images(cfg)
    if keep > 0 and decide_image_input_mode(provider, model, cfg) != "native":
        keep = 0
    window = (keep, keep > 0 and _accepts_tool_result_images(provider, model, cfg))
    agent._image_replay_window = (key, window)
    return window


def replay_for_agent(agent: Any, api_messages: list[dict[str, Any]]) -> None:
    """``build_api_messages`` hook: replay only when this turn's model takes images natively."""
    from agent.vision_message_prep import _provider_model_key

    if not any(m.get("role") in _REPLAY_ROLES and isinstance(m.get("content"), str)
               and "[screenshot" in m["content"] for m in api_messages):
        return
    keep, tools = _turn_replay_window(agent)
    if keep <= 0:
        return
    # A route that refused list-type tool content this session would refuse the replay too.
    tools = tools and _provider_model_key(agent) not in (getattr(agent, "_no_list_tool_content_models", None) or ())
    held = getattr(agent, "_image_replay_files", None)
    if held is None:
        held = agent._image_replay_files = Held()  # dropped when the turn ends (``run_conversation``)
    rows = api_messages if tools else [m for m in api_messages if m.get("role") != "tool"]
    if attached := replay_recent_images(rows, keep, held):
        logger.info("image_replay: re-attached %d earlier image(s) to the request", attached)
