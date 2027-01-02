"""A running chat's row says what it does, that it is alive and how long is left, and never makes any of it up."""
import json
import sys
import time
from types import SimpleNamespace

import pytest

from gateway import live_progress, session_cron, session_home_attention as attention
from gateway.session_features import FEATURES
from hermes_cli import projects_db
from hermes_cli.sqlite_util import write_txn
from persistence.authority.vocabulary import HOME_SESSION_KEY
from terminal_backends import command_progress
from terminal_backends.local import LocalEnvironment
from terminal_backends.process_registry import process_registry
from tests.gateway.test_home_attention import _card, _chat, _owner, _row
from tests.gateway.test_home_dispatch import rpc
from tests.gateway.test_project_manager import project_gateway
from tests.gateway.test_shared_home import synthetic_owner
from tests.waiting import async_wait_until

pytestmark = pytest.mark.usefixtures('authority_cwd_in_tmp', 'synthetic_owner')

BAR = 'model.safetensors:  {0}%|### | {1}.0G/12.0G [01:00<04:00, 19.0MB/s]'


def _task(env, tmp_path, name='Six mods'):
    sid = _chat(env, name, project_id=env.pid)
    with projects_db.connect_closing(tmp_path / 'projects.db') as db, write_txn(db):
        _card(db, env, env.pid, name, 'running', session=sid, title=name)
    env.authority.executing[sid] = 1
    return sid


def _start(env, sid, command, call='c1'):
    live_progress.note(env.authority, sid, 'tool.start', {'tool_id': call, 'name': 'terminal', 'args': {'command': command}})


def _end(env, sid, call='c1', **more):
    live_progress.note(env.authority, sid, 'tool.complete', {'tool_id': call, 'name': 'terminal', **more})


def _ago(env, sid, seconds):
    live_progress._board(env.authority).chats[sid].active = time.time() - seconds


async def _progress(env, sid):
    return _row(await rpc(env.viewer, 'home.attention'), sid)[1]['progress']


@pytest.mark.asyncio
async def test_a_real_download_shows_its_own_bar_and_reaches_every_client(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        _owner(monkeypatch, env)
        sid = _task(env, tmp_path)
        assert 'live_progress' in FEATURES
        script = tmp_path / 'get.py'
        script.write_text('import sys,time\n' + ''.join(
            f'sys.stdout.write("\\r" + {BAR.format(n * 8, n)!r}); sys.stdout.flush(); time.sleep(1.1)\n' for n in (1, 2)))
        command = f'{sys.executable} {script}'
        _start(env, sid, command)
        command_progress.bind(lambda reader, pid: live_progress.command(env.authority, sid, reader, pid))
        try:
            LocalEnvironment(cwd=str(tmp_path)).execute(command, bounded_capture=True)
        finally:
            command_progress.bind(None)
        said = await _progress(env, sid)
        assert (said['action'], said['command']) == ('Running get.py', command)
        assert said['bar'] | {'at': 0} == {'unit': 'bytes', 'done': 2e9, 'total': 12e9, 'rate': 19e6, 'left': 240.0,
                                           'each': None, 'at': 0}
        env.authority.events = {1: env.viewer.transport}
        await live_progress.tick(env.authority)
        pushed = [frame['params'] for frame in env.frames if frame.get('params', {}).get('type') == 'session.progress']
        assert [item['payload']['progress']['bar']['done'] for item in pushed] == [2e9]
        await live_progress.tick(env.authority)  # nothing moved: nothing is sent
        assert len([f for f in env.frames if f.get('params', {}).get('type') == 'session.progress']) == 1
        _end(env, sid)
        assert (await _progress(env, sid))['bar'] is None


@pytest.mark.asyncio
async def test_steps_are_the_agents_own_list(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        _owner(monkeypatch, env)
        sid = _task(env, tmp_path)
        for done in (0, 1, 2, 3):
            todos = [{'id': str(n), 'content': 'x', 'status': 'completed' if n < done else 'in_progress' if n == done else
                      'pending'} for n in range(6)]
            live_progress.note(env.authority, sid, 'tool.complete', {
                'tool_id': f't{done}', 'name': 'todo_list', 'result': json.dumps({'todos': todos})})
        steps = (await _progress(env, sid))['steps']
        assert (steps['done'], steps['running'], steps['total'], len(steps['each'])) == (3, 1, 6, 2)


@pytest.mark.asyncio
async def test_a_usual_time_needs_runs_that_agree(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        _owner(monkeypatch, env)
        sid = _task(env, tmp_path)
        board = live_progress._board(env.authority)
        for seconds in (120, 240):
            board.remember('cargo build', seconds)
        _start(env, sid, 'cargo  build')
        assert (await _progress(env, sid))['usual'] is None
        board.remember('cargo build', 180)
        assert (await _progress(env, sid))['usual'] == [120, 240]
        await live_progress.tick(env.authority)
        del env.authority.__dict__['_live_progress']  # a restart
        await live_progress.tick(env.authority)
        board = live_progress._board(env.authority)
        assert board.usual('cargo build') == [120, 240]
        board.remember('cargo build', 900)
        assert board.usual('cargo build') is None


@pytest.mark.asyncio
async def test_a_silent_chat_turns_quiet_and_is_looked_at_once(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        _owner(monkeypatch, env)
        sid, asked = _task(env, tmp_path), []
        env.store.state_meta.set(HOME_SESSION_KEY, _chat(env, 'home'))

        async def admit(authority, chat, text, metadata, **more):
            asked.append(text)
            return True
        monkeypatch.setattr(session_cron, '_admit_local_delivery', admit)
        _start(env, sid, './deploy')
        _ago(env, sid, live_progress.QUIET_SECONDS + 5)
        await live_progress.tick(env.authority)
        said = await _progress(env, sid)
        assert (said['quiet'], said['checking'], asked) == (True, False, [])
        _ago(env, sid, live_progress.CHECK_SECONDS + 5)
        await live_progress.tick(env.authority)
        await live_progress.tick(env.authority)
        assert (await _progress(env, sid))['checking'] and len(asked) == 1 and sid in asked[0]
        live_progress.note(env.authority, sid, 'message.delta', {'text': 'x'})
        await live_progress.tick(env.authority)
        said = await _progress(env, sid)
        assert (said['quiet'], said['checking']) == (False, False)


@pytest.mark.asyncio
async def test_a_silent_command_that_works_is_not_quiet(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        _owner(monkeypatch, env)
        sid = _task(env, tmp_path)
        _start(env, sid, 'make')
        live_progress.command(env.authority, sid, None, 1)
        used = iter([((1, 1.0, 0),), ((1, 9.0, 0),), ((1, 9.0, 0),)])
        monkeypatch.setattr(live_progress, '_work', lambda pid: next(used))
        for expected in (True, False, True):  # one look says nothing; then it worked; then it did not
            _ago(env, sid, live_progress.QUIET_SECONDS + 5)
            live_progress._board(env.authority).looked = 0
            await live_progress.tick(env.authority)
            assert (await _progress(env, sid))['quiet'] is expected


@pytest.mark.asyncio
async def test_a_wait_is_never_quiet(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        _owner(monkeypatch, env)
        sid = _task(env, tmp_path)
        _start(env, sid, 'sleep 900')
        _ago(env, sid, live_progress.CHECK_SECONDS + 5)
        await live_progress.tick(env.authority)
        assert not (await _progress(env, sid))['quiet']


@pytest.mark.asyncio
async def test_a_background_job_speaks_for_a_chat_that_waits_for_it(tmp_path, monkeypatch):
    async with project_gateway(tmp_path, monkeypatch) as env:
        _owner(monkeypatch, env)
        sid = _task(env, tmp_path)
        monkeypatch.setattr(process_registry, 'on_progress',
                            lambda session: live_progress.background(env.authority, sid, session))
        process = process_registry.spawn_local("printf '(3/6) installing x\\n'; sleep 30", cwd=str(tmp_path))
        await async_wait_until(lambda: (live_progress.read(env.authority, sid) or {}).get('bar'))
        live_progress.settle(env.authority, sid)
        said = live_progress.read(env.authority, sid)
        assert (said['bar']['done'], said['bar']['total']) == (3, 6) and 'sleep 30' in said['command']
        process_registry.kill_process(process.id)
        await async_wait_until(lambda: not live_progress._board(env.authority).chats[sid].background)


def test_noting_a_frame_is_cheap():
    authority, began = SimpleNamespace(), time.perf_counter()
    for _ in range(20000):
        live_progress.note(authority, 's', 'message.delta', {'text': 'x'})
    assert time.perf_counter() - began < 1
