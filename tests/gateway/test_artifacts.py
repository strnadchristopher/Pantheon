"""``artifacts.list`` through the authenticated session gateway: past deliveries, kept copies, reports."""
import json
import os
from pathlib import Path

import pytest

from gateway import artifacts as indexer
from gateway.daily_results import authority_persistence
from persistence.conversation.messages import NewMessage
from tests.gateway import test_project_board as board_tests
from tests.gateway.test_session_assist import create, persist_turn, rpc, run
from tests.waiting import async_wait_until

pytestmark = pytest.mark.usefixtures('authority_cwd_in_tmp')
assist_environment = board_tests.assist_environment
env = board_tests.env


@pytest.fixture(autouse=True)
def desktop(env):
    actor = env['owner'].actor
    env['authority']._native_legacy_transports = {actor.transport_id: actor}


async def listing(env, **params):
    """What a client holds once the pass its read started is over."""
    env['authority'].__dict__.pop('_artifacts_indexed', None)
    assert (await rpc(env, 'artifacts.list', **params))['indexing']
    await async_wait_until(lambda: env['authority']._artifacts_task is None)
    page = await rpc(env, 'artifacts.list', **params)
    assert not page['indexing']
    return page


async def thread(env, title):
    sid = await create(env, f'chat-{title}')
    authority_persistence(env['authority']).sessions.set_title(sid, title)
    return sid


def tool(env, sid, name, args, result, at):
    messages = authority_persistence(env['authority']).messages
    messages.append(sid, NewMessage.from_live({'role': 'assistant', 'content': '', 'timestamp': at, 'tool_calls': [
        {'id': f'c{at}', 'type': 'function', 'function': {'name': name, 'arguments': json.dumps(args)}}]}))
    messages.append(sid, NewMessage.from_live({'role': 'tool', 'content': json.dumps(result), 'tool_call_id': f'c{at}',
                                               'tool_name': name, 'timestamp': at + .1}))


def test_past_deliveries_from_every_thread_outlive_their_files(env, tmp_path):
    async def go():
        shot, app = tmp_path / 'hero.png', tmp_path / 'site' / 'index.html'
        shot.write_bytes(b'png')
        app.parent.mkdir()
        app.write_text('<title>Tide &amp; Moon</title><script src="app.js"></script><img src="../hero.png">')
        (app.parent / 'app.js').write_text('go()')
        first, second = await thread(env, 'Mockups'), await thread(env, 'Site')
        persist_turn(env, first, 'draw', f'Here it is.\n\nMEDIA:{shot}', at=100)
        persist_turn(env, second, 'build', f'MEDIA:{app}\nMEDIA:{tmp_path}/gone.png', at=200)

        listed = await listing(env)
        assert [(a['kind'], a['title'], a['session_id'], a['thread']) for a in listed['artifacts']] == [
            ('web_app', 'Tide & Moon', second, 'Site'), ('image', 'Hero', first, 'Mockups')]
        os.remove(shot)
        os.remove(app)
        page, image = (Path(a['path']) for a in (await listing(env))['artifacts'])
        assert image.read_bytes() == b'png'
        # The page carries what stood beside it, and nothing from outside its folder.
        assert 'data:text/javascript;base64,' in page.read_text() and '../hero.png' in page.read_text()
        mine = await listing(env, session_id=first)
        assert [a['title'] for a in mine['artifacts']] == ['Hero']

    run(go(), env)


def test_a_file_delivered_again_is_one_artifact_with_its_new_contents(env, tmp_path):
    async def go():
        shot = tmp_path / 'chart.png'
        shot.write_bytes(b'one')
        os.utime(shot, (10, 10))
        sid = await thread(env, 'Chart')
        persist_turn(env, sid, 'draw', f'MEDIA:{shot}', at=100)
        before, = (await listing(env))['artifacts']
        shot.write_bytes(b'two')
        persist_turn(env, sid, 'again', f'MEDIA:{shot}', at=300)
        after, = (await listing(env))['artifacts']
        assert after['id'] == before['id'] and after['created_at'] > before['created_at']
        assert Path(after['path']).read_bytes() == b'two'

    run(go(), env)


def test_a_report_is_an_artifact_of_its_thread_once(env, monkeypatch):
    from importlib import import_module
    report = import_module('plugins.hermes-reports.report')
    monkeypatch.setenv('HERMES_HOME', str(env['home']))

    async def go():
        sid = await thread(env, 'Speed')
        args = {'title': 'Twice as fast', 'summary': 'It is.', 'sections': [{'heading': 'How', 'text': 'Less work.'}]}
        result = json.loads(report.create_report(args))
        tool(env, sid, 'create-report', args, result, 100)
        persist_turn(env, sid, 'thanks', f"MEDIA:{result['report']}", at=200)
        listed = (await listing(env))['artifacts']
        assert [(a['kind'], a['title'], a['session_id'], a['path']) for a in listed] == [
            ('report', 'Twice as fast', sid, result['report'])]

    run(go(), env)


def test_credentials_and_quoted_paths_are_not_artifacts(env, tmp_path):
    async def go():
        secret = env['home'] / '.env'
        secret.write_text('KEY=1')
        note = tmp_path / 'note.md'
        note.write_text('# hi')
        sid = await thread(env, 'Talk')
        persist_turn(env, sid, f'MEDIA:{note}', f'MEDIA:{secret}\n\n```\nMEDIA:{note}\n```', at=100)
        assert (await listing(env))['artifacts'] == []

    run(go(), env)


def test_text_finds_artifacts_by_title_and_by_thread(env, tmp_path):
    async def go():
        for name, title in (('hero', 'Mockups'), ('chart', 'Speed')):
            (tmp_path / f'{name}.png').write_bytes(b'x')
            persist_turn(env, await thread(env, title), 'draw', f'MEDIA:{tmp_path}/{name}.png', at=100)
        for query, found in (('HERO', ['Hero']), ('speed', ['Chart']), ('nothing', [])):
            page = await listing(env, query=query)
            assert [a['title'] for a in page['artifacts']] == found
            assert page['counts'] == ({'image': 1} if found else {})

    run(go(), env)


def test_older_artifacts_come_a_page_at_a_time(env, tmp_path, monkeypatch):
    monkeypatch.setattr(indexer, '_PAGE', 2)

    async def go():
        sid = await thread(env, 'Many')
        for at in range(5):
            (tmp_path / f'{at}.png').write_bytes(b'x')
            persist_turn(env, sid, 'draw', f'MEDIA:{tmp_path}/{at}.png', at=100 + at)
        page, titles = await listing(env), []
        while True:
            titles += [a['title'] for a in page['artifacts']]
            if not page['next']:
                break
            page = await listing(env, before=page['next'])
        assert titles == ['4', '3', '2', '1', '0']

    run(go(), env)
