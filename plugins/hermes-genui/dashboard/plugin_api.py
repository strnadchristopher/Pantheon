"""Serves stored blocks to the Desktop half: GET /api/plugins/hermes-genui/blocks/<id>, its whole-board text:
GET /blocks/<id>/markdown, plus what the user did to them (a checklist's ticks): GET and PUT /blocks/<id>/state;
and the Today page and kept dashboards: /dashboard, /pages, and the buttons on the assistant's items. The fork serves each board and its state from the request's profile.

Hermes imports this file on its own (not as part of the plugin package), so core/store.py is loaded by path
(it imports nothing from the package).
"""

import importlib.util
import json
import math
import os
import shutil
import subprocess
import tempfile
from datetime import datetime
from pathlib import Path

from fastapi import APIRouter, Request
from fastapi.responses import JSONResponse

from agent.memory_provider import spawn_context_thread
from hermes_cli.process_identity import release_process_group_once_empty, spawn_owned


def _load_by_path(name: str, *parts: str):
    path = Path(__file__).resolve().parent.parent.joinpath(*parts)
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


store = _load_by_path("hermes_genui_store", "core", "store.py")
assistant_memory = _load_by_path("hermes_genui_assistant_memory", "core", "assistant", "memory.py")
dashboard_spec = _load_by_path("hermes_genui_dashboard_spec", "core", "dashboard", "spec.py")
dashboard_assemble = _load_by_path("hermes_genui_dashboard_assemble", "core", "dashboard", "assemble.py")
pages_store = _load_by_path("hermes_genui_pages_store", "core", "pages", "store.py")
pages_layout = _load_by_path("hermes_genui_pages_layout", "core", "pages", "layout.py")
pages_refresh = _load_by_path("hermes_genui_pages_refresh", "core", "pages", "refresh.py")
router = APIRouter()
BUTTON_STATUSES = ("done", "dismissed", "pending", "suggested")
_MODULES: dict = {}


def _pkg_module(sub: str):
    """A plugin-package module by dotted name (e.g. "core.check", "hooks.text_fallback"), from the package
    loaded under a private name: those modules use relative imports, so they load as parts of the package,
    never by path on their own. None when the package cannot load (validation is a safety net here, not a
    requirement)."""
    if sub not in _MODULES:
        try:
            import sys
            root = Path(__file__).resolve().parent.parent
            name = "hermes_genui_dashboard_pkg"
            if name not in sys.modules:
                spec = importlib.util.spec_from_file_location(name, root / "__init__.py",
                                                              submodule_search_locations=[str(root)])
                package = importlib.util.module_from_spec(spec)
                sys.modules[name] = package
                spec.loader.exec_module(package)
            _MODULES[sub] = importlib.import_module(f"{name}.{sub}")
        except Exception:
            _MODULES[sub] = None
    return _MODULES[sub]


def _checker():
    """The block checker show_blocks uses (core/check.py). None if that fails (the web reader still
    drops malformed blocks)."""
    module = _pkg_module("core.check")
    return module.check_blocks if module is not None else None


def _drawable(blocks: list) -> list:
    """The blocks with every drawing's svg read into the scene the apps paint (core/drawing.py)."""
    module = _pkg_module("core.drawing")
    return module.with_scenes(blocks) if module is not None else blocks


@router.get("/dashboard")
def get_dashboard():
    """The Today dashboard, assembled from its spec: {"title", "blocks", "live"}; empty without a spec. No model."""
    root = store.default_root()
    spec = dashboard_spec.load_spec(root)
    if spec is None:
        return {"title": None, "blocks": [], "live": False}
    sources = dashboard_assemble._sources()
    ctx = sources.Context(now=datetime.now().astimezone(), home=root.parents[2] if len(root.parents) > 2 else root,
                          blocks_root=root)
    check = _checker()
    page = dashboard_assemble.assemble(spec, ctx, (lambda blocks: check(blocks, page=True)) if check else None)
    return {**page, "blocks": _drawable(page["blocks"])}


@router.get("/dashboard/head")
def get_dashboard_head():
    """Whether there is a dashboard, cheaply (the sidebar row asks every few seconds): {"title": "Today" | null}."""
    spec = dashboard_spec.load_spec(store.default_root())
    return {"title": (spec.get("title") or "Today") if spec else None}


@router.get("/dashboard/state")
def get_dashboard_state():
    return {}


@router.put("/dashboard/state")
async def put_dashboard_state(request: Request):
    """Ticks on a dashboard checklist: {"ticks": {"<item id>": true | false}} marks assistant items done or reopens
    them; unknown ids are ignored."""
    raw = await _body(request)
    if raw is None:
        return JSONResponse(TOO_BIG, status_code=413)
    try:
        ticks = json.loads(raw).get("ticks")
    except (ValueError, AttributeError):
        ticks = None
    if not isinstance(ticks, dict):
        return JSONResponse({"error": "body must be {\"ticks\": {...}}"}, status_code=400)
    now, root = datetime.now().astimezone(), store.default_root()
    for item_id, ticked in list(ticks.items())[:100]:
        if ticked:
            assistant_memory.set_status(str(item_id), "done", now, "page", root)
        else:  # only undo a tick made here: an item the check closed or the user dismissed stays as it is
            assistant_memory.reopen(str(item_id), now, "page", root)
    return {"ok": True}


def job_command(job_id: str, root: Path) -> list[str]:
    """The Hermes command that runs a job now, in the profile this store belongs to:
    <home>/profiles/genui-test/plugin-data/hermes-genui/blocks → pantheon -p genui-test cron run <job>; the root
    profile has no -p."""
    home = root.parents[2] if len(root.parents) > 2 else root
    hermes = shutil.which("hermes") or str(Path.home() / ".local" / "bin" / "hermes")
    profile = ["-p", home.name] if home.parent.name == "profiles" else []
    return [hermes, *profile, "cron", "run", job_id]


QUICK_FAIL_SECONDS = 3


def run_job(job_id: str, root: Path, done=None) -> None:
    """Start a page's refresh job. `pantheon cron run` runs the whole job before it returns (minutes for a dashboard),
    so a thread waits for it and calls `done(exit code, output)` when it ends (which also reaps the process). A
    failure within the first seconds (no such job, Hermes missing) is raised instead."""
    home = root.parents[2] if len(root.parents) > 2 else root
    out = tempfile.TemporaryFile()
    try:
        proc = spawn_owned(job_command(job_id, root), purpose="genui-page-refresh", stdout=out,
                           stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL,
                           env={**os.environ, "HERMES_HOME": str(home), "HERMES_GATEWAY_PROFILE_PIN": "1"})
    except OSError:
        out.close()
        raise

    def output() -> bytes:
        release_process_group_once_empty(proc.pid, proc=proc, timeout=0)
        with out:
            out.seek(0)
            return out.read()

    try:
        code = proc.wait(timeout=QUICK_FAIL_SECONDS)
    except subprocess.TimeoutExpired:
        def wait():
            code = proc.wait()
            text = output()
            if done:
                try:
                    done(code, text)
                except Exception:
                    pass
        spawn_context_thread(wait, name=f"hermes-genui-refresh-{job_id}").start()
        return
    text = output()
    if code != 0:
        raise subprocess.CalledProcessError(code, proc.args, output=text)
    if done:
        done(code, text)


def _finished(slug: str, root: Path, requested_at: str, code: int, output: bytes) -> None:
    """A page's refresh job ended: say why on the page if it didn't save a newer snapshot."""
    page = pages_store.load(slug, root)
    if page and pages_refresh.finish(page, requested_at, code, output):
        pages_store.save(page, root)


@router.get("/pages")
def get_pages():
    """The designed dashboards, for the sidebar: {"pages": [{"slug", "title", "kind"}]} (Today's work sections are
    drawn on Today, not listed)."""
    found = pages_store.list_pages(store.default_root())
    return {"pages": [p for p in found if p["kind"] == "dashboard"]}


@router.get("/pages/{slug}")
def get_page(slug: str):
    """A page's latest snapshot as blocks, with its refresh status: {"title", "blocks", "live", "at", "refreshing",
    "error"}. No model."""
    page = pages_store.load(slug, store.default_root())
    if page is None:
        return JSONResponse({"error": "not found"}, status_code=404)
    now = datetime.now().astimezone()
    return {"title": page.get("title") or slug, "blocks": _drawable(pages_layout.blocks_for(page)), "live": False,
            "schedule": page.get("schedule"), **pages_refresh.status(page, now)}


@router.post("/pages/{slug}/refresh")
def post_page_refresh(slug: str):
    """Start the page's refresh job unless one is running; the status after."""
    root = store.default_root()
    page = pages_store.load(slug, root)
    if page is None:
        return JSONResponse({"error": "not found"}, status_code=404)
    def run(job_id: str) -> None:
        asked = page["refresh"]["requested_at"]
        run_job(job_id, root, done=lambda code, output: _finished(slug, root, asked, code, output))

    return pages_refresh.start(page, datetime.now().astimezone(), run, save=lambda p: pages_store.save(p, root))


@router.post("/assistant/items/{item_id}")
async def post_assistant_item(item_id: str, request: Request):
    """A button on the Today page: {"status": "done" | "dismissed" | "pending" | "suggested"} → the item; 404 unknown;
    400 bad. "suggested" is Reopen: the item is open again and the next check can't close it on the same mail."""
    raw = await _body(request)
    try:
        status = json.loads(raw or b"{}").get("status")
    except (ValueError, AttributeError):
        status = None
    if status not in BUTTON_STATUSES:
        return JSONResponse({"error": f"status must be one of {', '.join(BUTTON_STATUSES)}"}, status_code=400)
    now = datetime.now().astimezone()
    item = (assistant_memory.user_reopen(item_id, now, store.default_root()) if status == "suggested"
            else assistant_memory.set_status(item_id, status, now, "page", store.default_root()))
    if item is None:
        return JSONResponse(NOT_FOUND, status_code=404)
    return item


def _resolve_board(block_id: str, version: str | None):
    """The board an address answers, and which version of it this is: (board, served_version, None) on
    success, (None, None, error answer) otherwise. ONE rule for both block doors: a board's address answers
    its CURRENT version by default; ?version=N reaches back into the archive and answers that version —
    a prior board is fetched by address, never redrawn. An unusable number is a 400; a number with no
    archive behind it is a 404."""
    root = store.find_root(block_id)
    board = store.load(block_id, root)
    if board is None:
        return None, None, JSONResponse({"error": "not found"}, status_code=404)
    served_version = store.version_of(board)
    if version is not None:
        if not version.isdigit() or int(version) < 1:
            return None, None, JSONResponse({"error": "version must be a number 1 or up"}, status_code=400)
        want = int(version)
        if want != (served_version or 1):
            archived = next((e for e in store.load_versions(block_id, root)
                             if isinstance(e, dict) and e.get("version") == want), None)
            if archived is None or not isinstance(archived.get("board"), (list, dict)):
                return None, None, JSONResponse({"error": f"no version {want} of this board"}, status_code=404)
            board = archived["board"]
            served_version = want
    return board, served_version, None


def _json_ready(value):
    """The answer, made renderable: Starlette refuses to serialize a float that is not finite, so an
    Infinity/NaN stored in the envelope (Python's json writes and reads both) would turn the door into a
    500 — and a board that cannot be READ cannot be drawn. The rare non-finite number says None; every
    word it travels beside rides exactly as stored."""
    if isinstance(value, float) and not math.isfinite(value):
        return None
    if isinstance(value, dict):
        return {k: _json_ready(v) for k, v in value.items()}
    if isinstance(value, list):
        return [_json_ready(v) for v in value]
    return value


@router.get("/blocks/{block_id}")
async def get_block(block_id: str, version: str | None = None):
    board, served_version, error = _resolve_board(block_id, version)
    if error is not None:
        return error
    # `stored` is the envelope exactly as it was saved, riding along so a board's JSON export is the board's
    # OWN words — unknown fields and all — with no second read and no request at export time (enhancement #6:
    # an export is a deterministic host act, local to the page). The drawer ignores the key; its reader
    # (core/readBlocks.ts) reads the words it knows, as it always did. With ?version=N it is that version's
    # envelope, the same board this answer describes.
    answer = {"blocks": _drawable(store.blocks_of(board)), "stored": _json_ready(board)}
    if served_version is not None:  # living boards: which version this answer is
        answer["version"] = served_version
    if (stamp := store.updated_at_of(board)) is not None:  # and when this version was written
        answer["updated_at"] = stamp
    if (links := store.links_of(board)) is not None:  # and the boards this one connects to, each by address
        answer["links"] = links
    if (word := store.align_of(board)) is not None:  # the board's placement words, when it carries them
        answer["align"] = word
    if (word := store.text_align_of(board)) is not None:
        answer["text_align"] = word
    if (ups := store.follow_ups_of(board)) is not None:  # and its tappable follow-ups, when the board offers them
        answer["follow_ups"] = ups
    return _json_ready(answer)


@router.get("/blocks/{block_id}/markdown")
async def get_block_markdown(block_id: str, version: str | None = None):
    """The board as the ONE text writer reads it: exactly what the chat fallback would say about this board
    (hooks/text_fallback.py's blocks_as_text), uncapped — a file is not one chat message, and an export that
    silently dropped blocks would be a different board than the one drawn. The version rule is get_block's
    own (the shared _resolve_board): the address answers its current version; ?version=N reaches back, so
    the export always says the version on screen. One writer means the file can never disagree with the
    reply — no second serializer to keep in step."""
    board, _served, error = _resolve_board(block_id, version)
    if error is not None:
        return error
    writer = _pkg_module("hooks.text_fallback")
    if writer is None:  # the package would not load: say so, never answer a board's words with a guess
        return JSONResponse({"error": "text writer unavailable"}, status_code=500)
    return {"markdown": writer.blocks_as_text(store.blocks_of(board), limit=None)}


@router.get("/blocks/{block_id}/versions")
async def get_versions(block_id: str):
    """What history this address has: {"versions": [...]} newest first, the live one marked current.
    A board that was never updated lists [] — the truth the reader takes as "no versions to reach for"."""
    root = store.find_root(block_id)
    board = store.load(block_id, root) if root is not None else None
    if board is None:
        return JSONResponse(NOT_FOUND, status_code=404)
    rows = [{"version": store.version_of(board) or 1, "updated_at": store.updated_at_of(board),
             "saved_at": None, "current": True}]
    for entry in reversed(store.load_versions(block_id, root)):
        if isinstance(entry, dict):
            rows.append({"version": entry.get("version"), "updated_at": None,
                         "saved_at": entry.get("saved_at"), "current": False})
    return {"versions": rows[1:]} if len(rows) == 1 else {"versions": rows}


NOT_FOUND = {"error": "not found"}


@router.get("/blocks/{block_id}/state")
async def get_state(block_id: str):
    """{"state": {...}} once something is saved, {} before; 404 when no board has this id."""
    root = store.find_root(block_id)
    if root is None or store.load(block_id, root) is None:
        return JSONResponse(NOT_FOUND, status_code=404)
    state = store.load_state(block_id, root)
    return {"state": state} if state else {}


# The most a PUT body may be. The state itself is capped at store.STATE_LIMIT (20 KB); this is the request around it.
BODY_LIMIT = 32 * 1024
TOO_BIG = {"error": "state too big"}


async def _body(request: Request) -> bytes | None:
    """The request body, or None when it is (or says it is) over BODY_LIMIT. A stated Content-Length is checked
    before anything is read; without one, reading stops as soon as the limit is passed.

    Content-Length 40000 → None (nothing read);  no Content-Length, 40 KB streamed → None after 32 KB;  b'{}' → b'{}'
    """
    stated = request.headers.get("content-length")
    if stated is not None and (not stated.isdigit() or int(stated) > BODY_LIMIT):
        return None
    body = b""
    async for chunk in request.stream():
        body += chunk
        if len(body) > BODY_LIMIT:
            return None
    return body


@router.put("/blocks/{block_id}/state")
async def put_state(block_id: str, request: Request):
    """Body {"state": {...}} replaces the saved state. The id is checked before the body is read, and a body over
    32 KB is refused unread.

    {"state": {"0": [1]}} → 200;  unknown id → 404;  state over 20 KB or body over 32 KB → 413;
    {"state": [1]} or not JSON → 400
    """
    root = store.find_root(block_id)
    if root is None or store.load(block_id, root) is None:
        return JSONResponse(NOT_FOUND, status_code=404)
    raw = await _body(request)
    if raw is None:
        return JSONResponse(TOO_BIG, status_code=413)
    try:
        body = json.loads(raw)
    except (ValueError, UnicodeDecodeError):
        body = None
    state = body.get("state") if isinstance(body, dict) else None
    if not isinstance(state, dict):
        return JSONResponse({"error": "body must be {\"state\": {...}}"}, status_code=400)
    try:
        store.save_state(block_id, state, root)
    except store.NoSuchBlock:
        return JSONResponse(NOT_FOUND, status_code=404)
    except store.StateTooBig:
        return JSONResponse(TOO_BIG, status_code=413)
    return {"ok": True}
