"""Desktop session assists on the canonical gateway: Auto routing, projects, prompt enhancement, read state.

``prepare_submit`` runs inside ``prompt.submit`` before admission. On a chat's first prompt it asks
the helper model (``agent.auto_route.assess``) for a tier and a project and, alongside, rewrites the
prompt when the client asked for enhancement (``agent.prompt_enhancer``); both have hard deadlines and
fall back to the deterministic answer. The routed model lands through the same ``model`` mutation a
manual pick uses, the project through the ``sidebar`` mutation's ``project_membership``.

Project context reaches the agent as a short block at the top of the turn's user message (never the
system prompt), the first time the session runs with that project's current instructions, so the
cached prompt prefix is never rewritten. What the user typed is kept beside the stored message
(``hermes_cli.session_assist_db``) and projected onto transcript rows as ``original_text``.

Only GUI sessions get any of this: the CLI, messaging gateways, cron and delegates keep their paths.
"""
from __future__ import annotations

import asyncio
import contextlib
import logging
import sqlite3
import time
import uuid
from pathlib import Path
from typing import Optional

from gateway.agent_identity import agent_name, agents_for, manager_name
from gateway.project_board_sessions import shelved_sessions, visible_rows
from gateway.session_home import is_home
from gateway.session_persistence import authority_persistence
from gateway.session_project_manager import is_project_manager, managers
from hermes_cli import session_assist_db as assist
from persistence.core.errors import AuthorityRefusal

logger = logging.getLogger(__name__)

_GUI_SOURCES = ('gui', 'desktop')
_TITLE_WINDOW = 60


def _home(authority) -> Path:
    return Path(authority_persistence(authority).scope.profile_dir)


def _projects(home: Path):
    from hermes_cli import projects_db as pdb
    return pdb.connect_closing(home / 'projects.db')


def _policy_source(authority, session_id) -> Optional[str]:
    from gateway.session_policy import policy_for_source
    live = authority.sessions.get(session_id)
    if live is None or live.source is None:
        return None
    policy = policy_for_source(authority.runner, live.source)
    return getattr(policy, 'source', None) if policy is not None else None


def _frozen_route(authority, session_id) -> tuple[str, str, str]:
    """``(provider, model, effort)`` the session's frozen policy runs now."""
    from gateway.session_policy import policy_for_source
    live = authority.sessions[session_id]
    policy = policy_for_source(authority.runner, live.source)
    frozen = policy.config() if policy is not None else {}
    block = frozen.get('model') or {}
    effort = (frozen.get('agent') or {}).get('reasoning_effort')
    if isinstance(effort, dict):
        effort = effort.get('effort')
    return str(block.get('provider') or ''), str(block.get('default') or ''), str(effort or '')


# ── creation and manual picks ───────────────────────────────────────────────────────────────


def mark_auto(authority, session_id: str) -> None:
    """A new GUI chat created without a model: routed on its first prompt. The helper route is warmed
    now, while the user is still typing."""
    home = _home(authority)
    if not assist.try_get(home, session_id):
        assist.update(home, session_id, auto_state='pending')
    with contextlib.suppress(Exception):
        from agent import helper_model
        from gateway.session_policy import profile_config
        config = profile_config(authority)
        helper_model.warm(config, _quota(config))


def record_thread_route(authority, session_id: str) -> None:
    """Replay a committed creation audit without changing a later manual route."""
    from gateway.session_subscriptions import THREAD_ROUTE
    from hermes_cli.sqlite_util import write_txn
    try:
        receipt = authority_persistence(authority).bindings.receipts_batch([session_id]).get(session_id)
        if receipt is None:
            return
        from gateway.session_policy import restore_policy
        route = restore_policy(receipt.policy).config().get(THREAD_ROUTE)
        if route is None:
            return
        with assist.connect(_home(authority), write=True) as conn, write_txn(conn):
            conn.execute(
                'INSERT INTO sessions (session_id, auto_state, provider, model, effort, tier, reason, updated_at) '
                'VALUES (?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT(session_id) DO UPDATE SET '
                'auto_state=excluded.auto_state, provider=excluded.provider, model=excluded.model, '
                'effort=excluded.effort, tier=excluded.tier, reason=excluded.reason, updated_at=excluded.updated_at '
                'WHERE sessions.auto_state IS NULL',
                (session_id, 'routed' if route['tier'] else 'manual', route['provider'], route['model'],
                 route['effort'], route['tier'], route['reason'], time.time()),
            )
    except (OSError, sqlite3.Error):
        logger.warning('Could not project the thread route for %s', session_id, exc_info=True)


def mark_manual(authority, session_id: str) -> None:
    """A model the user picked ends Auto for this chat, before or after routing."""
    home = _home(authority)
    if not assist.try_get(home, session_id).get('auto_state'):
        record_thread_route(authority, session_id)
    if assist.try_get(home, session_id).get('auto_state'):
        assist.update(home, session_id, auto_state='manual')


# ── reads: rows, info, transcript ───────────────────────────────────────────────────────────


def project_badges(home: Path, project_ids) -> dict[str, dict]:
    ids = {pid for pid in project_ids if pid}
    if not ids or not (home / 'projects.db').exists():
        return {}
    with contextlib.suppress(Exception), _projects(home) as conn:
        from hermes_cli import projects_db as pdb
        return {p.id: p.badge() for p in pdb.list_projects(conn) if p.id in ids}
    return {}


def _row_facts(store, session_id) -> tuple[Optional[str], bool]:
    record = store.sessions.get(session_id)
    if record is None:
        return None, False
    unread = False
    with contextlib.suppress(Exception):
        summary = store.sessions.summary(session_id, compact_rows=True)
        unread = bool(summary is not None and summary.unread)
    return record.project_id or None, unread


def decorate_rows(authority, rows: list[dict]) -> list[dict]:
    """``project`` and ``unread`` on each ``session.list`` row (the resolved compression tip's)."""
    if not rows:
        return rows
    store, home = authority_persistence(authority), _home(authority)
    rows = visible_rows(home, rows)
    batch_fn = getattr(store.sessions, 'project_and_unread_batch', None)
    facts: dict[str, tuple[Optional[str], bool]] = {}
    if callable(batch_fn):
        resolved_ids = [row.get('resolved_id') or row.get('session_id') for row in rows]
        try:
            batched = batch_fn(resolved_ids)
        except Exception:  # health: allow BLE001 -- fall back to per-row reads if batch fails
            batched = None
        if batched is not None:
            for row, sid in zip(rows, resolved_ids):
                facts[row['session_id']] = batched.get(str(sid), (None, False))
    if not facts:
        for row in rows:
            sid = row.get('resolved_id') or row.get('session_id')
            try:
                facts[row['session_id']] = _row_facts(store, sid)
            except Exception:  # health: allow BLE001 -- a row we cannot read keeps the old shape
                facts[row['session_id']] = (None, False)
    inferred = _inferred_projects(store, home, {
        row['session_id']: row.get('resolved_id') or row['session_id']
        for row in rows if not facts.get(row['session_id'], (None, False))[0]})
    facts = {key: (pid or (inferred.get(key) or {}).get('id'), unread) for key, (pid, unread) in facts.items()}
    badges = project_badges(home, (pid for pid, _ in facts.values()))
    manager_bindings = managers(store)
    agents = agents_for(authority, [sid for row in rows for sid in (row['session_id'], row.get('resolved_id'))])
    for row in rows:
        row['agent_name'] = agents.get(row['session_id']) or agents.get(row.get('resolved_id'))
        pid, unread = facts.get(row['session_id'], (None, False))
        row['project'] = badges.get(pid) if pid else None
        row['unread'] = unread
        sid = row.get('resolved_id') or row['session_id']
        if manager_project := is_project_manager(store, sid, bindings=manager_bindings):
            row['project_manager'] = manager_project
    return rows


def _inferred_projects(store, home: Path, targets: dict[str, str]) -> dict[str, dict]:
    """Folder inference for sessions whose membership is ``NULL`` (``""`` means detached and is never
    inferred): ``{row key: project dict}`` from the session's cwd, else its git repo root. Recomputed on
    every read, so a new project or folder re-sorts existing sessions at once. ``targets`` maps the
    caller's key to the session id whose workspace is read."""
    batch_fn = getattr(store.sessions, 'inferable_workspaces_batch', None)
    if not targets or not callable(batch_fn) or not (home / 'projects.db').exists():
        return {}
    try:
        workspaces = batch_fn(list(dict.fromkeys(targets.values())))
        from hermes_cli import projects_db as pdb
        by_path: dict[str, Optional[dict]] = {}
        with _projects(home) as conn:
            for cwd, root in workspaces.values():
                for path in (cwd, root):
                    if path and path not in by_path:
                        found = pdb.project_for_path(conn, path)
                        by_path[path] = found.badge() if found else None
    except Exception:  # health: allow BLE001 -- an unreadable projects.db leaves rows unsorted, never failing the list
        logger.debug('project inference failed', exc_info=True)
        return {}
    out: dict[str, dict] = {}
    for key, sid in targets.items():
        cwd, root = workspaces.get(sid, ('', ''))
        project = by_path.get(cwd) or by_path.get(root)
        if project:
            out[key] = project
    return out


def session_project(authority, session_id: str) -> Optional[dict]:
    store = authority_persistence(authority)
    if is_home(store, session_id):
        return None
    record = store.sessions.get(session_id)
    pid = record.project_id if record is not None else None
    if pid:
        return project_badges(_home(authority), [pid]).get(pid)
    if record is not None and pid is None:
        return _inferred_projects(store, _home(authority), {session_id: session_id}).get(session_id)
    return None


def info_fields(authority, session_id: str) -> dict:
    """The ``session.info`` fields this module owns."""
    home = _home(authority)
    row = assist.try_get(home, session_id)
    out: dict = {'auto_routed': row.get('auto_state') == 'routed'}
    if out['auto_routed']:
        out.update(route_tier=row.get('tier'), route_reason=row.get('reason') or None)
    with contextlib.suppress(Exception):
        out['session_project'] = session_project(authority, session_id)
        out['agent_name'] = agent_name(authority, session_id)
        out['manager_name'] = manager_name(authority, is_project_manager(authority_persistence(authority), session_id))
    return out


def _lineage(session_id: str, rows: list) -> list[str]:
    lineage = {session_id}
    for row in rows:
        if isinstance(row, dict) and row.get('session_id'):
            lineage.add(str(row['session_id']))
    return sorted(lineage)


def _load_submissions(authority, lineage: list[str]) -> dict:
    home = _home(authority)
    if not assist.db_path(home).exists():
        return {}
    try:
        return assist.submissions_for(home, lineage)
    except Exception:  # health: allow BLE001 -- a transcript never fails over its annotation
        return {}


def _apply_annotations(history: list, saved: dict) -> list:
    if not saved:
        return history
    by_text = {row['sent_text']: row for row in saved.values()}
    out = []
    for row in history:
        if isinstance(row, dict) and row.get('role') == 'user':
            meta = row.get('display_metadata') if isinstance(row.get('display_metadata'), dict) else {}
            hit = saved.get(str(meta.get('submission_id') or '')) or by_text.get(_text_of(row))
            if hit and hit['original_text'] != hit['sent_text']:
                row = {**row, 'original_text': hit['original_text'], 'enhanced': bool(hit['enhanced'])}
        out.append(row)
    return out


def annotate_history_and_display(authority, session_id: str, history: list,
                                 build_display) -> tuple[list, Optional[list]]:
    """``original_text``/``enhanced`` on user rows whose stored text is not what the user typed: in *history*,
    and in ``build_display(annotated history)`` when *build_display* is given (else ``None``). The
    submissions are read once when the display rows name the same lineage."""
    lineage = _lineage(session_id, history)
    saved = _load_submissions(authority, lineage)
    annotated = _apply_annotations(history, saved)
    if build_display is None:
        return annotated, None
    projected = build_display(annotated)
    shown_lineage = _lineage(session_id, projected)
    return annotated, _apply_annotations(
        projected, saved if shown_lineage == lineage else _load_submissions(authority, shown_lineage))


def _text_of(row: dict) -> str:
    text = row.get('text')
    if isinstance(text, str):
        return text
    content = row.get('content')
    return content if isinstance(content, str) else ''


# ── session.read / session.set_project ──────────────────────────────────────────────────────


async def read(connection, ref, params):
    if 'session:control' not in connection.actor.capabilities:
        raise AuthorityRefusal('permission_denied')
    if set(params) != {'session_id'} or not isinstance(params['session_id'], str) or not params['session_id']:
        raise AuthorityRefusal('invalid_params')
    store = authority_persistence(connection.authority)

    def mark():
        if store.sessions.get(params['session_id']) is None:
            raise AuthorityRefusal('not_found')
        store.sessions.set_read(params['session_id'], True)
        return {'session_id': params['session_id'], 'unread': False}

    return await asyncio.to_thread(mark)


async def _sidebar(connection, ref, payload: dict):
    """One ``sidebar`` metadata mutation on the user's behalf (fresh request id, current revision)."""
    from gateway.session_mutations import mutate_session
    store = authority_persistence(connection.authority)
    for attempt in range(2):
        record = await asyncio.to_thread(store.sessions.get, ref.session_id)
        if record is None:
            raise AuthorityRefusal('not_found')
        try:
            return await mutate_session(connection.authority, connection.actor, ref, {
                'session_id': ref.session_id, 'request_id': f'assist-{uuid.uuid4().hex}', 'operation': 'sidebar',
                'expected_revision': record.runtime_revision, 'payload': payload})
        except AuthorityRefusal as exc:
            if exc.reason != 'revision_conflict' or attempt:
                raise


async def _assign_detected_project(connection, ref, project: dict) -> bool:
    try:
        await _sidebar(connection, ref, {'project_membership': {'state': 'assigned', 'project_id': project['id']}})
    except AuthorityRefusal as exc:
        store = authority_persistence(connection.authority)
        if exc.reason != 'invalid_project' or not await asyncio.to_thread(is_home, store, ref.session_id):
            raise
        return False  # Home was adopted between project detection and the metadata write.
    return True


async def set_project(connection, ref, params):
    if set(params) != {'session_id', 'project_id'} or not isinstance(params['session_id'], str):
        raise AuthorityRefusal('invalid_params')
    project_id = params['project_id']
    if project_id is not None and (not isinstance(project_id, str) or not project_id.strip()):
        raise AuthorityRefusal('invalid_params', field='project_id')
    membership = {'state': 'assigned', 'project_id': project_id} if project_id else {'state': 'detached'}
    await _sidebar(connection, ref, {'project_membership': membership})
    project = await asyncio.to_thread(session_project, connection.authority, ref.session_id)
    if project_id:
        await asyncio.to_thread(_fix_title, connection.authority, ref.session_id, project)
    _publish(connection.authority, ref.session_id, {'project': project})
    return {'session_id': ref.session_id, 'project': project}


async def archive(connection, ref, params):
    """``session.archive {session_id, archived}`` on the canonical gateway: the verb Desktop's Archive and
    Restore send. Its sidecar handler is unreachable here (session verbs never fall back), so a GPUI
    client's archive was refused; it is the ``sidebar`` mutation the authority already owns."""
    archived = params.get('archived', True)
    if (set(params) - {'session_id', 'archived'} or not isinstance(params.get('session_id'), str)
            or type(archived) is not bool):
        raise AuthorityRefusal('invalid_params')
    await _sidebar(connection, ref, {'archived': archived})
    return {'archived': archived, 'session_key': ref.session_id}


# ── titles ──────────────────────────────────────────────────────────────────────────────────


def _fix_title(authority, session_id: str, project: Optional[dict]) -> None:
    """Strip a leading project name from a title written before the project was known."""
    if not project:
        return
    from agent.title_generator import strip_project_prefix
    store = authority_persistence(authority)
    record = store.sessions.get(session_id)
    if record is None or not record.title:
        return
    fixed = strip_project_prefix(record.title, project['name'])
    if fixed and fixed != record.title:
        source = store.sessions.get_title_source(session_id)
        with contextlib.suppress(Exception):
            store.sessions.set_title(session_id, fixed)
            if source is not None:  # still whoever's title it was, not the person's
                store.sessions.set_title_source(session_id, source)


# ── prompt.submit ───────────────────────────────────────────────────────────────────────────


def _publish(authority, session_id: str, payload: dict, event_type: str = 'session.updated') -> None:
    live = authority.sessions.get(session_id)
    if live is None:
        return
    with contextlib.suppress(Exception):
        live.event_stream.publish(session_id, payload, event_type=event_type)


def _gather(authority, session_id: str, config: dict) -> dict:
    """Everything the helper prompts read, in one off-loop pass."""
    from agent import auto_route
    from gateway.project_intent import facts_of
    from hermes_cli import projects_db as pdb
    from persistence.conversation.messages import TranscriptRead
    from persistence.conversation.sessions import SessionOrder, SessionQuery, SessionWindow
    store, home = authority_persistence(authority), _home(authority)
    record = store.sessions.get(session_id)
    projects, cached_repos = [], []
    with contextlib.suppress(Exception), _projects(home) as conn:
        projects = [facts_of(p) for p in pdb.list_projects(conn)]
        cached_repos = [r['root'] for r in pdb.list_discovered_repos(conn)]
    titles = []
    with contextlib.suppress(Exception):
        entries = store.sessions.list_sessions(
            SessionQuery(order=SessionOrder.LAST_ACTIVE, min_message_count=1, include_children=False),
            SessionWindow(limit=_TITLE_WINDOW), compact_rows=True, include_preview=False)
        excluded = shelved_sessions(home) | {session_id}
        titles = [e.session.title for e in entries if e.session.title and e.session.session_id not in excluded]
    history = []
    with contextlib.suppress(Exception):
        rows = store.messages.read_transcript(session_id, TranscriptRead(limit=12, latest=True, include_lineage=True))
        history = [{'role': r.role, 'content': r.content} for r in rows if r.role in ('user', 'assistant')]
    return {'record': record, 'projects': projects, 'titles': titles, 'history': history,
            'repos': auto_route.dev_repos(config, cached_repos), 'assist': assist.try_get(home, session_id),
            'is_home': is_home(store, session_id)}


def _quota(config: dict) -> Optional[dict]:
    from hermes_cli import fork_subscriptions as subscriptions
    with contextlib.suppress(Exception):
        return subscriptions.summary(config)  # cached; never waits on the hot path
    return None


def _resolve_project(store, session_id, assessment, facts, message: str, direct=None) -> tuple[Optional[dict], bool]:
    """``(project dict, created)`` for the helper's verdict. A new project also needs the code-side
    evidence: the message names it, and it is a repo in the dev folders or recurs in recent titles."""
    from agent import auto_route
    from hermes_cli import projects_db as pdb
    if is_home(store, session_id):
        return None, False  # this chat may have become Home while a helper was in flight
    home = Path(store.scope.profile_dir)
    if direct:
        from gateway.project_intent import ensure_project
        with _projects(home) as conn:
            return ensure_project(conn, direct)
    if assessment is None or assessment.project_match == 'none':
        return None, False
    with _projects(home) as conn:
        found = pdb.find_by_name(conn, assessment.project_name)
        if found is not None:
            return found.to_dict(), False
        if assessment.project_match != 'new':
            return None, False
        if not (auto_route.named_in(assessment.project_name, message)
                and auto_route.is_frequent(assessment.project_name, repos=facts['repos'], titles=facts['titles'])):
            return None, False
        name = auto_route.canonical_name(assessment.project_name, facts['repos'])
        from gateway.project_intent import ensure_project
        return ensure_project(conn, name)


def project_block(project: dict) -> str:
    """The project context, delivered like a loaded skill: a ``<project>`` block the titler strips
    (``agent.title_generator._CONTROL_WRAPPERS``)."""
    lines = ['<project>', f'This conversation is part of the user\'s {project["name"]} project.']
    if (project.get('instructions') or '').strip():
        lines += ['Their instructions for work in this project:', project['instructions'].strip()]
    lines.append('</project>')
    return '\n'.join(lines)


def without_project_block(text: str) -> str:
    """*text* as the person sent it, without the ``project_block`` a chat's first message is saved with."""
    if not text.startswith("<project>\nThis conversation is part of the user's "):
        return text
    _, closed, said = text.partition('\n</project>\n')
    return said.lstrip('\n') if closed else text


def _capable_choice(config: dict, choice, seat, offered):
    """``choice`` on a seat that can run its model: the quota-picked seat stays when it can, else the
    tier's model moves to a seat that can (Fable to the plan that has it), else the tier steps down."""
    from dataclasses import replace
    from agent import auto_route
    from hermes_cli.seat_capability import seat_for
    from hermes_cli import fork_subscriptions as subscriptions
    while choice.tier is not None and choice.provider in subscriptions.CLAUDE_SEATS:
        moved = seat_for(config, choice.model, choice.provider)
        if moved is not None:
            return replace(choice, provider=moved.seat)
        lower = auto_route.TIERS[choice.tier]['lower']
        choice = auto_route.pick_route(lower, seat, offered, choice.reason) if lower else replace(choice, tier=None)
    return choice


async def _apply_route(connection, ref, config: dict, assessment, quota) -> Optional[dict]:
    """Pin the tier's model on the session's seat. Returns the info fields to publish, or None."""
    from agent import auto_route, helper_model
    from hermes_cli import fork_subscriptions as subscriptions
    home = _home(connection.authority)
    provider, model, effort = await asyncio.to_thread(_frozen_route, connection.authority, ref.session_id)
    seat = (provider, model, effort or 'medium')
    if provider not in subscriptions.ROUTES:
        await asyncio.to_thread(assist.update, home, ref.session_id, auto_state='fallback')
        return None
    offered = await asyncio.to_thread(helper_model._catalog_models, config, block=False)
    choice = auto_route.pick_route(assessment.tier if assessment else None, seat, offered,
                                   assessment.reason if assessment else '')
    choice = await asyncio.to_thread(_capable_choice, config, choice, seat, offered)
    if choice.tier is None:
        await asyncio.to_thread(assist.update, home, ref.session_id, auto_state='fallback')
        return None
    if (choice.provider, choice.model, choice.effort) != (provider, model, effort):
        from gateway.session_mutations import mutate_session
        record = await asyncio.to_thread(authority_persistence(connection.authority).sessions.get, ref.session_id)
        try:
            await mutate_session(connection.authority, connection.actor, ref, {
                'session_id': ref.session_id, 'request_id': f'auto-route-{uuid.uuid4().hex}', 'operation': 'model',
                'expected_revision': record.runtime_revision, 'expected_generation': record.runtime_generation,
                'payload': {'model': choice.model, 'provider': choice.provider, 'reasoning': choice.effort}})
        except AuthorityRefusal as exc:
            logger.info('auto route for %s kept the creation pin: %s', ref.session_id, exc.reason)
            await asyncio.to_thread(assist.update, home, ref.session_id, auto_state='fallback')
            return None
        except Exception:  # health: allow BLE001 -- a failed projection after the commit still pinned it
            logger.warning('auto route for %s: model change projection failed', ref.session_id, exc_info=True)
            _, model_now, effort_now = await asyncio.to_thread(
                _frozen_route, connection.authority, ref.session_id)
            if (model_now, effort_now) != (choice.model, choice.effort):
                await asyncio.to_thread(assist.update, home, ref.session_id, auto_state='fallback')
                return None
    await asyncio.to_thread(assist.update, home, ref.session_id, auto_state='routed', provider=choice.provider,
                            model=choice.model, effort=choice.effort, tier=choice.tier, reason=choice.reason)
    return {'auto_routed': True, 'route_tier': choice.tier, 'route_reason': choice.reason or None,
            'provider': choice.provider, 'model': choice.model, 'reasoning_effort': choice.effort}


async def prepare_submit(connection, ref, params: dict) -> dict:
    """The ``prompt.submit`` params to admit. Never raises for a helper failure: the original goes through."""
    authority = connection.authority
    enhance = params.pop('enhance', False)
    if type(enhance) is not bool:
        raise AuthorityRefusal('invalid_params', field='enhance')
    text = params.get('text')
    input_id = params.get('submission_id') or params.get('input_id')
    if not isinstance(text, str) or not isinstance(input_id, str) or not input_id:
        return params
    try:
        source = await asyncio.to_thread(_policy_source, authority, ref.session_id)
    except Exception:  # health: allow BLE001 -- an unreadable policy is no GUI chat
        source = None
    if not params.get('display_kind'):
        await correct_seat(connection, ref)
    if source not in _GUI_SOURCES or params.get('display_kind') or params.get('api_text') or params.get('finite'):
        return params
    home = _home(authority)
    done = await asyncio.to_thread(assist.submission, home, ref.session_id, input_id)
    if done is not None:  # a retry of the same input: admit exactly what was decided the first time
        return _with_text(params, done['original_text'], done['sent_text'])
    try:
        return await _prepare(connection, ref, params, text, input_id, enhance)
    except AuthorityRefusal:
        raise
    except Exception:  # health: allow BLE001 -- an assist never costs the user their message
        logger.warning('session assist failed for %s; admitting the prompt as typed', ref.session_id, exc_info=True)
        return params


def _seat_correction(authority, session_id):
    """``(seat, model, note)`` when the chat's seat cannot run its model and another seat can, else None."""
    from gateway.session_policy import policy_for_source, profile_config
    from gateway.session_subscriptions import THREAD_ROUTE
    from hermes_cli import fork_subscriptions as subscriptions
    from hermes_cli.seat_capability import seat_for, switch_note
    live = authority.sessions.get(session_id)
    policy = policy_for_source(authority.runner, live.source) if live and live.source else None
    if policy is not None and THREAD_ROUTE in policy.config(secrets=False):
        return None  # Delegated turns validate the pinned login instead of finding a different seat.
    provider, model, _ = _frozen_route(authority, session_id)
    if provider not in subscriptions.CLAUDE_SEATS or not model:
        return None
    moved = seat_for(profile_config(authority), model, provider)
    if moved is None or not moved.switched:
        return None
    return moved.seat, model, switch_note(moved.seat, model)


async def correct_seat(connection, ref) -> None:
    """Before a message is admitted on an idle chat, move a seat that cannot run the chat's model (a
    refusal learned on an earlier turn, a resumed chat, another client's pick) to one that can, and
    tell the viewer in one quiet line. The per-turn resolver already runs the turn on a capable seat;
    this makes the chat itself say so. Never blocks the message."""
    authority = connection.authority
    try:
        if authority._handle(ref).execution_state == 'running':
            return  # a follow-up joins the running turn, which already resolved its seat
        found = await asyncio.to_thread(_seat_correction, authority, ref.session_id)
        if found is None:
            return
        seat, model, note = found
        from gateway.session_mutations import mutate_session
        record = await asyncio.to_thread(authority_persistence(authority).sessions.get, ref.session_id)
        await mutate_session(authority, connection.actor, ref, {
            'session_id': ref.session_id, 'request_id': f'seat-{uuid.uuid4().hex}', 'operation': 'model',
            'expected_revision': record.runtime_revision, 'expected_generation': record.runtime_generation,
            'payload': {'model': model, 'provider': seat}})
    except Exception:  # health: allow BLE001 -- the turn's own resolver still picks a capable seat
        logger.info('seat correction for %s skipped', ref.session_id, exc_info=True)
        return
    _publish(authority, ref.session_id, {'provider': seat, 'model': model, 'route_notice': note})


def _with_text(params: dict, original: str, sent: str) -> dict:
    if sent == original:
        return params
    out = {**params, 'text': sent}
    out.pop('typed_style', None)  # no longer the unchanged typed draft
    return out


async def _prepare(connection, ref, params, text, input_id, enhance, *, triage=False):
    from agent import auto_route, prompt_enhancer
    from gateway.session_policy import profile_config
    authority, home = connection.authority, _home(connection.authority)
    store = authority_persistence(authority)
    if await asyncio.to_thread(is_project_manager, store, ref.session_id):
        return params  # The manager gets a bounded project block as turn guidance.
    config = await asyncio.to_thread(profile_config, authority)
    facts = await asyncio.to_thread(_gather, authority, ref.session_id, config)
    record = facts['record']
    if record is None:
        return params
    first = not (record.message_count or 0)
    state = facts['assist'].get('auto_state')
    route_now = triage or (first and state == 'pending')
    stored_pid = '' if facts['is_home'] else record.project_id  # None permits project detection.
    detect_now = stored_pid is None and (facts['assist'].get('project_checks') or 0) < assist.PROJECT_CHECK_LIMIT
    # A prompt sent while a turn runs is a follow-up to it (it queues or steers): sent as typed.
    running = False
    with contextlib.suppress(Exception):
        running = authority._handle(ref).execution_state == 'running'
    running = running or bool(params.get('queued'))
    from gateway.project_intent import explicit_name
    direct = explicit_name(text, facts) if stored_pid is None and not running else None
    quota = await asyncio.to_thread(_quota, config)
    current = None
    if stored_pid:
        current = next((p for p in facts['projects'] if p['id'] == stored_pid), None)

    async def assessment():
        if not (route_now or (detect_now and first and not direct)):
            return None
        return await asyncio.to_thread(auto_route.assess, config, text, projects=facts['projects'],
                                       repos=facts['repos'], titles=facts['titles'], quota=quota)

    async def enhancement():
        if not enhance:
            return None
        return await asyncio.to_thread(prompt_enhancer.enhance, config, text, history=facts['history'],
                                       project=current, running=running, quota=quota)

    verdict, enhanced = await asyncio.gather(assessment(), enhancement())
    updates: dict = {}
    if route_now:
        routed = await _apply_route(connection, ref, config, verdict, quota)
        if routed:
            updates.update(routed)
    if direct or (first and detect_now):
        await asyncio.to_thread(assist.bump_project_checks, home, ref.session_id)
        project, created = await asyncio.to_thread(_resolve_project, store, ref.session_id, verdict, facts, text, direct)
        if project is not None and await _assign_detected_project(connection, ref, project):
            current = project
            updates.update(project={'id': project['id'], 'name': project['name'], 'color': project['color']},
                           project_created=created)
    elif detect_now and not first:
        _spawn_recheck(connection, ref, config, text, facts, quota)
    if current is not None and await asyncio.to_thread(is_home, store, ref.session_id):
        # A project-aware rewrite may have finished after this ordinary chat became Home.
        current = enhanced = None
        updates.pop('project', None)
        updates.pop('project_created', None)
    sent = enhanced.text if enhanced is not None and enhanced.enhanced else text
    if current is not None:
        digest = assist.project_digest(current['id'], current.get('instructions') or '')
        if facts['assist'].get('project_sent') != digest:
            sent = project_block(current) + '\n\n' + sent
            await asyncio.to_thread(assist.update, home, ref.session_id, project_sent=digest)
    if sent != text or enhance:
        await asyncio.to_thread(assist.record_submission, home, ref.session_id, input_id, text, sent,
                                enhanced=bool(enhanced and enhanced.enhanced))
    if enhanced is not None and enhanced.enhanced:
        _publish(authority, ref.session_id, {'session_id': ref.session_id, 'input_id': input_id, 'prompt_id': input_id,
                                             'text': enhanced.text, 'original_text': text}, 'prompt.enhanced')
    if updates:
        _publish(authority, ref.session_id, updates)
    return _with_text(params, text, sent)


def _spawn_recheck(connection, ref, config, text, facts, quota) -> None:
    """A project-less chat's later prompt: look again off the submit path (never delays the turn).
    The project block reaches the agent with the next prompt."""
    async def run():
        from agent import auto_route
        home = _home(connection.authority)
        await asyncio.to_thread(assist.bump_project_checks, home, ref.session_id)
        verdict = await asyncio.to_thread(auto_route.assess, config, text, projects=facts['projects'],
                                          repos=facts['repos'], titles=facts['titles'], quota=quota)
        project, created = await asyncio.to_thread(
            _resolve_project, authority_persistence(connection.authority), ref.session_id, verdict, facts, text)
        if project is None:
            return
        record = await asyncio.to_thread(authority_persistence(connection.authority).sessions.get, ref.session_id)
        if record is None or record.project_id is not None:  # set by hand meanwhile: it sticks
            return
        if not await _assign_detected_project(connection, ref, project):
            return
        badge = {'id': project['id'], 'name': project['name'], 'color': project['color']}
        await asyncio.to_thread(_fix_title, connection.authority, ref.session_id, badge)
        _publish(connection.authority, ref.session_id, {'project': badge, 'project_created': created})

    task = asyncio.get_running_loop().create_task(run())
    _RECHECKS.add(task)
    task.add_done_callback(_recheck_done)


_RECHECKS: set = set()


def _recheck_done(task) -> None:
    _RECHECKS.discard(task)
    if not task.cancelled() and task.exception() is not None:
        logger.info('project re-check failed', exc_info=task.exception())


def after_admission(connection, ref, text='') -> None:
    """The submitter is looking at the chat: its watermark moves to now."""
    with contextlib.suppress(Exception):
        authority_persistence(connection.authority).sessions.set_read(ref.session_id, True)
    from gateway.project_board_sessions import sync_membership
    try:
        sync_membership(connection.authority, ref.session_id, text if isinstance(text, str) else '')
    except Exception:  # health: allow BLE001 -- the prompt is already admitted; board filing must not refuse it
        logger.warning('board filing failed for admitted prompt in %s', ref.session_id, exc_info=True)
