"""``prompt.retry_with``: send the failed prompt again on another subscription, in one call (G4).

A spent or signed-out login fails the turn with ``error_surface.kind`` and ``alternatives`` (the logins that
could take it). The client offers "Try again with <label>?"; yes sends this. The gateway switches the
chat's model to that login and admits the same text under the caller's ``request_id``.
The rewind and admission share one transaction. A refused admission preserves the transcript.

Idempotent: a repeated call with the same ``request_id`` (a reconnect mid-call) answers the admission it
already made instead of rewinding a second prompt.
"""
from __future__ import annotations

import asyncio

from persistence.authority.admissions import CarrierRewind, RetryRewriteRefused
from persistence.core.errors import AuthorityRefusal
from session_rules.turns import sanitize_context

from gateway.session_persistence import authority_persistence
from gateway.usage_hold.rpc import claimed_retry

_FIELDS = {'session_id', 'route', 'model', 'request_id', 'profile', 'cold_compaction'}


def _last_prompt(store, session_id):
    """``(row id, text)`` of the newest user prompt, or None. A prompt with attachments is refused:
    the client still holds the files and resends it itself."""
    from persistence.conversation.messages import TranscriptRead
    rows = store.messages.read_transcript(session_id, TranscriptRead(latest=True, limit=40))
    for row in reversed(rows):
        if row.role != 'user':
            continue
        meta = row.display_metadata or {}
        if meta.get('model_only') or row.display_kind not in (None, '', 'user'):
            continue
        if meta.get('attachments') or not isinstance(row.content, str):
            raise AuthorityRefusal('invalid_params', field='session_id',
                                   detail='the last prompt had attachments; send it again from the composer')
        return row.id, row.content
    return None


def _retry_plan(store, session_id):
    active_ids = tuple(store.messages.active_message_ids(session_id))
    prompt = _last_prompt(store, session_id)
    if prompt is None:
        raise AuthorityRefusal('not_found', field='session_id', detail='there is no prompt to send again')
    row_id, text = prompt
    if row_id not in active_ids:
        raise AuthorityRefusal('stale_generation')
    return text, CarrierRewind(session_id, row_id, active_ids, sanitize_context(text).strip(),
                               preserve_compaction_handoff=False)


async def retry_with(connection, ref, params):
    if set(params) - _FIELDS:
        raise AuthorityRefusal('invalid_params')
    sid, route, request_id = params.get('session_id'), params.get('route'), params.get('request_id')
    model = params.get('model')
    for name, value in (('session_id', sid), ('route', route), ('request_id', request_id)):
        if not isinstance(value, str) or not value or len(value) > 256:
            raise AuthorityRefusal('invalid_params', field=name)
    if model is not None and not (isinstance(model, str) and model):
        raise AuthorityRefusal('invalid_params', field='model')
    cold = params.get('cold_compaction')
    if cold is not None and cold not in ('send', 'compact'):
        raise AuthorityRefusal('invalid_params', field='cold_compaction')
    authority = connection.authority
    authority.authorize(connection.actor, ref, 'session:submit')
    store = authority_persistence(authority)
    if (done := await asyncio.to_thread(store.admissions.find, principal_id=connection.actor.subject,
                                        session_id=sid, request_id=request_id)) is not None:
        return {'admission_id': done.admission_id, 'status': done.status, 'session_id': sid, 'route': route,
                'replayed': True}
    if cold is not None:
        return await _resend_held(connection, ref, store, sid, route, request_id, cold)

    async def run(offered_model):
        return await _retry(connection, ref, store, sid, route, model or offered_model, request_id)
    return await claimed_retry(connection, ref, route, request_id, run)


async def _retry(connection, ref, store, sid, route, model, request_id):
    authority = connection.authority
    if model is None:
        from gateway.run import _profile_runtime_scope
        from gateway.session_subscriptions import usable_routes
        from hermes_cli.config import load_config
        from pathlib import Path

        def pick():
            with _profile_runtime_scope(Path(authority.profile_id)):
                return next((item['model'] for item in usable_routes(load_config()) if item['route'] == route), None)
        model = await asyncio.to_thread(pick)
        if model is None:
            raise AuthorityRefusal('model_resolution_failed', field='route',
                                   detail='that subscription has no model it can use right now')
    text, rewind = await asyncio.to_thread(_retry_plan, store, sid)
    request = {'session_id': sid, 'input_id': request_id, 'text': text}
    connection.submission(ref, request, use_staged_images=False)
    row = await asyncio.to_thread(store.sessions.get, sid)
    if row is None:
        raise AuthorityRefusal('not_found', field='session_id')
    await connection.mutate(ref, {
        'session_id': sid, 'request_id': f'{request_id}:model', 'operation': 'model',
        'expected_revision': row.runtime_revision, 'expected_generation': row.runtime_generation,
        'payload': {'provider': route, 'model': model}})
    try:
        receipt = await connection.submit(ref, request, _retry_rewrite=rewind)
    except RetryRewriteRefused as exc:
        raise AuthorityRefusal('stale_generation', detail='The chat changed before the retry could start') from exc
    return {**receipt, 'session_id': sid, 'route': route, 'model': model}


async def _resend_held(connection, ref, store, sid, route, request_id, cold):
    """Send a held cold message again on the chat's own route, with the user's choice for it
    (``agent/cold_compaction.py``): uncompacted, or compacting once more."""
    from pathlib import Path

    from agent.cold_compaction import record_choice
    from gateway.run import _profile_runtime_scope
    text, rewind = await asyncio.to_thread(_retry_plan, store, sid)

    def remember():
        with _profile_runtime_scope(Path(connection.authority.profile_id)):
            record_choice(sid, cold)
    await asyncio.to_thread(remember)
    request = {'session_id': sid, 'input_id': request_id, 'text': text}
    connection.submission(ref, request, use_staged_images=False)
    try:
        receipt = await connection.submit(ref, request, _retry_rewrite=rewind)
    except RetryRewriteRefused as exc:
        raise AuthorityRefusal('stale_generation', detail='The chat changed before the message could be sent') from exc
    return {**receipt, 'session_id': sid, 'route': route}


def handlers(connection):
    from functools import partial
    return {'prompt.retry_with': partial(retry_with, connection)}
