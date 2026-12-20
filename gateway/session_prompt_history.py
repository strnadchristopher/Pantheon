"""Bridge Desktop sends into the profile's CLI and TUI prompt history.

The legacy list method returns an empty page so older clients receive no past
prompts to offer as composer suggestions.
"""
import asyncio
from pathlib import Path

from persistence.core.errors import AuthorityRefusal

def _history_file(connection, params) -> Path:
    authority, actor = connection.authority, connection.actor
    from gateway.owner_identity import host_owner_subject, same_owner
    if ('session:submit' not in actor.capabilities or actor.profile_id != authority.profile_id
            or not same_owner(host_owner_subject(), actor.subject)):
        raise AuthorityRefusal('permission_denied')
    from gateway.session_tui_ops import _profile_home
    home = _profile_home(authority)
    if params.get('profile'):
        from hermes_cli.profiles import profile_matches_home
        if not profile_matches_home(params['profile'], home):
            raise AuthorityRefusal('profile_mismatch')
    return home / '.hermes_history'


def _append(path: Path, text: str) -> None:
    from prompt_toolkit.history import FileHistory
    history = FileHistory(str(path))
    # The CLI never stores the same prompt twice in a row; neither does Desktop.
    if next(iter(history.load_history_strings()), None) != text:
        history.store_string(text)


async def list_history(connection, ref, params):
    if set(params) - {'profile'}:
        raise AuthorityRefusal('invalid_params')
    _history_file(connection, params)
    return {'entries': []}


async def add_history(connection, ref, params):
    text = params.get('text')
    if set(params) - {'profile', 'text'} or not isinstance(text, str):
        raise AuthorityRefusal('invalid_params')
    path = _history_file(connection, params)
    if text.strip():
        await asyncio.to_thread(_append, path, text.strip())
    return {'ok': True}


def handlers(connection):
    from functools import partial
    return {'prompt.history.list': partial(list_history, connection),
            'prompt.history.add': partial(add_history, connection)}
