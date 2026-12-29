"""One durable Home conversation per owning profile, shared by every viewer.

The metadata stores identity, never a copy of history. A client's old Home is only
an adoption candidate before the first resolution. Losing candidates stay intact.
"""
import asyncio
from functools import partial
import json

from gateway.owner_identity import host_owner_subject, same_owner
from gateway.session_authorities import async_owner_scope
from gateway.session_contract import SessionActor
from gateway.session_persistence import authority_persistence
from persistence.authority.vocabulary import HOME_SESSION_KEY, LEGACY_LOCAL_SOURCES
from persistence.core.errors import AuthorityRefusal

HOME_REQUEST = 'shared-home-v1'
COMPLETION_PRODUCER = 'home-completion'
PROJECT_NOTE_PRODUCER = 'home-project-note'


async def resolve_resume(authority, actor, ref, params):
    if type(params['home']) is not bool:
        raise AuthorityRefusal('invalid_params', field='home')
    if not params['home']:
        return ref
    if any(key in params for key in ('title', 'latest', 'editor', 'api_key')):
        raise AuthorityRefusal('invalid_params', field='home')
    if not isinstance(ref.session_id, str):
        raise AuthorityRefusal('invalid_params', field='session_id')
    return await resolve(authority, actor, ref.session_id)


async def resolve(authority, actor, candidate=''):
    from gateway.session_runtime_workers import track_mutation
    from gateway.session_project_manager_supervisor import start_supervisor
    if actor.profile_id != authority.profile_id:
        raise AuthorityRefusal('profile_mismatch')
    if 'session:read' not in actor.capabilities or not same_owner(host_owner_subject(), actor.subject):
        raise AuthorityRefusal('permission_denied')
    # A transport disconnect must not release the resolution lock halfway through publication.
    ref = await asyncio.shield(track_mutation(authority, _resolve(authority, actor, candidate)))
    start_supervisor(authority)
    return ref


def _configured_local_home():
    from gateway.config import Platform, load_gateway_config
    target = load_gateway_config().get_home_channel(Platform.LOCAL)
    return target.chat_id if target is not None else ''


async def _resolve(authority, actor, candidate):
    from gateway.session_local import commit_local_session, stage_local_session
    from gateway.session_local_adoption import adopt_before_restore
    from gateway.session_local_migration import resolve_local_target
    from gateway.session_local_recovery import restore_local_session
    from gateway.session_project_manager import is_project_manager
    from gateway.session_runtime_workers import tracked_write

    lock = getattr(authority, '_home_resolve_lock', None)
    if lock is None:
        lock = authority._home_resolve_lock = asyncio.Lock()
    async with lock:
        store = authority_persistence(authority)
        saved = await asyncio.to_thread(store.state_meta.get, HOME_SESSION_KEY)
        if saved:
            # Reset/compression keep their logical root. A stale client cannot replace the pointer.
            if saved not in authority.sessions:
                await adopt_before_restore(authority, saved)
            ref = resolve_local_target(authority, actor, store.lineage.tip(saved))
            await tracked_write(authority, partial(_bind_home, authority, ref.session_id))
            return ref
        if 'session:create' not in actor.capabilities:
            raise AuthorityRefusal('permission_denied')
        ref = None
        configured = await asyncio.to_thread(_configured_local_home)
        for session_id in dict.fromkeys((configured, candidate)):
            if not session_id:
                continue
            row = store.sessions.get(session_id)
            eligible = LEGACY_LOCAL_SOURCES | {'local'} if session_id == configured else {'gui', 'desktop', 'local'}
            if (row is not None and not row.archived and row.source in eligible
                    and not is_project_manager(store, session_id)):
                try:
                    await adopt_before_restore(authority, row.chat_id or session_id)
                    ref = resolve_local_target(authority, actor, store.lineage.tip(session_id))
                    break
                except AuthorityRefusal as exc:
                    if exc.reason not in {'not_found', 'permission_denied'}:
                        raise
        if ref is None:
            # A fixed owner-generated request makes a crash between creation and
            # metadata commit recover the same route, even before its first turn.
            staged = stage_local_session(authority, actor, {
                'source': 'gui', 'request_id': HOME_REQUEST, 'follow_profile_config': True,
            }, hidden=True)
            if isinstance(staged, dict):
                await tracked_write(authority, partial(
                    commit_local_session, store, epoch=authority.epoch, receipt=staged))
                ref = restore_local_session(authority, staged['session_id'])
            else:
                ref = staged
        await tracked_write(authority, partial(_bind_home, authority, ref.session_id))
        return ref


def _bind_home(authority, session_id):
    from gateway.project_board_sessions import detach_home_cards
    lineage = authority_persistence(authority).sessions.bind_home(session_id)
    detach_home_cards(authority, lineage)


def is_home(store, session_id):
    saved = store.state_meta.get(HOME_SESSION_KEY)
    if not saved or session_id == saved:
        return bool(saved)
    row = store.sessions.get(session_id)
    return row is not None and row.chat_id == saved


async def admit_attention(authority, job, text, *, task=None):
    """Finished agent output enters the ordinary local FIFO once per execution."""
    metadata = {'home_result': True}
    reference = {key: value for key, value in (('job', job.get('id')), ('session', job.get('session_id')))
                 if isinstance(value, str) and value}
    if task is not None:
        metadata['home_task'] = task
    elif reference:
        metadata['home_routine'] = reference
    return await _admit_home(authority, 'home:' + str(job['execution_id']), text, metadata, 'cron')


async def admit_completion(authority, batch_id, text):
    """Queue one Home-authored response turn for this batch."""
    lock = authority.__dict__.setdefault('_home_completion_lock', asyncio.Lock())
    async with async_owner_scope(authority), lock:
        store = authority_persistence(authority)
        sid = await asyncio.to_thread(store.state_meta.get, HOME_SESSION_KEY)
        if sid:
            pending = await asyncio.to_thread(store.admissions.list, session_id=sid)
            for row in pending:
                descriptor = row.payload.get('local_automation_v1') or {}
                identity = descriptor.get('identity', '')
                if identity.startswith(f'["{COMPLETION_PRODUCER}",'):
                    return json.loads(identity)[2] == batch_id
        return await _admit_home(authority, batch_id, text, {'home_result': True}, COMPLETION_PRODUCER)


async def completion_admission(authority, batch_id):
    """The turn :func:`admit_completion` queued for *batch_id*, or None."""
    from gateway.session_automation import route_wake_identity
    store = authority_persistence(authority)
    sid = await asyncio.to_thread(store.state_meta.get, HOME_SESSION_KEY)
    live = authority.sessions.get(sid)
    if live is None:
        return None
    identity = route_wake_identity(authority.runner, live.source, COMPLETION_PRODUCER, batch_id)
    rows = await asyncio.to_thread(store.admissions.match, session_id=sid,
                                   principal_id='automation:' + live.route, request_id=identity)
    return rows[-1] if rows else None


async def admit_project_note(authority, identity, note):
    return await _admit_home(authority, identity, f"{note['name']}: {note['line']}",
                             {'home_result': True, 'home_project': note}, PROJECT_NOTE_PRODUCER)


async def _admit_home(authority, request_id, text, metadata, producer):
    from gateway.session_automation import route_wake_identity
    from gateway.session_cron import _admit_local_delivery
    actor = SessionActor(host_owner_subject(), authority.profile_id,
                         frozenset({'session:read', 'session:create'}), 'home-delivery')
    async with async_owner_scope(authority):
        ref = await resolve(authority, actor)
        try:
            return await _admit_local_delivery(
                authority, ref.session_id, text, metadata, request_id=request_id, producer=producer)
        except AuthorityRefusal as exc:
            if exc.reason != 'admission_conflict':
                raise
            # An acknowledgment lost before a reset can replay with a different physical target.
            # The same execution or task phase already belongs to this logical Home.
            live = authority.sessions[ref.session_id]
            identity = route_wake_identity(authority.runner, live.source, producer, request_id)
            matches = await asyncio.to_thread(authority_persistence(authority).admissions.match,
                session_id=ref.session_id, principal_id='automation:' + live.route, request_id=identity)
            task = metadata.get('home_task')
            for row in matches:
                saved = row.payload.get('local_automation_v1') or {}
                # A project's display name or viewer presence may change after the commit.
                if producer in {PROJECT_NOTE_PRODUCER, COMPLETION_PRODUCER} and saved.get('identity') == identity:
                    return True
                if saved.get('home_result') is True and (
                        row.payload.get('text') == text if task is None else saved.get('home_task') == task):
                    return True
            raise


def deliver_attention(home, job, text):
    """Called by the scheduler's delivery worker, already bound to its profile."""
    from gateway.session_cron import owner_for_home
    owner = owner_for_home(home)
    if owner is None:
        raise RuntimeError('Home attention delivery requires its owning gateway')
    authority, loop = owner
    admitted = asyncio.run_coroutine_threadsafe(admit_attention(authority, job, text), loop).result(timeout=60)
    if not admitted:
        raise RuntimeError('Home attention delivery was not admitted')


def is_home_session(home, session_id):
    from persistence_assembly import open_persistence, profile_scope
    with open_persistence(profile_scope(home=home)) as store:
        return is_home(store, session_id)
