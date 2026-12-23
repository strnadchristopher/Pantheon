"""The one line a session row shows under its title: the newest thing that happened (G3).

While a turn runs, that is the action it is taking ("Editing workspace.rs", "Running pytest -q"), noted
from the turn's own ``tool.start`` frames. Otherwise it is the newest user or assistant message. Either
way the line is plain text, one line, at most ``LIMIT`` characters, without Markdown punctuation.

Rows get ``latest`` (the line, or ``None``) and ``latest_kind`` (``"action"``, ``"assistant"`` or
``"user"``). A running chat's action reaches every client of the profile as ``session.latest`` (at most
once a second per chat); a finished message moves the stored row, which ``sessions.changed`` already
announces.
"""
from __future__ import annotations

import logging
import re
import time

logger = logging.getLogger(__name__)

LIMIT = 120
_PUSH_EVERY = 1.0

_LINK = re.compile(r'!?\[([^\]]*)\]\([^)]*\)')
_FENCE = re.compile(r'```[^\n]*\n?')
_NOISE = re.compile(r'(^|\s)(#{1,6}|>|[-*+]|\d+\.)\s+')
_TASK = re.compile(r'(?m)^[ \t]*[-*+] +\[[ xX]\][ \t]*')
_EMPHASIS = re.compile(r'(\*\*|__|~~|`)')
_PATH = re.compile(r'(?<!\S)(?:[A-Za-z]:|~)?[\\/](?:[^\s\\/]+[\\/])+([^\s\\/]+)')


def one_line(text, limit=LIMIT):
    """*text* as one plain line of at most *limit* characters (an ellipsis marks a cut)."""
    if not isinstance(text, str):
        return ''
    text = _FENCE.sub(' ', text)
    text = _LINK.sub(r'\1', text)
    text = _TASK.sub('', text)
    text = ' '.join(text.split())
    text = _NOISE.sub(r'\1', text)
    text = _EMPHASIS.sub('', text)
    text = ' '.join(text.split())
    if len(text) <= limit:
        return text
    cut = text[:limit - 1].rstrip()
    space = cut.rfind(' ')
    if space > limit * 0.6:
        cut = cut[:space]
    return cut.rstrip(' ,.;:') + '…'


def action_line(tool_name, args):
    """A running tool call as a person would say it: "Editing workspace.rs", "Searching for flaky"."""
    name = str(tool_name or '')
    if not name or name.startswith('_'):
        return ''
    args = args if isinstance(args, dict) else {}
    try:
        from agent.display import _TOOL_VERBS_NO_PREVIEW, _tool_verb, build_tool_preview, tool_verb_connector
        verb = _tool_verb(name)
        preview = None if name in _TOOL_VERBS_NO_PREVIEW else build_tool_preview(name, args, max_len=0)
        connector = tool_verb_connector(name)
    except Exception:  # health: allow BLE001 -- display helpers unavailable: the tool's name stands
        verb, preview, connector = None, None, ' '
    if preview:
        preview = _PATH.sub(r'\1', preview.splitlines()[0].strip())
    if verb:
        line = f'{verb}{connector}{preview}' if preview else verb
    else:
        label = name.replace('_', ' ').strip().capitalize()
        line = f'{label}: {preview}' if preview else label
    return one_line(line)


def note_tool_start(authority, session_id, payload):
    """Remember the running turn's newest action; push it to the profile's clients (throttled)."""
    if not isinstance(payload, dict):
        return
    line = action_line(payload.get('name') or payload.get('tool_name'), payload.get('args'))
    if not line:
        return
    actions = authority.__dict__.setdefault('_latest_actions', {})
    previous = actions.get(session_id)
    now = time.monotonic()
    actions[session_id] = (line, time.time(), now if previous is None or now - previous[2] >= _PUSH_EVERY
                           else previous[2])
    if previous is not None and (previous[0] == line or now - previous[2] < _PUSH_EVERY):
        return
    push(authority, session_id, line, 'action')


def forget(authority, session_id):
    authority.__dict__.get('_latest_actions', {}).pop(session_id, None)


def push(authority, session_id, line, kind):
    """Callers hold the session's stream lock, which the loop also takes, so a socket is only handed the
    frame (``WSTransport.post``). Under the lock, a late action cannot follow the turn's final line."""
    frame = {"jsonrpc": "2.0", "method": "event", "params": {
        "type": "session.latest", "session_id": session_id,
        'payload': {'session_id': session_id, 'latest': line, 'latest_kind': kind, 'at': time.time()}}}
    seen = set()
    for transport in list(getattr(authority, 'events', {}).values()):
        if transport is None or id(transport) in seen:
            continue
        seen.add(id(transport))
        try:
            getattr(transport, 'post', transport.write)(frame)
        except Exception:  # health: allow BLE001 -- one wedged peer must not stall the rest
            logger.debug('session.latest push failed', exc_info=True)


def running_action(authority, session_id):
    """The running turn's newest action line, or ``None`` when no turn of *session_id* runs."""
    if session_id not in getattr(authority, 'executing', {}):
        forget(authority, session_id)
        return None
    held = authority.__dict__.get('_latest_actions', {}).get(session_id)
    return held[0] if held else None


def attach_latest(authority, rows):
    """Set ``latest`` / ``latest_kind`` on picker *rows* (each with ``resolved_id``/``session_id``)."""
    if not rows:
        return rows
    from gateway.session_persistence import authority_persistence
    store = authority_persistence(authority)
    segments = [row.get('resolved_id') or row.get('session_id') for row in rows]
    try:
        newest = store.sessions.latest_messages([sid for sid in segments if sid])
    except Exception:  # health: allow BLE001 -- an older store without the read keeps last_reply
        logger.debug('latest messages read failed', exc_info=True)
        newest = {}
    for row, sid in zip(rows, segments):
        action = running_action(authority, sid)
        if action:
            row['latest'], row['latest_kind'] = action, 'action'
            continue
        role, text = newest.get(sid) or (None, None)
        if not text and row.get('last_reply'):
            role, text = 'assistant', row['last_reply']
        line = one_line(text) if text else ''
        row['latest'] = line or None
        row['latest_kind'] = role if line else None
    return rows
