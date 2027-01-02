#!/usr/bin/env python3
"""Project tools — the agent's INTENTIONAL handle on first-class Projects (per-profile
``projects.db``, the desktop sidebar's named workspaces). Creating/switching is an explicit
tool call, never a side effect of ``cd``. GUI-only: the `project` toolset stays off
``_HERMES_CORE_TOOLS``; the desktop/TUI gateway folds it in and wires
``set_project_workspace_callback`` so the live session's cwd and sidebar follow. A live
session's switch re-anchors only that session, and create never moves it; neither may move the
profile-global Desktop selection shared by concurrent chats."""

import json
import logging
import os
from typing import Callable, Optional

from agent.delegation_context import is_delegated_child_context
from gateway import project_board_sessions, work
from gateway.ask_flow import act as act_on_ask
from gateway.local_desktop_ui import project_session, project_turn
from gateway.session_agent_message import find as find_agents, read as read_answers, send as send_agent_message
from hermes_cli import project_board as board, project_places as places, projects_db as pdb
from tools.registry import registry

logger = logging.getLogger(__name__)

# Set by the GUI gateway: ``(task_id, primary_path, project_name)`` re-anchors that session's
# workspace. ``None`` in CLI/messaging — the DB write still happens, nothing to move. It returns
# False when it found no live session for *task_id* (or the folder is gone), and ``"pending"`` when
# the move is committed at the end of the calling turn; ``None`` (an older callback with no verdict)
# counts as moved.
_workspace_callback: Optional[Callable[[str, str, str], object]] = None


def set_project_workspace_callback(fn: Optional[Callable[[str, str, str], object]]) -> None:
    global _workspace_callback
    _workspace_callback = fn


def get_project_workspace_callback() -> Optional[Callable[[str, str, str], object]]:
    """The installed callback, so a second GUI host can wrap it (``gateway/local_desktop_ui.py``)."""
    return _workspace_callback


def _primary_path(proj) -> Optional[str]:
    if getattr(proj, "primary_path", None):
        return proj.primary_path
    for folder in proj.folders:
        if folder.is_primary:
            return folder.path
    return proj.folders[0].path if proj.folders else None


def _apply_workspace(task_id: Optional[str], path: Optional[str], name: str) -> tuple[object, Optional[str]]:
    """Move the calling session into *path*: ``(moved, why_not)``. ``moved`` is True, ``"pending"``
    (the move lands when the calling turn ends) or False with the reason, reported to the model so
    it never keeps working in a folder it believes it left."""
    cb = _workspace_callback
    if not path:
        return False, "project has no folder"
    if not task_id:
        return False, "no calling session"
    if cb is None:
        return False, "no live GUI session to move (CLI/messaging): only the active project changed"
    try:
        verdict = cb(task_id, path, name)
    except Exception as exc:
        logger.warning("desktop_project workspace callback failed for %s", task_id, exc_info=True)
        return False, f"workspace move failed: {exc}"
    if verdict is False:
        return False, "no live GUI session owns this task"
    return ("pending" if verdict == "pending" else True), None


def _resolve(conn, token: str):
    token = (token or "").strip()
    if not token:
        return None
    projects = pdb.list_projects(conn, include_archived=True)
    # Exact id / slug / name first, then case-insensitive slug / name.
    for proj in projects:
        if token in (proj.id, proj.slug) or proj.name == token:
            return proj
    low = token.lower()
    for proj in projects:
        if proj.slug.lower() == low or proj.name.lower() == low:
            return proj
    return places.by_alias(conn, token)


def _activated(proj, task_id: Optional[str]) -> str:
    """Move the live session into *proj*; one that cannot move (CLI/messaging, a pathless project,
    no session found) switches the profile-global pointer instead. A live session that moves owns
    its workspace, so it leaves the pointer alone (a background chat would otherwise redirect the
    sidebar)."""
    primary = _primary_path(proj)
    moved, reason = _apply_workspace(task_id, primary, proj.name)
    if not moved:
        with pdb.connect_closing() as conn:
            pdb.set_active(conn, proj.id)
    result = {"success": True, "id": proj.id, "slug": proj.slug, "name": proj.name,
              "primary_path": primary, "moved": moved}
    if reason is not None:
        result["not_moved_reason"] = reason
    if moved == "pending":
        result["note"] = (f"This chat moves to {primary} when this turn ends; commands in this turn still "
                          "run in the current folder. If the folder is gone by then, the chat stays put.")
    return json.dumps(result)


def _calling_session_project_id(conn, task_id: Optional[str]) -> tuple[bool, Optional[str]]:
    """``(scoped, project_id)`` for the calling session. The GUI gateway registers each session's
    workspace (``cwd_source``) in the terminal override table, and a Desktop or TUI chat the gateway
    owns runs its turn with its frozen policy bound (its ``cwd`` is the workspace); any other caller
    (CLI, scripts, kanban) is unscoped and falls back to the profile-global pointer."""
    from tools.terminal_tool import resolve_task_overrides
    overrides = resolve_task_overrides(task_id) if task_id else {}
    if "cwd_source" in overrides:
        cwd = overrides.get("cwd") if overrides["cwd_source"] == "session" else overrides.get("host_workspace")
    else:
        try:
            from gateway.session_policy import active_policy
        except ImportError:  # install without the gateway package: no gateway turn can be running
            return False, None
        policy = active_policy()
        if not task_id or policy is None or policy.source not in ("gui", "tui"):
            return False, None
        cwd = policy.cwd
    project = pdb.project_for_path(conn, cwd) if cwd else None
    return True, project.id if project else None


def project_list(task_id: Optional[str] = None) -> str:
    with pdb.connect_closing() as conn:
        # Another tab's switch moves the profile-global pointer; this chat's project is its own cwd.
        scoped, active = _calling_session_project_id(conn, task_id)
        if not scoped:
            active = pdb.get_active_id(conn)
        projects = pdb.list_projects(conn)
        aliases, locations = places.aliases(conn), places.locations(conn)
    return json.dumps({
        "active_id": active,
        "projects": [
            {
                "id": p.id, "slug": p.slug, "name": p.name,
                "primary_path": _primary_path(p), "active": p.id == active,
                "aliases": aliases.get(p.id, []), "locations": [loc.to_dict() for loc in locations.get(p.id, [])]}
            for p in projects]})


def project_create(name: str, path: Optional[str] = None, task_id: Optional[str] = None) -> str:
    name = (name or "").strip()
    if not name:
        return json.dumps({"success": False, "error": "name is required"})
    folder = (path or "").strip()
    if folder:
        folder = os.path.abspath(os.path.expanduser(folder))
    try:
        with pdb.connect_closing() as conn:
            existing = pdb.find_by_primary_path(conn, folder) if folder else None
            if existing is not None:
                # Idempotent create: the folder already belongs to a project. Reusing it beats minting
                # a duplicate — duplicated projects render N identical sidebar subtrees (#75820).
                proj = existing
            else:
                pid = pdb.create_project(conn, name=name, folders=[folder] if folder else [], primary_path=folder or None)
                proj = pdb.get_project(conn, pid)
    except ValueError as exc:
        return json.dumps({"success": False, "error": str(exc)})
    if proj is None:
        return json.dumps({"success": False, "error": "project vanished after create"})
    # Create only creates: this chat stays where it is and the active project is untouched; `switch` moves.
    return json.dumps({"success": True, "id": proj.id, "slug": proj.slug, "name": proj.name,
                       "primary_path": _primary_path(proj)})


def project_switch(project: str, task_id: Optional[str] = None) -> str:
    with pdb.connect_closing() as conn:
        proj = _resolve(conn, project)
        if proj is None:
            return json.dumps({"success": False, "error": f"no project matching '{project}'"})
    return _activated(proj, task_id)


def _repository_action(args, task_id):
    sid = project_session(task_id)
    try:
        with pdb.connect_closing() as db:
            # Only routing metadata is read on the agent path. A draft's text stays user-only.
            row = db.execute("SELECT project_id FROM project_cards WHERE session_id=? AND status!='todo'",
                             (sid,)).fetchone()
            if args['action'] == 'configure':
                project = _resolve(db, args['name']) if args.get('name') else None
                pid = project.id if project else (row[0] if row and not args.get('name') else None)
                if pid is None:
                    raise ValueError('Specify an existing project')
                fields = {key: args[key] for key in ('repo', 'base_branch') if key in args}
                return json.dumps(board.configure(db, pid, fields))
            if row is None or type(args.get('number')) is not int:
                raise ValueError('A running project chat and pull request number are required')
            pid = row[0]
            link = board.link_pull_request(db, pid, sid, args['number'])
            return json.dumps({'success': True, 'pr': link})
    except (OSError, ValueError) as exc:
        return json.dumps({'success': False, 'error': getattr(exc, 'detail', None) or str(exc)})


def _complete_action(args, task_id):
    """The board task this chat runs is finished: its card goes to Done instead of Needs You."""
    turn = project_turn(task_id)
    if turn is None:
        return json.dumps({'success': False, 'error': 'Only a project board task can be completed'})
    try:
        project_board_sessions.complete_from_agent(*turn, work.result(
            args.get('summary') or '', args.get('result') or '', args.get('how') or ''))
    except (OSError, ValueError) as exc:
        return json.dumps({'success': False, 'error': str(exc)})
    return json.dumps({'success': True, 'note': 'The card moves to Done when this turn ends.'})


def _message_action(args, task_id):
    """List the other agents, hand one a message that runs as its own turn, or read what came in during this turn."""
    turn = project_turn(task_id)
    if turn is None or is_delegated_child_context():
        return json.dumps({'success': False, 'error': 'Only a project thread, Project Manager or main agent can message another agent'})
    try:
        action = (args.get('action') or '').strip()
        if action == 'agents':
            return json.dumps(find_agents(*turn, args.get('name')))
        if action == 'read':
            return json.dumps(read_answers(*turn))
        return json.dumps(send_agent_message(*turn, args.get('name'), args.get('text'), kind=args.get('kind'),
                                             ask=args.get('ask')))
    except (OSError, ValueError) as exc:
        return json.dumps({'success': False, 'error': str(exc)})


def _ask_action(args, task_id):
    """State, hand up or settle something an agent cannot get past alone."""
    turn = project_turn(task_id)
    if turn is None or is_delegated_child_context():
        return json.dumps({'success': False, 'error': 'Only a project thread, Project Manager or main agent can do this'})
    try:
        return json.dumps(act_on_ask(*turn, args))
    except (OSError, ValueError) as exc:
        return json.dumps({'success': False, 'error': str(exc)})


_ACTIONS = {
    "ask": _ask_action,
    "escalate": _ask_action,
    "settle": _ask_action,
    "stopped": _ask_action,
    "release": _ask_action,
    "agents": _message_action,
    "message": _message_action,
    "read": _message_action,
    "complete": _complete_action,
    "configure": _repository_action,
    "link_pr": _repository_action,
    "list": lambda args, tid: project_list(task_id=tid),
    "create": lambda args, tid: project_create(
        name=args.get("name", ""), path=args.get("path"), task_id=tid),
    "switch": lambda args, tid: project_switch(project=args.get("name", ""), task_id=tid)}


def handle_project(args, **kw):
    action = _ACTIONS.get((args.get("action") or "").strip())
    if action is None:
        return json.dumps({"success": False, "error": "Unknown desktop project action"})
    return action(args, kw.get("task_id"))


PROJECT_SCHEMA = {
    "name": "desktop_project",
    "description": (
        "Create or switch desktop Projects (named workspaces). create: make one; pass path to "
        "anchor it to a repo/folder. This chat stays where it is and the active project is unchanged. "
        "switch: move this chat into an existing project by name/slug/id (the chat's workspace "
        "moves there, the sidebar follows); the intentional way to move the session, not `cd`. "
        "list: all projects + which one this chat is in. configure: set repo/base_branch. "
        "link_pr: bind an opened pull request number to this chat. complete: this board task is "
        "finished and verified; say what the user has now (summary), how to use it (how) and what it is (result). "
        "agents: who else is working, on what, in which project (name: one project, finished threads included). "
        "message: send text to another agent (a thread, a Project Manager or the main agent, in any "
        "project) to ask about their work, flag a conflict or hand over a finding; "
        "any answer arrives later by itself, so do not wait. Set kind: question, blocker, result, correction (to work "
        "they have not finished) or handoff (new work, not for a finished or very long thread) starts a turn for them, "
        "fyi waits for their next one. "
        "ask: you are blocked on one specific question, or a task (kind) you are certain no agent can do; it goes "
        "to your manager first, never for finished work or a review. escalate: hand up an ask you were given. "
        "settle: an ask is already done or no longer needed. read: messages from other agents, when told they wait. "
        "stopped: agents' exchanges held for going in circles; a manager can release one or settle it."
    ),
    "parameters": {
        "type": "object",
        "properties": {
            "action": {"type": "string",
                       "enum": ["create", "switch", "list", "configure", "link_pr", "complete", "agents", "message",
                                "ask", "escalate", "settle", "read", "stopped", "release"]},
            "name": {"type": "string", "description": "create: human name. switch: name, slug, or id. message: agent name or session id."},
            "text": {"type": "string", "description": "message, or the ask in one self-contained sentence; settle: what you found."},
            "kind": {"type": "string", "enum": ["question", "task", "blocker", "result", "correction", "handoff", "fyi"],
                     "description": "ask: question or task. message: any but task."},
            "why": {"type": "string", "description": "ask: why no agent can settle it."},
            "choices": {"type": "array", "items": {"type": "string"}, "description": "ask: 2-4 answers; omit for Yes/No."},
            "ask": {"type": "string", "description": "escalate, settle, release, stopped: its id. message: the ask this answers."},
            "summary": {"type": "string", "description": "complete: what the user has now, in one or two plain sentences."},
            "how": {"type": "string", "description": "complete: how to see or use it."},
            "result": {"type": "string", "enum": ["new", "better", "fix", "answer"],
                       "description": "complete: a new feature, an improvement, a fix, or an answer or document."},
            "repo": {"type": "string", "description": "GitHub owner/repository"},
            "base_branch": {"type": "string"},
            "number": {"type": "integer"},
            "path": {"type": "string", "description": "create: repo/folder to anchor to."},
        },
        "required": ["action"],
    },
}

# One action enum instead of three tools: each re-taught "desktop Projects" (244 -> ~145 tok).
# Consolidated (#95681, maintainer-directed): project_list/create/switch each re-taught "desktop Projects
# (named workspaces)"; one action enum says it once (244 -> ~145 tok).
registry.register(
    name="desktop_project",
    toolset="project",
    schema=PROJECT_SCHEMA,
    handler=handle_project,
)
