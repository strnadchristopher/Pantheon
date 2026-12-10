"""One native UI lifecycle call; launched only after gateway consent and scope checks."""
from __future__ import annotations

from contextlib import redirect_stdout
import importlib.util
import json
import os
from pathlib import Path
import sys

from agent.runtime_scope import bind_state, scope_for_profile
from hermes_cli.native_plugin_protocol import LIMIT


def dispatch(entry: Path, request: dict) -> dict:
    spec = importlib.util.spec_from_file_location('hermes_native_ui', entry)
    if spec is None or spec.loader is None:
        raise ValueError('plugin_unavailable')
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    sys.path.insert(0, str(entry.parent))
    spec.loader.exec_module(module)
    view = request['view']
    operation = request['operation']
    if operation not in {'load', 'act', 'poll', 'render'}:
        raise ValueError('invalid_operation')
    callback = getattr(module, operation, None)
    if callback is None and operation == 'poll':
        callback = getattr(module, 'load', None)
    effects = [] if callback is None or operation == 'render' else (
        callback(view, request['action']) if operation == 'act' else callback(view))
    if not isinstance(effects, list) or len(effects) > 64:
        raise ValueError('invalid_effects')
    for effect in effects:
        kind = effect['kind']
        if kind == 'data':
            view['data'] = effect['value']
        elif kind in {'local', 'save'}:
            view['local' if kind == 'local' else 'saved'][effect['key']] = effect['value']
    tree = module.render(view)
    return {'version': 1, 'tree': tree, 'data': view['data'], 'effects': [e for e in effects if e['kind'] != 'data']}


def main() -> None:
    payload = json.loads(sys.stdin.buffer.read(LIMIT + 1))
    home = Path(payload['home'])
    # Bind before importing the plugin. Its profile and policy never come from View.
    with open(os.devnull, 'w', encoding='utf-8') as discard, redirect_stdout(discard):
        with bind_state(scope_for_profile(home), terminal=False):
            reply = dispatch(Path(payload['entry']), payload['request'])
    encoded = json.dumps(reply, allow_nan=False).encode()
    if len(encoded) > LIMIT:
        raise ValueError('plugin_reply_too_large')
    sys.stdout.buffer.write(encoded)


if __name__ == '__main__':
    main()
