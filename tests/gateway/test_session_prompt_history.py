"""Desktop appends to the prompt history the classic CLI and the TUI keep, and never reads it back (D2)."""
from types import SimpleNamespace

import pytest
from prompt_toolkit.history import FileHistory

from gateway.session_authority import SessionAuthority
from gateway.session_controls import AuthorityConnection
from persistence_assembly import open_persistence, profile_scope


@pytest.fixture
def connect(tmp_path):
    home = tmp_path / 'home'
    home.mkdir()
    with open_persistence(profile_scope(home=tmp_path)) as db:
        epoch = db.runtime.begin_epoch(instance_id='current')
        authority = SessionAuthority(SimpleNamespace(_draining=False), profile_id=str(home),
                                     instance_id='current', persistence=db, epoch=epoch)

        def connect(identity):
            connection = AuthorityConnection(authority, object(), identity)

            async def call(method, params):
                return await connection.dispatch({'id': 1, 'method': method, 'params': params})
            return call

        yield connect, home / '.hermes_history'


@pytest.mark.asyncio
async def test_owner_appends_to_the_cli_history_file_and_no_client_reads_it_back(connect):
    connect, path = connect
    cli = FileHistory(str(path))
    for typed in ('fix the tests', 'deploy staging', 'fix the tests'):
        cli.store_string(typed)
    call = connect({'user_id': 'web', 'provider': 'session-token'})  # a Webapp/Desktop sign-in: the owner

    # Older clients can still call the method, and receive no past prompts to suggest.
    assert (await call('prompt.history.list', {}))['result'] == {'entries': []}
    await call('prompt.history.add', {'text': 'ship the desktop build\n'})
    await call('prompt.history.add', {'text': 'ship the desktop build'})  # repeat of the newest: not stored

    # The CLI's own reader sees Desktop's prompt, once.
    assert list(FileHistory(str(path)).load_history_strings())[:2] == ['ship the desktop build', 'fix the tests']


@pytest.mark.asyncio
async def test_a_principal_other_than_the_owner_is_refused(connect):
    connect, path = connect
    FileHistory(str(path)).store_string('private prompt')
    call = connect({'user_id': 'peer-bot', 'provider': 'a2a'})

    for method, params in (('prompt.history.list', {}), ('prompt.history.add', {'text': 'x'})):
        assert (await call(method, params))['error']['data']['reason'] == 'permission_denied'
    assert list(FileHistory(str(path)).load_history_strings()) == ['private prompt']
