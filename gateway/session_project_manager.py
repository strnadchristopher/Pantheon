"""One durable coordinating conversation per project in an owner's profile."""
import asyncio
from functools import partial
import json
import os

from pydantic import ValidationError

from gateway.owner_identity import host_owner_subject, same_owner
from gateway.project_board_sessions import database
from gateway.session_authorities import async_owner_scope, require_serving
from gateway.session_persistence import authority_persistence
from gateway.session_runtime_workers import track_mutation, tracked_write
from hermes_cli import projects_db
from hermes_cli.project_board import now
from persistence.authority.bindings import local_session_id
from persistence.authority.vocabulary import PROJECT_MANAGER_SESSION_PREFIX as _KEY
from persistence.core.errors import AuthorityRefusal
from tui_gateway.contracts.project_board import ManagerResolveParams

NOTE_PRODUCER = 'project-manager-note'
UPDATE_PRODUCER = 'project-manager-update'


def managers(store):
    """Map logical session IDs to projects within this profile."""
    return {entry.value: entry.key[len(_KEY):] for entry in store.state_meta.list_prefix(_KEY)}


def is_project_manager(store, session_id, *, bindings=None):
    bindings = managers(store) if bindings is None else bindings
    if not bindings or session_id in bindings:
        return bindings.get(session_id)
    row = store.sessions.get(session_id)
    return bindings.get(row.chat_id) if row is not None else None


def get_project(authority, project_id):
    with database(authority) as db:
        project = projects_db.get_project(db, project_id)
    if project is None or project.archived:
        raise AuthorityRefusal('not_found', field='project_id')
    return project


def active_projects(authority):
    if not (authority_persistence(authority).scope.profile_dir / 'projects.db').is_file():
        return []
    with database(authority) as db:
        return projects_db.list_projects(db)


def short_line(value, limit):
    return ' '.join((value or '').split())[:limit]


def board_snapshot(cards):
    """Keep live work first and retain the newest Done cards in the remaining space."""
    done = sorted((card for card in cards if card['status'] == 'done'),
                  key=lambda card: card.get('moved_at') or 0, reverse=True)
    ordered = [card for card in cards if card['status'] != 'done'] + done
    snapshot = []
    at_now = now()
    for card in ordered[:40]:
        at = card.get('moved_at') or card.get('created_at')
        entry = {'card': short_line(card['id'], 160), 'title': short_line(card['title'], 80),
                 'status': card['status'], 'age': max(0, at_now - at) if at else None}
        for key, limit in (('session_id', 160), ('activity', 120), ('detail', 160)):
            if value := card.get(key):
                entry['session' if key == 'session_id' else key] = short_line(value, limit)
        if pr := card.get('pr'):
            entry['pr'] = {'number': pr.get('number'), 'url': short_line(pr.get('url'), 240)}
        if len(json.dumps([*snapshot, entry], ensure_ascii=False)) > 6000:
            break
        snapshot.append(entry)
    return snapshot


async def resolve_rpc(connection, ref, params):
    try:
        request = ManagerResolveParams.model_validate(params, strict=True)
    except ValidationError as exc:
        raise AuthorityRefusal('invalid_params', field=str(exc.errors()[0]['loc'][0])) from exc
    return await resolve(connection.authority, connection.actor, request.project_id)


async def resolve(authority, actor, project_id):
    require_serving(authority)
    if actor.profile_id != authority.profile_id:
        raise AuthorityRefusal('profile_mismatch')
    if 'session:read' not in actor.capabilities or not same_owner(host_owner_subject(), actor.subject):
        raise AuthorityRefusal('permission_denied')
    result = await asyncio.shield(track_mutation(authority, _resolve(authority, actor, project_id)))
    from gateway.session_project_manager_supervisor import start_supervisor
    start_supervisor(authority)
    return result


async def _resolve(authority, actor, project_id):
    from gateway.session_local import commit_local_session, stage_local_session
    from gateway.session_local_migration import resolve_local_target
    from gateway.session_local_recovery import restore_local_session
    from gateway.session_local_title import title_new_session

    lock = authority.__dict__.setdefault('_project_manager_resolve_lock', asyncio.Lock())
    async with async_owner_scope(authority), lock:
        project = await asyncio.to_thread(get_project, authority, project_id)
        store = authority_persistence(authority)
        key = _KEY + project.id
        saved = await asyncio.to_thread(store.state_meta.get, key)
        if saved:
            ref = resolve_local_target(authority, actor, store.lineage.tip(saved))
            sync_workspace(authority, ref.session_id, project.primary_path)
            return {'session_id': ref.session_id, 'created': False}
        if 'session:create' not in actor.capabilities:
            raise AuthorityRefusal('permission_denied')
        # A fixed request recovers a creation committed just before its pointer.
        request_id = 'project-manager:' + project.id
        sid = local_session_id(authority.profile_id, actor.subject, request_id)
        params = dict(source='gui', request_id=request_id, project_id=project.id, follow_profile_config=True)
        if project.primary_path:
            params.update(cwd=project.primary_path, cwd_explicit=True)
        staged = stage_local_session(authority, actor, params, hidden=True)
        if isinstance(staged, dict):
            await tracked_write(authority, partial(commit_local_session, store, epoch=authority.epoch, receipt=staged))
            ref = restore_local_session(authority, sid)
        else:
            ref = staged
        title = await asyncio.to_thread(store.sessions.next_title_in_lineage, 'Project Manager')
        if not store.sessions.get(sid).title:
            await tracked_write(authority, partial(title_new_session, authority, ref, title))
        await tracked_write(authority, partial(store.state_meta.set, key, sid))
        return {'session_id': ref.session_id, 'created': isinstance(staged, dict)}


def sync_workspace(authority, sid, folder):
    if not folder or (live := authority.sessions.get(sid)) is None:
        return
    from gateway.session_policy import policy_for_source
    from hermes_constants import translate_cwd_for_wsl_backend
    policy = policy_for_source(authority.runner, live.source)
    if policy and os.path.normcase(policy.cwd) != os.path.normcase(translate_cwd_for_wsl_backend(folder)):
        # The owner applies a workspace change under the normal FIFO gates.
        live.pending_workspace = folder
