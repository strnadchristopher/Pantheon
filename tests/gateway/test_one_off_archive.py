"""One-off chats archived on their own, through the authenticated gateway and real stores."""
import time

import pytest

from agent import one_off
from gateway import one_off_archive
from hermes_cli import projects_db
from tests.gateway import test_project_board as board_tests
from tests.gateway.test_session_assist import create, persist_turn, rpc, run, submit

pytestmark = pytest.mark.usefixtures('authority_cwd_in_tmp')
assist_environment = board_tests.assist_environment
env = board_tests.env


@pytest.fixture
def asked(monkeypatch):
    """The titles each model call saw; anything titled ``Open`` still needs the person."""
    calls = []

    def judge(chats):
        calls.append([chat['title'] for chat in chats])
        return {chat['id']: 'Open' not in chat['title'] for chat in chats}
    monkeypatch.setattr(one_off, 'judge', judge)
    monkeypatch.setattr(one_off_archive, '_enabled', lambda: True)
    return calls


def store(env):
    return one_off_archive.authority_persistence(env['authority'])


async def chat(env, title, minutes=30):
    sid = await create(env, f'chat-{title}')
    persist_turn(env, sid, f'Please do {title}', 'Done.', at=time.time() - minutes * 60)
    store(env).sessions.set_title(sid, title)
    return sid


def archived(env, sid):
    return store(env).sessions.get(sid).archived


def test_only_finished_quiet_read_loose_chats_are_archived(env, asked):
    async def go():
        fan, still_open = await chat(env, 'Fan'), await chat(env, 'Open question')
        recent, pinned, unread = await chat(env, 'Recent', 2), await chat(env, 'Pinned'), await chat(env, 'Unread')
        work = await chat(env, 'Work')
        store(env).sessions.set_pinned(pinned, True)
        store(env).sessions.set_read(unread, False)
        with projects_db.connect_closing(env['home'] / 'projects.db') as db:
            pid = projects_db.create_project(db, name='Synthetic')
        await rpc(env, 'session.set_project', session_id=work, project_id=pid)
        await one_off_archive.sweep(env['authority'])
        assert [sorted(call) for call in asked] == [['Fan', 'Open question']]
        assert archived(env, fan)
        assert not any(archived(env, sid) for sid in (still_open, recent, pinned, unread, work))
        await one_off_archive.sweep(env['authority'])
        assert len(asked) == 1, 'a chat is judged once per activity'
    run(go(), env)


def test_a_restored_chat_stays_and_writing_brings_one_back(env, asked):
    async def go():
        restored, continued, manual = [await chat(env, title) for title in ('Restored', 'Continued', 'Manual')]
        await rpc(env, 'session.archive', session_id=manual, archived=True)
        await one_off_archive.sweep(env['authority'])
        assert archived(env, restored) and archived(env, continued)
        await rpc(env, 'session.archive', session_id=restored, archived=False)
        await one_off_archive.sweep(env['authority'])
        assert not archived(env, restored)
        await submit(env, continued, 'and the lamp', 'more')
        assert not archived(env, continued)
        await submit(env, manual, 'one more thing', 'manual')
        assert archived(env, manual), 'one the person archived is theirs'
    run(go(), env)


def test_a_failed_judgement_archives_nothing(env, asked, monkeypatch):
    async def go():
        sid = await chat(env, 'Fan')
        monkeypatch.setattr(one_off, 'judge', lambda chats: one_off.parse('sorry', set()))
        with pytest.raises(ValueError):
            await one_off_archive.sweep(env['authority'])
        assert not archived(env, sid)
    run(go(), env)
