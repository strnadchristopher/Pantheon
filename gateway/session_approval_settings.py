"""Settings → Approvals: this profile's approval settings in one read, and the edits the page makes.

Everything here is config the approval gate already reads on every check (``approvals.mode``,
``approvals.timeout``, ``command_allowlist``, ``security.protected_instruction_files``), so an edit applies
to the next command without a restart. The mode keeps its own writer (``config.set approvals.mode``).
Whether protected agent-instruction files ask is reported and never written here.
"""
from __future__ import annotations

import asyncio
from pathlib import Path

from persistence.core.errors import AuthorityRefusal

#: What the page may ask for: shorter leaves no time to answer, longer holds a turn open for a day.
TIMEOUT_MIN_S, TIMEOUT_MAX_S = 15, 86_400
_KEYS = {'mode': 'approvals.mode', 'timeout_s': 'approvals.timeout', 'always_allowed': 'command_allowlist'}


def _read(connection):
    from approval import gate
    from approval.context import _get_approval_mode, _get_approval_timeout
    from gateway.run import _profile_runtime_scope
    from hermes_cli.managed_scope import managed_config_keys
    from tools.file_tools_write_guards import _protected_instruction_config
    with _profile_runtime_scope(Path(connection.authority.profile_id)):
        protected, extra = _protected_instruction_config()
        managed = managed_config_keys()
        return {'mode': _get_approval_mode(), 'timeout_s': _get_approval_timeout(),
                'always_allowed': sorted(gate._read_permanent_allowlist()),
                'protected_files': protected, 'protected_extra': list(extra),
                # ``pantheon --yolo``: this process skips every ordinary approval whatever the mode says.
                'started_with_yolo': bool(gate._YOLO_MODE_FROZEN),
                'managed': sorted(name for name, key in _KEYS.items() if key in managed)}


def _edit(cfg, params):
    written = []
    if 'timeout_s' in params:
        if not isinstance(cfg.get('approvals'), dict):
            cfg['approvals'] = {}
        cfg['approvals']['timeout'] = params['timeout_s']
        written.append(_KEYS['timeout_s'])
    if 'revoke' in params:
        held = cfg.get('command_allowlist')
        if not isinstance(held, list):  # an old ``config set`` saved the list as text; the gate still reads it
            from approval import gate
            held = sorted(gate._read_permanent_allowlist())
        cfg['command_allowlist'] = [entry for entry in held if entry != params['revoke']]
        written.append(_KEYS['always_allowed'])
    return None, tuple(written)


async def read_rpc(connection, ref, params):
    from gateway.session_config import _authorize
    if set(params) - {'profile'}:
        raise AuthorityRefusal('invalid_params')
    _authorize(connection, ref, params)
    return await asyncio.to_thread(_read, connection)


async def update_rpc(connection, ref, params):
    from gateway.session_tui_config import _authorize_write, _write_profile_config
    edits = set(params) - {'profile'}
    timeout, revoke = params.get('timeout_s', TIMEOUT_MIN_S), params.get('revoke', '-')
    if (not edits or edits - {'timeout_s', 'revoke'} or type(timeout) is not int
            or not TIMEOUT_MIN_S <= timeout <= TIMEOUT_MAX_S or not isinstance(revoke, str) or not revoke):
        raise AuthorityRefusal('invalid_params')
    _authorize_write(connection, ref, params)

    def apply():
        _write_profile_config(connection, lambda cfg: _edit(cfg, params))
        if 'revoke' in params:
            from approval.gate import forget_session_grants
            forget_session_grants(params['revoke'])
        return _read(connection)

    return await asyncio.to_thread(apply)


def handlers(connection):
    from functools import partial
    return {'approvals.settings': partial(read_rpc, connection),
            'approvals.settings.update': partial(update_rpc, connection)}
