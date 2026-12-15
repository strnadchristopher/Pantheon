"""``session.list``'s stored scope pages with ``cursor`` / ``next_cursor`` and filters by ``query`` (#141982)."""
import base64
import json
from contextlib import asynccontextmanager
from types import SimpleNamespace

import pytest


@asynccontextmanager
async def _stored(tmp_path, monkeypatch, rows, cwd=None, *, seed=None):
    """A native reader over old local rows *rows*: ``(id, title, offered)``, oldest first. A row that is not
    offered belongs to another profile, so the stored listing reads it from storage and skips it.
    *cwd*: the folder the rows ran in (default: *tmp_path*)."""
    from gateway import run
    from gateway.config import GatewayConfig
    from gateway.session import SessionStore
    from gateway.session_authority import initialize_session_authority
    from gateway.session_controls import AuthorityConnection
    from tests.fixtures.storage_seed import seed_messages, seed_session

    monkeypatch.setenv('HERMES_HOME', str(tmp_path))
    monkeypatch.setattr(run, '_load_gateway_config', lambda: {'platform_toolsets': {'cli': []}})
    store = SessionStore(tmp_path / 'sessions', GatewayConfig())
    db = store.persistence
    for sid, title, offered in rows:
        seed_session(db, sid, 'cli', title=title or None, model='m', cwd=cwd or str(tmp_path),
                     profile_name=None if offered else 'other')
        seed_messages(db, sid, {'role': 'user', 'content': f'{sid} question'})
        db.sessions.end(sid, 'cli_exit')
    if seed is not None:
        seed(db)
    runner = SimpleNamespace(session_store=store, adapters={}, _draining=False,
                             _cached_agent_for=lambda route: None)
    runner._adapter_for_source = lambda source: runner.adapters.get(source.platform)
    authority = await initialize_session_authority(runner, profile_id=str(tmp_path), instance_id='owner')
    native = AuthorityConnection(authority, object(), {'provider': 'local', 'user_id': 'native',
        'profile_id': str(tmp_path), 'instance_id': 'owner'})

    async def listing(**params):
        return await native.dispatch({'id': 1, 'method': 'session.list', 'params': params})
    try:
        yield listing
    finally:
        await native.close()
        store.close_all_db_handles()


async def _follow(listing, **params):
    """Every page of a stored listing, following ``next_cursor`` until it is null."""
    pages, cursor = [], None
    while True:
        reply = await listing(scope='stored', **params, **({'cursor': cursor} if cursor else {}))
        assert 'result' in reply, reply
        pages.append([row['id'] for row in reply['result']['sessions']])
        cursor = reply['result']['next_cursor']
        if cursor is None:
            return pages
        assert len(pages) < 100


@pytest.mark.asyncio
async def test_following_next_cursor_lists_every_conversation_once_in_order(tmp_path, monkeypatch):
    # Every third storage row is skipped, and the rows span more than one 200-row storage batch.
    rows = [(f's{n:03}', None, n % 3 != 1) for n in range(240)]
    async with _stored(tmp_path, monkeypatch, rows) as listing:
        whole = (await listing(scope='stored'))['result']
        assert whole['next_cursor'] is None
        unpaged = [row['id'] for row in whole['sessions']]
        assert len(unpaged) == 160
        pages = await _follow(listing, limit=7)
        assert all(len(page) == 7 for page in pages[:-1])
        assert [sid for page in pages for sid in page] == unpaged


@pytest.mark.asyncio
async def test_query_lists_only_matching_titles_and_pages_with_its_own_cursor(tmp_path, monkeypatch):
    rows = [(f'old{n}', f'needle notes {n}', True) for n in range(3)]
    rows += [(f'mid{n}', f'skip me needle {n}', False) for n in range(2)]
    rows += [(f'new{n:02}', f'chat {n}', True) for n in range(12)]
    async with _stored(tmp_path, monkeypatch, rows) as listing:
        first = (await listing(scope='stored', limit=5))['result']
        assert not {'old0', 'old1', 'old2'} & {row['id'] for row in first['sessions']}
        pages = await _follow(listing, query='needle', limit=2)
        assert sorted(sid for page in pages for sid in page) == ['old0', 'old1', 'old2']
        assert len(pages) == 2
        assert (await listing(scope='stored', query='no such title'))['result'] == {
            'sessions': [], 'scope': 'stored', 'next_cursor': None}


@pytest.mark.asyncio
async def test_history_pages_message_matches_and_keeps_title_and_id_matches(tmp_path, monkeypatch):
    from persistence import SessionId
    from persistence.conversation.lineage import CompressionChild
    from persistence.conversation.messages import NewMessage
    from tests.fixtures.storage_seed import seed_messages, seed_session

    phrase = 'cobalt orchard'

    def seed(db):
        seed_session(db, 'root', 'cli', title='Trip planning', cwd=str(tmp_path))
        seed_messages(db, 'root', {'role': 'user', 'content': f'Could we visit the {phrase}?'})
        db.messages.compact('root', [NewMessage(role='user', content='Still planning the trip')])
        db.lineage.publish_compression_child(
            'root', CompressionChild(session_id=SessionId('tip'), source='cli'),
            [NewMessage(role='user', content='What about next week?'),
             NewMessage(role='assistant', content='Look for the marble staircase.')],
            require_compression_lease=False,
        )
        seed_session(db, 'stale-child', 'cli', parent_session_id='root', cwd=str(tmp_path))
        seed_messages(db, 'stale-child', {'role': 'user', 'content': 'A vermilion compass'})
        db.sessions.end('stale-child', 'ws_orphan_reap')
        seed_session(db, 'reply', 'cli', title='Places to visit', cwd=str(tmp_path))
        seed_messages(db, 'reply', {'role': 'user', 'content': 'Where should we go?'},
                      {'role': 'assistant', 'content': f'Try the {phrase}.'},
                      {'role': 'assistant', 'content': [
                          {'type': 'text', 'text': f'I can look up the {phrase} hours.'}]})
        db.sessions.end('reply', 'cli_exit')

    rows = [('metadata-id', 'Cobalt-orchard', True), ('cobalt orchard-id', 'A different title', True)]
    async with _stored(tmp_path, monkeypatch, rows, seed=seed) as listing:
        filters = {'picker': True, 'chats_only': True}
        all_pages = await _follow(listing, **filters)
        matches = {'tip', 'reply', 'metadata-id', 'cobalt orchard-id'}
        expected = [[sid] for page in all_pages for sid in page if sid in matches]
        assert len(expected) == len(matches)
        assert await _follow(listing, query=phrase.upper(), limit=1, **filters) == expected
        assert await _follow(listing, query='marble staircase', **filters) == [['tip']]
        assert await _follow(listing, query='vermilion compass', **filters) == [[]]
        assert await _follow(listing, query='cobalt OR orchard', **filters) == [[]]


@pytest.mark.asyncio
async def test_history_excludes_private_messages_and_ineligible_chats(tmp_path, monkeypatch):
    from tests.fixtures.storage_seed import seed_messages, seed_session

    phrase = 'velvet astrolabe'

    def seed(db):
        cases = {
            'foreign-archived': ({'archived': True, 'profile_name': 'other'}, {'role': 'user', 'content': phrase}),
            'reasoning': ({}, {'role': 'assistant', 'content': 'A public reply', 'reasoning': phrase,
                               'reasoning_content': phrase, 'reasoning_details': [{'text': phrase}]}),
            'model-input': ({}, {'role': 'user', 'content': 'A public request', 'api_content': phrase}),
            'system': ({}, {'role': 'system', 'content': phrase}),
            'tool': ({}, {'role': 'tool', 'content': phrase}),
            'tool-call': ({}, {'role': 'assistant', 'content': 'Calling a tool',
                               'tool_calls': [{'id': 'call-1', 'function': {'arguments': phrase}}]}),
            'reasoning-block': ({}, {'role': 'assistant', 'content': [
                {'type': 'thinking', 'text': phrase}, {'type': 'text', 'text': 'A public reply'}]}),
            'inline-reasoning': ({}, {'role': 'assistant', 'content': f'<think>{phrase}</think>A public reply'}),
            'hidden-message': ({}, {'role': 'user', 'content': phrase, 'display_kind': 'hidden'}),
            'model-only-message': ({}, {'role': 'user', 'content': phrase, 'display_metadata': {'model_only': True}}),
            'summary': ({}, {'role': 'assistant', 'content': phrase, '_compressed_summary': True}),
            'rewound': ({}, {'role': 'user', 'content': phrase}),
            'other-profile': ({'profile_name': 'other'}, {'role': 'user', 'content': phrase}),
            'other-principal': ({'user_id': 'somebody-else'}, {'role': 'user', 'content': phrase}),
            'hidden-chat': ({'hidden': True}, {'role': 'user', 'content': phrase}),
            'archived-chat': ({'archived': True}, {'role': 'user', 'content': phrase}),
            'cron-chat': ({'source': 'cron'}, {'role': 'user', 'content': phrase}),
            'internal-chat': ({'source': 'kanban'}, {'role': 'user', 'content': phrase}),
        }
        for sid, (fields, message) in cases.items():
            seed_session(db, sid, cwd=str(tmp_path), **{'source': 'cli', **fields})
            seed_messages(db, sid, {'role': 'user', 'content': 'An unrelated question'})
            if sid == 'rewound':
                seed_messages(db, sid, {'role': 'assistant', 'content': 'An unrelated reply'})
            seed_messages(db, sid, message)
            if sid == 'rewound':
                db.messages.rewind_user_turn(sid, 1)
            db.sessions.end(sid, 'cli_exit')

    async with _stored(tmp_path, monkeypatch, [], seed=seed) as listing:
        filters = {'picker': True, 'chats_only': True}
        assert await _follow(listing, query=phrase, **filters) == [[]]
        assert await _follow(listing, query=phrase, archived='only', limit=1, **filters) == [['archived-chat']]
        assert await _follow(listing, query=phrase, include_hidden=True, **filters) == [['hidden-chat']]


@pytest.mark.asyncio
async def test_a_cursor_continues_a_listing_with_long_non_ascii_filters(tmp_path, monkeypatch):
    # The longest title a session can have, in a script JSON escapes, in a deeply nested folder.
    title = '\u4f1a\u8bdd\u6807\u9898' * 24
    folder = str(tmp_path.joinpath(*['\u9879\u76ee' * 20] * 12))
    rows = [(f'deep{n}', f'{title} {n}', True) for n in range(3)]
    async with _stored(tmp_path, monkeypatch, rows, cwd=folder) as listing:
        pages = await _follow(listing, query=title, workspace=folder, limit=1)
        assert sorted(sid for page in pages for sid in page) == ['deep0', 'deep1', 'deep2']


@pytest.mark.asyncio
async def test_cursor_and_query_refusals(tmp_path, monkeypatch):
    rows = [(f'needle{n}', f'needle {n}', True) for n in range(4)]
    async with _stored(tmp_path, monkeypatch, rows) as listing:
        page = (await listing(scope='stored', query='needle', limit=1))['result']
        cursor = page['next_cursor']
        assert isinstance(cursor, str)
        assert 'result' in await listing(scope='stored', query='needle', limit=3, cursor=cursor)
        # The same cursor with an offset no store can hold: refused like any cursor the method did not issue.
        held = json.loads(base64.urlsafe_b64decode(cursor + '=' * (-len(cursor) % 4)))
        held[1] = 2**63
        too_large = base64.urlsafe_b64encode(json.dumps(held).encode()).decode().rstrip('=')
        refused = [
            {'scope': 'stored', 'query': 'other', 'cursor': cursor},
            {'scope': 'stored', 'cursor': cursor},
            {'scope': 'stored', 'query': 'needle', 'workspace': str(tmp_path / 'x'), 'cursor': cursor},
            {'scope': 'stored', 'query': 'needle', 'include_hidden': True, 'cursor': cursor},
            {'cursor': cursor},
            {'scope': 'live', 'query': 'needle'},
            {'query': 'needle'},
            {'title': 'needle 1', 'query': 'needle'},
            {'scope': 'stored', 'query': '   '},
            {'scope': 'stored', 'query': 'x' * 201},
            {'scope': 'stored', 'cursor': 'not a cursor'},
            {'scope': 'stored', 'cursor': cursor[:-4]},
            {'scope': 'stored', 'query': 'needle', 'cursor': too_large},
        ]
        for params in refused:
            reply = await listing(**params)
            assert reply['error']['data']['reason'] == 'invalid_params', (params, reply)
