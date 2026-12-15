"""``session.suggest_next``: the composer's predicted next prompt (``agent.next_prompt``).

A client asks once per settled reply, with ``after`` naming that reply; the answer echoes ``after`` so
a client discards a suggestion for a reply that is no longer the latest. Only the last user message
and the reply are read from the transcript. Nothing is stored and nothing is sent to the agent.
"""
from __future__ import annotations

import asyncio
import contextlib

from gateway.session_busy_controls import authorize
from gateway.session_persistence import authority_persistence
from persistence.core.errors import AuthorityRefusal

_FIELDS = frozenset({'session_id', 'profile', 'after'})


def handlers(connection):
    from functools import partial
    return {'session.suggest_next': partial(suggest_next, connection)}


def _text(content) -> str:
    if isinstance(content, str):
        return content
    if isinstance(content, list):  # multimodal rows: their text parts only
        return ' '.join(part.get('text', '') for part in content
                        if isinstance(part, dict) and isinstance(part.get('text'), str))
    return ''


def _last_exchange(authority, session_id: str, after: str) -> tuple[str, str]:
    """``(last user text, the reply after it)``, or empties when the newest row is not a reply."""
    from persistence.conversation.messages import TranscriptRead
    store = authority_persistence(authority)
    rows = store.messages.read_transcript(session_id, TranscriptRead(limit=6, latest=True, include_lineage=True))
    rows = [r for r in rows if r.role in ('user', 'assistant')]
    if not rows or rows[-1].role != 'assistant' or str(rows[-1].id) != after:
        return '', ''
    reply = _text(rows[-1].content)
    user = next((_text(r.content) for r in reversed(rows) if r.role == 'user'), '')
    return user, reply


async def suggest_next(connection, ref, params) -> dict:
    after = params.get('after')
    if (set(params) - _FIELDS or not isinstance(ref.session_id, str) or not ref.session_id
            or not isinstance(after, str) or len(after) > 200):
        raise AuthorityRefusal('invalid_params')
    authorize(connection, ref, params, 'session:read')
    authority = connection.authority
    if authority.sessions.get(ref.session_id) is None:
        raise AuthorityRefusal('not_found')
    out = {'session_id': ref.session_id, 'after': after, 'suggestion': None}
    with contextlib.suppress(Exception):
        if authority._handle(ref).execution_state == 'running':
            return out  # a reply still streaming has nothing settled to follow
    from agent import next_prompt
    from gateway.session_assist import _quota
    from gateway.session_authorities import owner_scope
    from gateway.session_policy import profile_config

    def run():
        with owner_scope(authority):
            user, reply = _last_exchange(authority, ref.session_id, after)
            if not reply.strip():
                return None
            config = profile_config(authority)
            return next_prompt.suggest(config, user, reply, quota=_quota(config))

    try:
        out['suggestion'] = await asyncio.to_thread(run)
    except AuthorityRefusal:
        raise
    except Exception:  # health: allow BLE001 -- a missing suggestion is the quiet answer
        out['suggestion'] = None
    return out
