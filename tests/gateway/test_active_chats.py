"""G2/G3: one shared Active list owned by the gateway, and the one line each row shows."""
import asyncio
import json
import sqlite3
from types import SimpleNamespace

import pytest

from gateway import session_latest
from gateway.session_controls import AuthorityConnection
from gateway.session_local import create_local_session
from tests.fixtures.storage_seed import seed_messages
from tests.gateway.test_home_dispatch import rpc
from tests.gateway.test_project_manager import project_gateway, resolve
from tests.gateway.test_shared_home import synthetic_owner  # autouse owner fixture

pytestmark = pytest.mark.usefixtures('authority_cwd_in_tmp', 'synthetic_owner')


def second_client(env):
    """Another device of the same person: its own socket on the same profile."""
    frames = []

    def write(frame):
        frames.append(frame)
        return True

    viewer = AuthorityConnection(env.authority, SimpleNamespace(write=write), {
        'provider': 'local', 'user_id': env.owner.subject, 'profile_id': env.authority.profile_id,
        'instance_id': env.authority.instance_id, 'capabilities': env.owner.capabilities, 'native_bootstrap': True})
    return viewer, frames


def pushed(frames, event='active_chats.changed'):
    return [frame['params']['payload'] for frame in frames
            if frame.get('method') == 'event' and frame['params']['type'] == event]


def chat(env, request_id, *messages):
    sid = create_local_session(env.authority, env.owner, dict(source='gui', model='fixture',
                                                             request_id=request_id)).session_id
    if messages:
        seed_messages(env.store, sid, *messages)
    return sid


def ids(result):
    return [row['session_id'] for row in result['sessions']]


@pytest.mark.asyncio
async def test_two_clients_share_one_active_list_pushed_on_every_change(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        phone, phone_frames = second_client(env)
        try:
            first = chat(env, 'first', {'role': 'user', 'content': 'Fix the flaky test'})
            second = chat(env, 'second', {'role': 'user', 'content': 'Draft the release notes'})
            assert (await rpc(env.viewer, 'session.active_chats'))['sessions'] == []
            added = await rpc(env.viewer, 'session.active_chats.add', session_id=first)
            assert added['added'] and ids(added) == [first]
            await rpc(env.viewer, 'session.active_chats.add', session_id=second)
            # The other device heard both changes, each carrying the whole list, newest first.
            assert [ids(payload) for payload in pushed(phone_frames)] == [[first], [second, first]]
            assert ids(await rpc(phone, 'session.active_chats')) == [second, first]
            # Opening it again moves it first; opening the first chat again is no change at all.
            again = await rpc(phone, 'session.active_chats.add', session_id=first)
            assert ids(again) == [first, second]
            assert not (await rpc(phone, 'session.active_chats.add', session_id=first))['added']
            # Closing on the phone closes on the desktop: the desktop is told, nothing is deleted.
            closed = await rpc(phone, 'session.active_chats.remove', session_id=first)
            assert (closed['removed'], closed['deleted'], closed['turn']) == (True, False, 'none')
            assert ids(pushed(env.frames)[-1]) == [second]
            assert env.store.sessions.get(first) is not None
            revision = closed['revision']
            # Stored in the profile's state.db: a restarted gateway (or an offline client) reads the same list.
            with sqlite3.connect(tmp_path / 'state.db') as db:
                held = json.loads(db.execute("SELECT value FROM state_meta WHERE key='active_chats.v1'").fetchone()[0])
            assert [item['id'] for item in held['items']] == [second] and held['revision'] == revision
            # Every client is told which chat a person closed, also one that was away and reads the list later.
            assert pushed(env.frames)[-1]['closed'] == [first]
            assert (await rpc(env.viewer, 'session.active_chats'))['closed'] == [first]
            # Opening it anywhere takes it back.
            assert (await rpc(env.viewer, 'session.active_chats.add', session_id=first))['closed'] == []
            assert pushed(phone_frames)[-1]['closed'] == []
        finally:
            await phone.close()


@pytest.mark.asyncio
async def test_closing_an_empty_chat_deletes_it_and_a_running_one_keeps_its_turn(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        empty = chat(env, 'empty')
        busy = chat(env, 'busy', {'role': 'user', 'content': 'Run the whole suite'})
        for sid in (empty, busy):
            await rpc(env.viewer, 'session.active_chats.add', session_id=sid)
        closed = await rpc(env.viewer, 'session.active_chats.remove', session_id=empty)
        assert (closed['removed'], closed['deleted']) == (True, True)
        assert env.store.sessions.get(empty) is None
        env.authority.executing[busy] = 1  # a turn is running
        try:
            closed = await rpc(env.viewer, 'session.active_chats.remove', session_id=busy)
        finally:
            env.authority.executing.pop(busy, None)
        assert (closed['removed'], closed['deleted'], closed['turn']) == (True, False, 'continues')
        assert closed['sessions'] == [] and env.store.sessions.get(busy) is not None


@pytest.mark.asyncio
async def test_active_never_holds_a_manager_or_someone_elses_chat(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        manager = (await resolve(env))['session_id']
        response = await env.viewer.dispatch({'id': 1, 'method': 'session.active_chats.add',
                                              'params': {'session_id': manager}})
        assert response['result']['added'] is False and response['result']['sessions'] == []
        response = await env.viewer.dispatch({'id': 2, 'method': 'session.active_chats.add',
                                              'params': {'session_id': 'no-such-chat'}})
        assert 'error' in response


@pytest.mark.asyncio
async def test_rows_carry_one_plain_line_of_the_newest_message_or_the_running_action(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        long_reply = '## Done\n\nI **fixed** the [flaky test](https://example.invalid/x) in `tests/a.py`.\n' + 'More. ' * 60
        replied = chat(env, 'replied', {'role': 'user', 'content': 'Fix the flaky test'},
                       {'role': 'assistant', 'content': long_reply})
        asked = chat(env, 'asked', {'role': 'assistant', 'content': 'Which branch?'},
                     {'role': 'user', 'content': 'Use beta,\nplease'})
        listed = {row['session_id']: row for row in (await rpc(
            env.viewer, 'session.list', scope='stored', picker=True, chats_only=True, compact=True))['sessions']}
        line = listed[replied]['latest']
        assert listed[replied]['latest_kind'] == 'assistant'
        assert line.startswith('Done I fixed the flaky test in tests/a.py.') and len(line) <= 120
        assert '\n' not in line and '*' not in line and '](' not in line and line.endswith('…')
        assert (listed[asked]['latest'], listed[asked]['latest_kind']) == ('Use beta, please', 'user')
        # While a turn runs, the row says what it is doing, and every client hears it.
        env.authority.executing[replied] = 1
        try:
            session_latest.note_tool_start(env.authority, replied, {
                'name': 'patch', 'args': {'path': str(tmp_path / 'apps' / 'src' / 'workspace.rs')}})
            row, = [row for row in (await rpc(env.viewer, 'session.list', scope='stored', picker=True,
                                              chats_only=True))['sessions'] if row['session_id'] == replied]
            assert row['latest_kind'] == 'action' and 'workspace.rs' in row['latest']
            assert str(tmp_path) not in row['latest']
            event, = pushed(env.frames, 'session.latest')
            assert event['session_id'] == replied and event['latest'] == row['latest']
        finally:
            env.authority.executing.pop(replied, None)
        row, = [row for row in (await rpc(env.viewer, 'session.list', scope='stored', picker=True,
                                          chats_only=True))['sessions'] if row['session_id'] == replied]
        assert row['latest_kind'] == 'assistant'


def test_one_line_is_plain_short_and_cut_at_a_word():
    assert session_latest.one_line('# Title\n\n- **one**\n- `two`') == 'Title one two'
    cut = session_latest.one_line('word ' * 100)
    assert len(cut) <= 120 and cut.endswith('word…')
    assert session_latest.action_line('terminal', {'command': 'pytest -q tests/x.py\necho done'})
    assert session_latest.action_line('_thinking', {}) == ''


@pytest.mark.asyncio
async def test_an_admitted_prompt_puts_its_chat_in_active(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        phone, phone_frames = second_client(env)
        try:
            sid = chat(env, 'sent')
            await rpc(env.viewer, 'session.resume', session_id=sid)
            await rpc(env.viewer, 'prompt.submit', session_id=sid, input_id='first', text='Start the build')
            assert ids(await rpc(phone, 'session.active_chats')) == [sid]
            assert [ids(payload) for payload in pushed(phone_frames)] == [[sid]]
        finally:
            await phone.close()


@pytest.mark.asyncio
async def test_deleting_or_archiving_a_chat_takes_it_out_of_active_everywhere(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        phone, phone_frames = second_client(env)
        try:
            kept = chat(env, 'kept', {'role': 'user', 'content': 'Keep me'})
            archived = chat(env, 'archived', {'role': 'user', 'content': 'Archive me'})
            for sid in (kept, archived):
                await rpc(env.viewer, 'session.active_chats.add', session_id=sid)
            row = env.store.sessions.get(archived)
            await rpc(env.viewer, 'session.mutate', session_id=archived, request_id='archive',
                      expected_revision=row.runtime_revision, operation='archive', payload={'archived': True})
            assert ids(pushed(phone_frames)[-1]) == [kept]
            # Nobody closed it: a client still showing it keeps showing it.
            assert pushed(phone_frames)[-1]['closed'] == []
        finally:
            await phone.close()


@pytest.mark.asyncio
async def test_a_closed_chat_read_from_the_archive_is_not_closed_again(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        sid = chat(env, 'read-again', {'role': 'user', 'content': 'Read me later'})
        await rpc(env.viewer, 'session.active_chats.add', session_id=sid)
        await rpc(env.viewer, 'session.active_chats.remove', session_id=sid)
        row = env.store.sessions.get(sid)
        await rpc(env.viewer, 'session.mutate', session_id=sid, request_id='archive',
                  expected_revision=row.runtime_revision, operation='archive', payload={'archived': True})
        opened = await rpc(env.viewer, 'session.active_chats.add', session_id=sid)
        assert (ids(opened), opened['closed']) == ([], [])


@pytest.mark.asyncio
async def test_a_sent_prompt_updates_every_clients_row_line_without_a_relist(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        phone, phone_frames = second_client(env)
        try:
            sid = chat(env, 'line')
            await rpc(env.viewer, 'session.resume', session_id=sid)
            await rpc(env.viewer, 'prompt.submit', session_id=sid, input_id='p1', text='Rename the **build** step\nplease')
            event, = pushed(phone_frames, 'session.latest')
            assert (event['session_id'], event['latest'], event['latest_kind']) == (
                sid, 'Rename the build step please', 'user')
        finally:
            await phone.close()


def test_row_preview_removes_markdown_task_markers():
    assert session_latest.one_line("Release checks\n- [x] Build passed\n- [ ] Review the changes") == (
        "Release checks Build passed Review the changes"
    )
