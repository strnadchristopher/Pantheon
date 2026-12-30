"""What a session waits on the person for, and the approvals nobody answered in time.

``waiting_on`` is the one kind every Needs You list shows: ``approval`` / ``clarify`` (a prompt parked in
``PendingControls``, or an open viewer request), ``approval_timeout`` (an approval ran out before anyone
answered) or ``stopped`` (the last turn failed or was interrupted). ``None``: finished work to read.

A timed-out approval would otherwise leave no trace outside the agent's own transcript. It is kept per
session in ``state_meta`` (so a restart does not lose it) until the person deals with it: they write in the
chat, the agent asks for the same thing again, or they answer the notice through ``approval.missed``.
"""
from __future__ import annotations

import json
import logging
import re
import threading
import time

from gateway.session_persistence import authority_persistence
from persistence.core.errors import AuthorityRefusal

logger = logging.getLogger(__name__)

MISSED_KEY = 'approvals.missed.v1'
_MISSED_MAX = 100
_lock = threading.Lock()


# --- approvals nobody answered ----------------------------------------------------------------------

def _load(authority):
    """This authority's missed approvals by session, read from the store once. Caller holds ``_lock``."""
    held = authority.__dict__.get('_missed_approvals')
    if held is None:
        try:
            held = json.loads(authority_persistence(authority).state_meta.get(MISSED_KEY) or '{}')
        except ValueError:
            held = {}
        held = authority.__dict__['_missed_approvals'] = {
            sid: entry for sid, entry in held.items() if isinstance(entry, dict) and entry.get('prompt_id')}
    return held


def _save(authority, held):
    from gateway.session_home_attention import _bump
    authority_persistence(authority).state_meta.set(MISSED_KEY, json.dumps(held, separators=(',', ':')))
    _bump(authority)


def record(authority, sid, prompt):
    """An approval timed out with nobody answering."""
    newest = authority_persistence(authority).admissions.latest_admission(session_id=sid, payload_marker='text')
    entry = {key: prompt[key] for key in ('prompt_id', 'command', 'description', 'targets', 'why', 'timeout_s') if prompt.get(key)}
    entry.update(at=time.time(), seq=newest.seq if newest else 0)
    with _lock:
        held = _load(authority)
        held.pop(sid, None)
        held[sid] = entry
        for oldest in list(held)[:-_MISSED_MAX]:
            del held[oldest]
        _save(authority, held)


def clear(authority, sid, *, prompt_id=None, command=None):
    """Drop *sid*'s missed approval (only the named one, or only one for the same command)."""
    with _lock:
        held = _load(authority)
        entry = held.get(sid)
        if (entry is None or (prompt_id is not None and entry['prompt_id'] != prompt_id)
                or (command is not None and entry.get('command') != command)):
            return False
        del held[sid]
        _save(authority, held)
        return True


def missed(authority, sid):
    """The approval *sid* let time out, until the person has written in the chat since."""
    with _lock:
        entry = _load(authority).get(sid)
    if entry is None:
        return None
    from gateway.project_board_sessions import _machinery
    later = authority_persistence(authority).admissions.list(session_id=sid, pending_only=False,
                                                             after_seq=int(entry.get('seq') or 0))
    if any('text' in row.payload and not _machinery(row) for row in later):
        clear(authority, sid, prompt_id=entry['prompt_id'])
        return None
    return {key: value for key, value in entry.items() if key != 'seq'}


def subject(prompt, *, names=False):
    """What an approval is for, in one line: the files it writes (just their *names* in a list), else what
    the command does."""
    if targets := prompt.get('targets'):
        return 'Write to ' + ', '.join(re.split(r'[\\/]', path)[-1] or path if names else path for path in targets)
    return prompt.get('description') or prompt.get('command') or 'An action that needed your approval'


def observe(authority, sid, route, prompt_id):
    """Follow one published approval to its end: a timeout is told to its viewers, and kept."""
    from approval.gate import observe_gateway_settle
    prompt = dict(authority.sessions[sid].controls.pending[prompt_id][1])
    clear(authority, sid, command=prompt.get('command'))  # asked again: this prompt takes over

    def settled(reason):
        if reason == 'timeout':
            timed_out(authority, sid, prompt)

    observe_gateway_settle(route, prompt_id, settled)


def timed_out(authority, sid, prompt):
    if (live := authority.sessions.get(sid)) is not None:
        live.controls.expire(sid, prompt)
    try:
        record(authority, sid, prompt)
    except Exception:  # health: allow BLE001 -- the agent's own turn never fails over this record
        logger.warning('Could not keep the timed-out approval of %s', sid, exc_info=True)


# --- the kind every list shows ----------------------------------------------------------------------

def _latest_text(authority, sid):
    return authority_persistence(authority).admissions.latest_admission(session_id=sid, payload_marker='text')


def waiting_on(authority, sid, latest_text=None):
    if not sid:
        return None
    live, generation = authority.sessions.get(sid), authority.executing.get(sid)
    if live is not None and generation is not None:
        if prompt := live.controls.first_waiting(generation):
            return prompt['kind']
        from gateway.session_server_requests import open_requests
        if open_requests(live.event_stream, sid):
            return 'clarify'
    if missed(authority, sid):
        return 'approval_timeout'
    if generation is not None:
        return None
    latest = latest_text(sid) if latest_text else _latest_text(authority, sid)
    if latest is None or latest.status not in {'terminal', 'unknown'}:
        return None
    return 'stopped' if latest.status == 'unknown' or latest.outcome not in {'completed', 'cancelled'} else None


def attach(authority, row, sid, latest_text=None):
    """*row* with its ``waiting_on``; a failed read leaves the row as it was."""
    try:
        kind = waiting_on(authority, sid, latest_text)
    except Exception:  # health: allow BLE001 -- a list never fails over one row's kind
        logger.debug('waiting_on read failed for %s', sid, exc_info=True)
        kind = None
    return dict(row, waiting_on=kind) if kind else row


def attach_all(authority, rows):
    """``attach`` for a whole list of rows (by ``id``): one admission read for all of them, not one per row."""
    try:
        latest = authority_persistence(authority).admissions.latest_admissions(
            session_ids=[row['id'] for row in rows], payload_marker='text')
    except Exception:  # health: allow BLE001 -- a list never fails over this read
        logger.debug('waiting_on batch read failed', exc_info=True)
        return rows
    return [attach(authority, row, row['id'], latest.get) for row in rows]


# --- the wire ---------------------------------------------------------------------------------------

def _again(entry):
    return ('I missed your approval request and it timed out before I could answer: '
            f'{subject(entry)}. I am here now. Please ask for it again.')


async def missed_rpc(connection, ref, params):
    """``ask_again`` tells the agent, as the person, to request the approval again; ``dismiss`` lets it go."""
    import asyncio
    from gateway.session_contract import SessionRef, Submission
    from gateway.session_home_attention import _authorize
    sid, prompt_id, action = params.get('session_id'), params.get('prompt_id'), params.get('action')
    if (set(params) - {'session_id', 'prompt_id', 'action', 'profile'} or not isinstance(sid, str) or not sid
            or not isinstance(prompt_id, str) or not prompt_id or action not in {'ask_again', 'dismiss'}):
        raise AuthorityRefusal('invalid_params')
    authority, actor = _authorize(connection)
    target = SessionRef(authority.profile_id, sid)
    authority.authorize(actor, target, 'session:submit')
    entry = await asyncio.to_thread(missed, authority, sid)
    if entry is None or entry['prompt_id'] != prompt_id:
        return {'status': 'already_handled'}
    if action == 'ask_again':
        # Idempotent: a repeated tap finds the same admission.
        await authority.submit(actor, Submission('approval-missed:' + prompt_id, target, {'text': _again(entry)}, 'queue'),
                               resumes_hold=True)
    await asyncio.to_thread(clear, authority, sid, prompt_id=prompt_id)
    return {'status': 'asked' if action == 'ask_again' else 'dismissed'}
