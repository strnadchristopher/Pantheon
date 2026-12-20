"""``prompt.retry_with``: send the failed prompt again on another subscription, in one call (G4).

A spent or signed-out login fails the turn with ``error_surface.kind`` and ``alternatives`` (the logins that
could take it). The client offers "Try again with <label>?"; yes sends this. The gateway switches the
chat's model to that login, takes the failed prompt back out of the transcript (the ``rewind`` the
desktop's own Retry does) and admits the same text again under the caller's ``request_id``.

Idempotent: a repeated call with the same ``request_id`` (a reconnect mid-call) answers the admission it
already made instead of rewinding a second prompt.
"""
from __future__ import annotations

import asyncio

from persistence.core.errors import AuthorityRefusal

from gateway.session_persistence import authority_persistence

_FIELDS = {'session_id', 'route', 'model', 'request_id', 'profile'}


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


def _admitted(store, session_id, request_id):
    for row in store.admissions.list(session_id=session_id):
        if row.request_id == request_id:
            return row
    return None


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
    authority = connection.authority
    authority.authorize(connection.actor, ref, 'session:submit')
    store = authority_persistence(authority)
    if (done := await asyncio.to_thread(_admitted, store, sid, request_id)) is not None:
        return {'admission_id': done.admission_id, 'status': done.status, 'session_id': sid, 'route': route,
                'replayed': True}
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
    prompt = await asyncio.to_thread(_last_prompt, store, sid)
    if prompt is None:
        raise AuthorityRefusal('not_found', field='session_id', detail='there is no prompt to send again')
    row_id, text = prompt

    async def mutate(operation, payload, suffix):
        row = await asyncio.to_thread(store.sessions.get, sid)
        if row is None:
            raise AuthorityRefusal('not_found', field='session_id')
        return await connection.mutate(ref, {
            'session_id': sid, 'request_id': f'{request_id}:{suffix}', 'operation': operation,
            'expected_revision': row.runtime_revision, 'expected_generation': row.runtime_generation,
            'payload': payload})

    await mutate('model', {'provider': route, 'model': model}, 'model')
    await mutate('rewind', {'target_message_id': row_id}, 'rewind')
    receipt = await connection.submit(ref, {'session_id': sid, 'input_id': request_id, 'text': text})
    return {**receipt, 'session_id': sid, 'route': route, 'model': model}


def handlers(connection):
    from functools import partial
    return {'prompt.retry_with': partial(retry_with, connection)}
