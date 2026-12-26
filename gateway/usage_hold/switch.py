"""The work behind a hold: switch model, compact, continue once; or the fallback chat.

Every step is keyed by ``hold_id``, so an owner that restarts in the middle runs the same requests
again and the store answers them instead of doing them twice.
"""
from __future__ import annotations

import asyncio
import json
import logging
from dataclasses import replace

from gateway.session_contract import SessionActor, SessionRef, Submission
from gateway.session_persistence import authority_persistence
from gateway.usage_hold import route as routes
from gateway.usage_hold.state import REQUEST_PREFIX, continued, is_open, resolve
from persistence.core.errors import AuthorityRefusal

logger = logging.getLogger(__name__)

TRANSPORT = 'usage-hold'
#: Refusals that say "not right now": the hold stays claimed and the watcher runs the step again.
_TRANSIENT = frozenset({'runtime_draining', 'storage_unavailable', 'stale_epoch', 'session_busy'})
_AUTO_CONFIRMED = frozenset({'context', 'context_cache'})

_NOTE = ('[System note: Your previous turn stopped because the subscription it ran on was out of usage. '
         'Everything above this note is what had happened. Check the current state before redoing anything '
         'with side effects, do not repeat work that already completed, then finish the request. The '
         'interrupted request was:]\n\n')
# The continuation keeps the stopped admission's surface and routing, never its input or model override.
_DROPPED = frozenset({'text', 'display_v1', 'attachments_v1', 'attachments', 'api_text', 'model_override',
                      'restart_resume_v1', 'title_preview'})


class CannotStart(Exception):
    """The switch did not start and nothing ran; ``str()`` is the sentence the card shows."""


def _actor(authority, hold, *capabilities) -> SessionActor:
    return SessionActor(hold['private']['principal_id'], authority.profile_id, frozenset(capabilities), TRANSPORT)


def _switching(holds, session_id, hold_id):
    hold = holds.latest(session_id)
    return hold if is_open(hold) and hold['hold_id'] == hold_id and hold['state'] == 'switching' else None


async def _phase(holds, session_id, hold_id, phase):
    def apply(hold):
        if hold['state'] != 'switching' or hold['phase'] == phase:
            return False
        hold['phase'] = phase
    await asyncio.to_thread(holds.edit_open, session_id, hold_id, apply)


async def _mutate(holds, hold, operation, payload, step=None):
    """``session.mutate`` under the hold's own request id; None when an earlier run committed it."""
    from gateway.session_mutations import mutate_session
    authority, sid = holds.authority, hold['session_id']
    ref = SessionRef(authority.profile_id, sid)
    actor = _actor(authority, hold, 'session:control', 'session:read', 'session:submit')
    request_id = f"{REQUEST_PREFIX}{hold['hold_id']}:{hold['private']['attempt']}:{step or operation}"
    store = authority_persistence(authority)
    if await asyncio.to_thread(store.runtime.has_mutation_receipt, actor.subject, sid, request_id):
        return None
    authority.authorize(actor, ref, 'session:control')
    row = await asyncio.to_thread(store.sessions.get, sid)
    return await mutate_session(authority, actor, ref, {
        'session_id': sid, 'request_id': request_id, 'operation': operation, 'payload': payload,
        'expected_revision': row.runtime_revision, 'expected_generation': row.runtime_generation})


async def _set_model(holds, hold, selection, step='model'):
    payload = {'provider': selection['route'], 'model': selection['model']}
    result = await _mutate(holds, hold, 'model', payload, step)
    if result and result.get('status') == 'confirmation_required':
        # The person tapped this model; a size warning is moot since compaction follows.
        if not {warning['kind'] for warning in result['warnings']} <= _AUTO_CONFIRMED:
            raise CannotStart(result['confirm_message'])
        result = await _mutate(holds, hold, 'model', {**payload, 'confirm': result['confirm']}, step)
    if result and 'status' in result and result['status'] not in ('noop', 'replayed'):
        raise CannotStart(f"Could not switch to {selection['label']} yet.")


async def drive(holds, session_id):
    """Do whatever the chat's latest hold still owes: a switch, or the continuation after a reset."""
    hold = holds.latest(session_id)
    if not is_open(hold):
        return
    if hold['state'] != 'switching':
        await _after_reset(holds, hold)
        hold = holds.latest(session_id)  # someone may have switched while the reset was being handled
    if not is_open(hold) or hold['state'] != 'switching' or hold['private'].get('driver') != 'gateway':
        return
    try:
        await _switch(holds, hold)
    except AuthorityRefusal as exc:
        if exc.reason not in _TRANSIENT:
            await _give_up(holds, session_id, hold, exc)
    except CannotStart as exc:
        await asyncio.to_thread(holds.reoffer, session_id, hold['hold_id'], str(exc))
    except Exception as exc:  # health: allow BLE001 -- a claimed hold must never stay claimed
        await _give_up(holds, session_id, hold, exc)


async def _after_reset(holds, hold):
    """The usage is back: continue on the chat's own subscription."""
    session_id, hold_id, exhausted = hold['session_id'], hold['hold_id'], hold['exhausted']
    try:
        if hold['private'].get('attempt'):  # a switch that failed may have left the chat on another one
            await _set_model(holds, hold, exhausted, 'restore')
        await _continue(holds, session_id, hold_id)
    except Exception as exc:  # health: allow BLE001 -- say it on the card; never claim work that did not start
        if isinstance(exc, AuthorityRefusal) and exc.reason in _TRANSIENT:
            return
        logger.warning('Usage hold %s on %s could not continue', hold_id, session_id, exc_info=exc)
        latest = holds.latest(session_id)
        if is_open(latest) and latest['hold_id'] == hold_id and latest['state'] != 'switching':
            await asyncio.to_thread(
                holds.reoffer, session_id, hold_id,
                f"{exhausted['label']} has usage again, but this chat could not continue by itself.",
                auto_failed=True)


async def _give_up(holds, session_id, hold, exc):
    logger.warning('Usage hold %s on %s could not proceed', hold['hold_id'], session_id, exc_info=exc)
    latest = holds.latest(session_id)
    if is_open(latest) and latest['phase'] == 'new_chat':
        request_id, new_id = _new_chat_ids(holds, hold)
        if await asyncio.to_thread(holds.store.admissions.find, principal_id=hold['private']['principal_id'],
                                   session_id=new_id, request_id=request_id) is not None:
            await _resolve_in_new_chat(holds, hold, new_id)  # its message was admitted: never offer a second
            return
    label = (hold.get('selection') or {}).get('label') or 'that subscription'
    await asyncio.to_thread(holds.reoffer, session_id, hold['hold_id'], f'Could not switch to {label}.')


async def _compacted(holds, hold) -> bool:
    try:
        result = await _mutate(holds, hold, 'compress', {})
    except AuthorityRefusal as exc:
        if exc.reason in _TRANSIENT:
            raise
        logger.warning('Compaction for usage hold %s was refused (%s)', hold['hold_id'], exc.reason)
        return False
    except Exception:  # health: allow BLE001 -- any compaction failure takes the fallback chat
        logger.warning('Compaction for usage hold %s failed', hold['hold_id'], exc_info=True)
        return False
    # A summary that could not be written is reported as a no-op, not raised.
    return not (result and (result.get('summary') or {}).get('aborted') is True)


async def _switch(holds, hold):
    session_id, hold_id = hold['session_id'], hold['hold_id']
    if hold['phase'] == 'new_chat':
        await continue_in_new_chat(holds, session_id, hold_id)
        return
    await _set_model(holds, hold, hold['selection'])
    if _switching(holds, session_id, hold_id) is None:
        return  # superseded while the model changed
    await _phase(holds, session_id, hold_id, 'compacting')
    if not await _compacted(holds, hold):
        await continue_in_new_chat(holds, session_id, hold_id)
        return
    await _phase(holds, session_id, hold_id, 'starting')
    await _continue(holds, session_id, hold_id)


def _payload(hold):
    original = hold['private']['payload']
    payload = {key: value for key, value in original.items() if key not in _DROPPED}
    payload.update(text=_NOTE + str(original.get('text') or ''), display_v1={'kind': 'hidden'})
    return payload


def _admit_continuation(holds, session_id, hold_id, by_choice):
    """Admit the one continuation and close the hold in one step under the holds' lock, so a message
    that supersedes it lands wholly before or wholly after."""
    authority = holds.authority
    store = authority_persistence(authority)
    with holds.lock:
        hold = holds.latest(session_id)
        if hold is None or hold['hold_id'] != hold_id:
            return False
        switched = hold['state'] == 'switching'
        if not is_open(hold) or switched != by_choice:
            return False
        # Our own compaction is done: the cold-send pass must neither repeat it nor hold this message.
        if switched:
            from agent.cold_compaction import SEND, record_choice
            target = store.lineage.current_segments([session_id]).get(session_id, session_id)
            with routes.owner_scope(authority):
                record_choice(target, SEND)
        store.admissions.admit(
            epoch=authority.epoch, principal_id=hold['private']['principal_id'], session_id=session_id,
            request_id=REQUEST_PREFIX + hold_id, payload=_payload(hold), gate=authority.gate_refusal(), ahead=True)

        holds.edit_open(session_id, hold_id, continued)
        return True


async def _continue(holds, session_id, hold_id):
    authority = holds.authority
    ref = SessionRef(authority.profile_id, session_id)
    hold = holds.latest(session_id)
    by_choice = hold['state'] == 'switching'
    authority.authorize(_actor(authority, hold, 'session:submit', 'session:read'), ref, 'session:submit')
    if await asyncio.to_thread(_admit_continuation, holds, session_id, hold_id, by_choice):
        authority._publish_pending(ref)
        authority._schedule(ref)


def _new_chat_ids(holds, hold):
    """``(request id, session id)`` of this attempt's fallback chat; the same after a restart."""
    from persistence.authority.bindings import local_session_id
    request_id = f"{REQUEST_PREFIX}{hold['hold_id']}:{hold['private']['attempt']}"
    return request_id, local_session_id(holds.authority.profile_id, hold['private']['principal_id'], request_id)


async def _resolve_in_new_chat(holds, hold, new_id):
    selection, session_id = hold['selection'], hold['session_id']

    def apply(current):
        resolve(current, 'continued_in_new_chat', 'choice', route=selection['route'], model=selection['model'],
                continued=new_id)
    await asyncio.to_thread(holds.edit_open, session_id, hold['hold_id'], apply)
    holds.authority._schedule(SessionRef(holds.authority.profile_id, session_id))


async def continue_in_new_chat(holds, session_id, hold_id):
    """THE fallback policy when compaction fails: a new chat on the chosen subscription and model, a
    message telling it to continue the original's work, and a link to it on the resolved hold.
    Messages queued on the original stay there and run after the hold ends."""
    from gateway.session_local import create_local_session
    from gateway.session_policy import restore_policy
    from gateway.session_policy_credentials import recover_config_secrets
    authority = holds.authority
    store = authority_persistence(authority)
    await _phase(holds, session_id, hold_id, 'new_chat')
    hold = _switching(holds, session_id, hold_id)
    if hold is None:
        return
    selection = hold['selection']
    actor = _actor(authority, hold, 'session:create', 'session:submit', 'session:read')
    request_id, new_id = _new_chat_ids(holds, hold)
    original = restore_policy(await asyncio.to_thread(lambda: store.bindings.receipt(session_id).policy))
    frozen = original.config()
    frozen['model'] = {'provider': selection['route'], 'default': selection['model'], 'fork_subscription_pinned': True}
    policy = replace(original, model=selection['model'], config_json=json.dumps(frozen), credential_ref=None)
    secrets = recover_config_secrets(authority, original) if original.config_secret_ref else {}
    ref = create_local_session(authority, actor, {'request_id': request_id}, trusted_policy=policy,
                               trusted_secrets=secrets)
    text = (f'Continue the work in this thread: session {session_id}. It stopped because '
            f"{hold['exhausted']['label']} ran out of usage, and its history could not be compacted, so this is "
            'a new chat. Read that session with session_search before you go on, check the current state before '
            'redoing anything with side effects, then finish the request it was working on:\n\n'
            f"{hold['private']['payload'].get('text') or ''}")
    if _switching(holds, session_id, hold_id) is None:
        return
    await authority.submit(actor, Submission(request_id, ref, {'text': text}, 'queue'))
    await _resolve_in_new_chat(holds, hold, new_id)
