"""Reasoning read on demand (``session-transcript-lazy-reasoning-v1``).

More than half of a transcript page is reasoning a reader has folded away: the provider's replay envelope
(``reasoning_details``, signatures included) and the same text again in ``reasoning`` and
``reasoning_content``. ``session.transcript`` with ``reasoning: 'omit'`` leaves every reasoning field out and
marks the rows that have readable text ``has_reasoning: true``; without it a row has that text once, in
``reasoning``, and never the envelope. ``session.reasoning {session_id, row_id}``
(with the page's ``subagent_id`` for a delegated child's row) returns that text when the reader opens the row.
"""
import asyncio
import json
from functools import partial

from persistence.core.errors import AuthorityRefusal

from gateway.session_persistence import authority_persistence

CAPABILITY = 'session-transcript-lazy-reasoning-v1'
_TEXT_FIELDS = ('display_reasoning', 'reasoning', 'reasoning_content')
# ``codex_message_items``: replay data whose public text the projection already put in ``display_commentary``.
_OMITTED = frozenset({*_TEXT_FIELDS, 'reasoning_details', 'codex_reasoning_items', 'codex_message_items'})
_OPAQUE = frozenset({'signature', 'projection', 'data', 'type'})


def handlers(connection):
    return {'session.reasoning': partial(reasoning, connection)}


def _details_text(details):
    """The readable text of a ``reasoning_details`` envelope, each part once: never a signature, encrypted data
    or the public answer (the desktop's ``transcript_thinking.rs::details_text``)."""
    if isinstance(details, str):
        if not details.lstrip().startswith(('[', '{')):
            return details.strip()
        try:
            details = json.loads(details)
        except ValueError:
            return ''
    parts = []

    def push(value):
        if isinstance(value, str) and (text := value.strip()) and text not in parts:
            parts.append(text)

    def walk(value, root):
        if isinstance(value, list):
            for item in value:
                walk(item, root)
        elif isinstance(value, dict):
            if root:
                push(next((value[key] for key in ('summary', 'thinking', 'content', 'text')
                           if isinstance(value.get(key), str)), None))
            else:
                push(value.get({'reasoning.summary': 'summary', 'reasoning.text': 'text'}.get(
                    value['type'] if isinstance(value.get('type'), str) else '', 'thinking')))
            for key, item in value.items():
                if key not in _OPAQUE and isinstance(item, (dict, list)):
                    walk(item, False)
        elif root:
            push(value)
    walk(details, True)
    return '\n\n'.join(parts)


def reasoning_text(row):
    """What a reader sees when they open the reasoning of the projected *row*."""
    if 'display_reasoning' in row:  # the projection took public commentary out of it: never fall back past it
        return row['display_reasoning'] or ''
    for key in _TEXT_FIELDS:
        if isinstance(row.get(key), str) and row[key].strip():
            return row[key]
    return _details_text(row.get('reasoning_details'))


def omit_reasoning(rows):
    """Projected *rows* without their reasoning fields; one with readable text carries ``has_reasoning``."""
    out = []
    for row in rows:
        kept = {key: value for key, value in row.items() if key not in _OMITTED}
        if row.get('role') == 'assistant' and reasoning_text(row).strip():
            kept['has_reasoning'] = True
        out.append(kept)
    return out


def plain_reasoning(rows):
    """Projected *rows* with their readable reasoning as plain text, once, in place of the replay envelope."""
    out = []
    for row in rows:
        if _OMITTED.isdisjoint(row):
            out.append(row)
            continue
        kept = {key: value for key, value in row.items() if key not in _OMITTED}
        if text := reasoning_text(row):
            kept['reasoning'] = text
        out.append(kept)
    return out


async def reasoning(connection, ref, params):
    row_id, subagent_id = params.get('row_id'), params.get('subagent_id')
    if (set(params) - {'session_id', 'profile', 'subagent_id', 'row_id'}
            or not isinstance(ref.session_id, str) or not ref.session_id
            or not (subagent_id is None or (isinstance(subagent_id, str) and subagent_id))
            or type(row_id) is not int or not 0 < row_id < 2 ** 63):
        raise AuthorityRefusal('invalid_params')
    authority = connection.authority
    # One displayed row of this conversation's (or child's) own lineage: another session's row id is not found.
    if subagent_id is not None:
        from gateway.session_transcript_subagent import subagent_message
        row = await subagent_message(connection, ref, params, subagent_id, row_id)
    else:
        from gateway.session_stored_reads import _readable_target
        target = _readable_target(connection, ref, params)
        row = await asyncio.to_thread(
            lambda: authority_persistence(authority).messages.read_display_message(target, row_id))
    if row is None:
        raise AuthorityRefusal('not_found', field='row_id')

    def text():
        from gateway.session_controls import display_projection
        projected = display_projection([{**row.as_wire_row(), 'row_id': row_id}], authority.profile_id, image_urls=False)
        return next((reasoning_text(item) for item in projected), '')
    return {'row_id': row_id, 'reasoning': await asyncio.to_thread(text)}
