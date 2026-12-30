"""Native UI discovery and bounded worker execution. No plugin imports in the gateway."""
from __future__ import annotations

import copy
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
from typing import Any

from utils import load_yaml_file_readonly

LIMIT = 512 * 1024
TIMEOUT = 3.0
AREAS = {'Directive', 'Page', 'Pane', 'Command', 'Settings', 'Status', 'SessionRow'}


def native_id(key: str) -> str:
    return key if re.fullmatch(r'[A-Za-z0-9][A-Za-z0-9_.-]{0,127}', key) and '..' not in key else (
        'python-' + hashlib.sha256(key.encode()).hexdigest()[:24])


def descriptor(directory: Path, key: str) -> dict[str, Any] | None:
    """Read declarations only. Listing never imports or executes a UI module."""
    manifest = directory / 'plugin.yaml'
    if not manifest.is_file() or manifest.stat().st_size > 64 * 1024:
        return None
    try:
        raw = load_yaml_file_readonly(manifest) or {}  # every list poll asks; shared, so copy what leaves
        spec = raw.get('native_ui')
        if not isinstance(spec, dict) or type(spec.get('version')) is not int or spec['version'] != 1:
            return None
        entry = spec.get('entry')
        if not isinstance(entry, str) or not entry.endswith('.py'):
            return None
        path = (directory / entry).resolve()
        path.relative_to(directory.resolve())
        if not path.is_file():
            return None
        contributions = spec.get('contributions', [])
        if not isinstance(contributions, list) or not 1 <= len(contributions) <= 32:
            return None
        seen = set()
        for item in contributions:
            ident, title = item.get('id'), item.get('title')
            if (not isinstance(ident, str) or not re.fullmatch(r'[A-Za-z0-9_-]{1,64}', ident)
                    or ident in seen or not isinstance(title, str) or not 1 <= len(title) <= 120
                    or item.get('area') not in AREAS):
                return None
            seen.add(ident)
            target = item.get('open')
            if target is not None and (
                    not isinstance(target, dict) or not isinstance(target.get('surface'), str)
                    or not 1 <= len(target['surface']) <= 64
                    or any(type(target.get(flag, False)) is not bool for flag in ('pane', 'recent_resource'))):
                return None
            dock = item.get('dock')
            if dock is not None and (
                    not isinstance(dock, dict) or not isinstance(dock.get('preference'), str)
                    or not 1 <= len(dock['preference']) <= 128 or type(dock.get('default', False)) is not bool):
                return None
        interval = spec.get('poll_interval')
        if interval is not None and (type(interval) is not int or not 1 <= interval <= 3600):
            return None
        routes = spec.get('routes', [])
        if (not isinstance(routes, list) or len(routes) > 32
                or any(not isinstance(route, dict) or not isinstance(route.get('verb'), str)
                       or not isinstance(route.get('path'), str) for route in routes)):
            return None
        return {'version': 1, 'id': native_id(key), 'name': str(raw.get('label') or raw.get('name') or key)[:120],
                'contributions': copy.deepcopy(contributions), 'poll_interval': interval,
                'routes': copy.deepcopy(routes), 'entry': entry}
    except (OSError, ValueError, TypeError, AttributeError):
        return None


def resolve(plugin_id: str) -> tuple[Path, dict]:
    """Consent, source and owning profile are rechecked for every call."""
    from hermes_cli.plugins_cmd import _discover_all_plugins, _get_enabled_set, _get_disabled_set, _plugin_status
    enabled, disabled = _get_enabled_set(), _get_disabled_set()
    for name, _version, _desc, source, directory, key in _discover_all_plugins():
        if native_id(key) != plugin_id or source not in {'bundled', 'user'} or not directory:
            continue
        if _plugin_status(name, enabled, disabled, key=key, source=source, dir_path=directory) != 'enabled':
            raise PermissionError('plugin_disabled')
        spec = descriptor(Path(directory), key)
        if spec is not None:
            return Path(directory), spec
    raise LookupError('plugin_unavailable')


def execute(directory: Path, spec: dict, home: Path, request: dict) -> dict:
    """A disposable process per call contains crashes, imports and stuck Python code.

    The protocol is stateless: persistent and transient values travel in View.
    Plugin code has the user's normal account privileges; this is fault isolation,
    not a sandbox. No access/refresh token or private gateway grant is sent.
    """
    payload = json.dumps({'entry': str((directory / spec['entry']).resolve()), 'home': str(home),
                          'request': request}, allow_nan=False).encode()
    if len(payload) > LIMIT:
        raise ValueError('plugin_request_too_large')
    # A file bounds what the gateway reads even if a plugin writes directly to fd 1.
    with tempfile.TemporaryFile() as output:
        worker_env = {key: os.environ[key] for key in ('PATH', 'LANG', 'LC_ALL', 'TZ', 'SYSTEMROOT',
            'SYSTEMDRIVE', 'WINDIR', 'COMSPEC', 'TEMP', 'TMP', 'PATHEXT', 'LD_LIBRARY_PATH') if key in os.environ}
        worker_env.update(HERMES_HOME=str(home), HOME=str(home), USERPROFILE=str(home),
                          PYTHONPATH=os.pathsep.join(p for p in sys.path if p), PYTHONNOUSERSITE='1')
        try:
            child = subprocess.run([sys.executable, '-P', '-m', 'hermes_cli.native_plugin_worker'], input=payload,
                                   stdout=output, stderr=subprocess.DEVNULL, timeout=TIMEOUT, check=False, env=worker_env)
        except subprocess.TimeoutExpired as exc:
            raise TimeoutError('plugin_timeout') from exc
        output.seek(0)
        result = output.read(LIMIT + 1)
    if child.returncode or len(result) > LIMIT:
        raise RuntimeError('plugin_failed')
    try:
        reply = json.loads(result)
    except (ValueError, UnicodeError) as exc:
        raise RuntimeError('plugin_invalid_reply') from exc
    if not isinstance(reply, dict) or reply.get('version') != 1:
        raise RuntimeError('plugin_invalid_reply')
    return reply
