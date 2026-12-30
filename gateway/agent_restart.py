"""An agent restarts the gateway it runs in, and its own chat is told the result.

The terminal tool hands ``pantheon gateway restart`` here instead of to a shell, which the stop would
kill half way. The request goes to the gateway's control socket, the same immediate restart a person
gets: live turns are recorded and cut, the process exits, and its service manager, which is outside the
gateway's process tree, starts it again. ``session_restart_resume`` then continues every cut turn once.

The call waits to be cut rather than returning, so the asking turn is always one of those continued, and
its continuation carries ``report_for``: the build before and after and how long the gateway was away.

Loop guard: one restart per chat in ``CHAT_COOLDOWN_S`` and ``MAX_RESTARTS`` by agents in ``WINDOW_S``,
kept on disk because the process that counts them is the one going away. Turns no restart continues
(cron, webhooks, API calls, subagents) cannot ask: nothing would report back.
"""
from __future__ import annotations

import json
import logging
import os
import threading
import time
from pathlib import Path

logger = logging.getLogger(__name__)

FILE = 'agent-restarts.json'
CHAT_COOLDOWN_S = 600.0
WINDOW_S = 1800.0
MAX_RESTARTS = 3
# How long a granted restart may take to cut the asking turn before the call gives up on it.
CUT_TIMEOUT_S = 60.0
_POLL_S = 0.1
_ACK_TIMEOUT_S = 8.0
_LOCK = threading.Lock()

HOW_TO_RESTART = ('To restart the gateway, run exactly `pantheon gateway restart` as a terminal command of its '
                  'own: it restarts at once, every running chat continues afterwards, and this chat is told '
                  'the result.')


def is_restart_request(command: str) -> bool:
    """Whether ``command`` is the restart command and nothing else (no chaining, no other options)."""
    words = command.split()  # no shell parsing: this runs before the guard has bounded the command's size
    if words[-1:] == ['2>&1']:
        words.pop()
    return (words[:1] in (['pantheon'], ['hermes']) and words[1:3] == ['gateway', 'restart']
            and words[3:] in ([], ['--force']) and '\n' not in command.strip())


def _path() -> Path:
    from hermes_constants import get_default_hermes_root
    return get_default_hermes_root() / FILE


def _read() -> list[dict]:
    try:
        rows = json.loads(_path().read_text(encoding='utf-8-sig'))
    except (OSError, ValueError):
        return []
    return [row for row in rows if isinstance(row, dict) and isinstance(row.get('at'), (int, float))] \
        if isinstance(rows, list) else []


def _write(rows: list[dict]) -> None:
    from utils import atomic_json_write
    atomic_json_write(_path(), rows, indent=None)


def _build() -> str:
    from hermes_cli.version_info import get_code_identity
    return str(get_code_identity().get('short_sha') or 'unknown')


def _refusal(session_id: str) -> str | None:
    """Why this turn may not restart the gateway, or None."""
    from agent.delegation_context import is_delegated_child_context
    from approval.context import _is_cron_approval_context, _is_unattended_platform_approval_context
    if is_delegated_child_context():
        return 'A subagent cannot restart the gateway. Tell the agent that started you that it is needed.'
    if not session_id or _is_cron_approval_context() or _is_unattended_platform_approval_context():
        return 'Only a chat can restart the gateway: nothing would continue this run or report the result.'
    return None


def _claim(session_id: str, now: float) -> str | None:
    """Record this restart, or return why the loop guard refuses it."""
    with _LOCK:
        rows = [row for row in _read() if now - row['at'] < WINDOW_S]
        mine = [row['at'] for row in rows if row.get('session_id') == session_id]
        if mine and now - max(mine) < CHAT_COOLDOWN_S:
            return (f'This chat already restarted the gateway {now - max(mine):.0f}s ago, and it runs build '
                    f'{_build()}. Restarting again is refused to prevent a restart loop.')
        if len(rows) >= MAX_RESTARTS:
            return (f'Agents already restarted the gateway {len(rows)} times in the last '
                    f'{WINDOW_S / 60:.0f} minutes. Refused to prevent a restart loop; find the cause first.')
        _write([*rows, {'session_id': session_id, 'at': now, 'build': _build(), 'pid': os.getpid()}])
    return None


def _release(session_id: str, at: float) -> None:
    """Forget a restart that never happened, so it does not count against the next one."""
    with _LOCK:
        _write([row for row in _read() if (row.get('session_id'), row['at']) != (session_id, at)])


def _ask_gateway() -> bool:
    from gateway.control_socket import pause_gateway_for_update
    from hermes_constants import get_process_hermes_home
    ack = pause_gateway_for_update(get_process_hermes_home(), timeout=_ACK_TIMEOUT_S, force=True)
    return bool(ack and ack.get('pid') == os.getpid() and (ack.get('pausing') or ack.get('already_stopping')))


def restart_from_agent() -> dict:
    """Restart this gateway for the calling turn. Returns a tool result; normally the turn is cut first."""
    from gateway.session_context import bound_session_env
    from tools.context import is_interrupted
    session_id, now = bound_session_env('HERMES_SESSION_ID'), time.time()
    reason = _refusal(session_id)
    if reason is None:
        try:
            reason = _claim(session_id, now)
        except OSError as exc:  # without the record there is no loop guard
            reason = f'The restart could not be recorded: {exc}'
    if reason is not None:
        return {'output': '', 'exit_code': 1, 'status': 'blocked', 'error': reason}
    logger.warning('Agent restart requested by session %s', session_id)
    try:
        asked = _ask_gateway()
    except Exception:
        logger.warning('Agent restart request failed', exc_info=True)
        asked = False
    if asked:
        deadline = time.monotonic() + CUT_TIMEOUT_S
        while time.monotonic() < deadline:
            if is_interrupted():
                return {'output': f'The gateway is restarting now (build before: {_build()}).', 'exit_code': 0}
            time.sleep(_POLL_S)
        return {'output': '', 'exit_code': 1, 'status': 'error',
                'error': f'The gateway accepted the restart but was still running {CUT_TIMEOUT_S:.0f}s later. '
                         'Do not retry; report this.'}
    _release(session_id, now)
    return {'output': '', 'exit_code': 1, 'status': 'error',
            'error': 'The gateway did not accept the restart. Nothing was stopped.'}


def report_for(session_ids: set[str]) -> str:
    """What the restarted gateway tells the chat that asked; '' when none of ``session_ids`` did.

    Only a request made by another process counts, and only while it is recent: a chat a person's later
    restart cuts is not told about its own earlier one.
    """
    from gateway import force_update
    now = time.time()
    rows = [row for row in _read() if row.get('session_id') in session_ids and row.get('pid') != os.getpid()
            and now - row['at'] < force_update.RESTART_TTL_S]
    if not rows:
        return ''
    row = max(rows, key=lambda item: item['at'])
    before, after = str(row.get('build') or 'unknown'), _build()
    build = f'It still runs build {after}.' if before == after else f'Build before: {before}. Build now: {after}.'
    return f'It was back {now - row["at"]:.0f}s after the request. {build}'
