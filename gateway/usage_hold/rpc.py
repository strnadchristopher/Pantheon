"""``usage_hold.get`` / ``usage_hold.choose``, and an older client's ``prompt.retry_with`` as a choice."""
from __future__ import annotations

import asyncio
from functools import partial

from gateway import usage_hold
from gateway.session_contract import SessionRef
from gateway.usage_hold.state import expired, is_open, resolve, view
from persistence.core.errors import AuthorityRefusal


def _text(params, name):
    value = params.get(name)
    if not isinstance(value, str) or not value or len(value) > 256:
        raise AuthorityRefusal('invalid_params', field=name)
    return value


async def get(connection, ref, params):
    if set(params) - {'session_id', 'profile'}:
        raise AuthorityRefusal('invalid_params')
    _text(params, 'session_id')
    authority = connection.authority
    authority.authorize(connection.actor, ref, 'session:read')
    holds = await asyncio.to_thread(usage_hold.service, authority)
    hold = holds.latest(ref.session_id)
    return {'hold': None if hold is None or expired(hold) else view(hold)}


async def choose(connection, ref, params):
    if set(params) - {'session_id', 'profile', 'hold_id', 'option_id', 'expected_state', 'request_id'}:
        raise AuthorityRefusal('invalid_params')
    _text(params, 'session_id')
    hold_id, option_id, request_id = (_text(params, name) for name in ('hold_id', 'option_id', 'request_id'))
    expected = params.get('expected_state')
    if expected not in ('offered', 'waiting'):
        raise AuthorityRefusal('invalid_params', field='expected_state')
    authority = connection.authority
    authority.authorize(connection.actor, ref, 'session:submit')
    holds = await asyncio.to_thread(usage_hold.service, authority)
    outcome, hold = await asyncio.to_thread(holds.choose, ref.session_id, hold_id, option_id, expected, request_id)
    if outcome == 'accepted':
        if hold['state'] == 'switching':
            usage_hold.start_drive(holds, ref.session_id)
        elif hold['state'] == 'resolved':
            authority._schedule(ref)  # what was queued behind the stopped turn runs now
    return {'outcome': outcome, 'hold': hold}


# -- prompt.retry_with -----------------------------------------------------------------------------

def _claim_retry(holds, session_id, route, request_id):
    def apply(hold):
        if hold['state'] != 'offered':
            return False
        option = next((o for o in hold['options'] if o.get('route') == route), None)
        label = option['label'] if option else usage_hold.routes.route_label(route)
        model = option['model'] if option else None
        hold.update(state='switching', options=[], phase='starting', error=None, selection={
            'option_id': f'switch:{route}', 'kind': 'switch', 'route': route, 'label': label, 'model': model,
            'model_label': None if model is None else usage_hold.routes.model_label(model),
            'chosen_at': usage_hold._now()})
        hold['private'].update(driver='client', client_request_id=request_id)

    with holds.lock:
        hold = holds.latest(session_id)
        if is_open(hold):
            claimed = holds.edit_open(session_id, hold['hold_id'], apply)
            if claimed is not None:
                return claimed
        elif not hold or hold['resolution']['resolved_by'] not in ('choice', 'reset') or hold['private'].get('followed'):
            return None
    raise AuthorityRefusal('stale_generation', detail='Another choice was already made for this chat')


def finish_retry(holds, session_id, hold_id, model=None):
    def apply(hold):
        selection = hold['selection']
        hold['private'].pop('driver', None)
        resolve(hold, 'continued', 'choice', route=selection['route'], model=model or selection['model'])
    holds.edit_open(session_id, hold_id, apply)


async def claimed_retry(connection, ref, route, request_id, run):
    """Run an older client's retry as the hold's one choice: ``run(model)`` admits it. Without a hold
    on the chat, just run it. ``model`` is the card's model for ``route``, or None."""
    authority = connection.authority
    holds = await asyncio.to_thread(usage_hold.service, authority)
    claimed = await asyncio.to_thread(_claim_retry, holds, ref.session_id, route, request_id)
    if claimed is None:
        return await run(None)
    hold_id = claimed['hold_id']
    try:
        result = await run(claimed['selection']['model'])
    except BaseException:
        await asyncio.shield(asyncio.to_thread(holds.reoffer, ref.session_id, hold_id, 'The retry did not start.'))
        raise
    await asyncio.to_thread(finish_retry, holds, ref.session_id, hold_id, result.get('model'))
    authority._schedule(SessionRef(ref.profile_id, ref.session_id))
    return result


def handlers(connection):
    return {'usage_hold.get': partial(get, connection), 'usage_hold.choose': partial(choose, connection)}
