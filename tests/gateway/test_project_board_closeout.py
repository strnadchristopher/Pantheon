"""A wrapped-up board task moves to Done on its own; anything the user still has to look at does not."""
import asyncio

import pytest

from gateway import project_board_closeout as closeout
from tests.gateway import test_project_board_status as status_tests
from tests.gateway.test_project_board_status import board_chat, finish, listed, start, stored, turn
from tests.gateway.test_session_assist import run

pytestmark = pytest.mark.usefixtures('authority_cwd_in_tmp')
assist_environment = status_tests.assist_environment
env = status_tests.env


@pytest.fixture
def judged(monkeypatch):
    calls = []
    monkeypatch.setattr(closeout, 'judge', lambda messages: calls.append(messages) or True)
    return calls


async def check(env, pid):
    closeout.consider(env['authority'], [await listed(env, pid)])
    await asyncio.gather(*env['authority']._board_closeout_tasks)
    return await listed(env, pid)


def test_a_closing_instruction_moves_the_card_to_done(env, judged):
    async def go():
        pid, sid = await board_chat(env, repo='')
        turn(env, sid, 'Make the video', 'Here is the video.')
        assert (await check(env, pid))['status'] == 'needs_you' and not judged, 'a first result is never judged'
        turn(env, sid, 'put it in the vault', 'Vaulted.')
        assert (await check(env, pid))['status'] == 'done'
        assert [line['text'] for line in judged[0]] == ['Make the video', 'Here is the video.',
                                                        'put it in the vault', 'Vaulted.']
        assert stored(env, pid)['completed_by'] == 'agent'
        turn(env, sid, 'one more change', 'New version is ready.')
        assert (await listed(env, pid))['status'] == 'needs_you', 'a new message reopens it'
    run(go(), env)


def test_questions_and_failures_are_never_judged(env, judged):
    async def go():
        pid, sid = await board_chat(env, repo='')
        turn(env, sid, 'Make the trailer', 'Here is the trailer.')
        turn(env, sid, 'post it', 'Which account should I use?')
        assert (await check(env, pid))['status'] == 'needs_you'
        finish(env, start(env, sid, 'the main one'), 'Upload failed', outcome='failed')
        assert (await check(env, pid))['status'] == 'needs_you'
        assert not judged
    run(go(), env)


def test_each_turn_is_judged_once_and_a_failed_check_leaves_the_card(env, monkeypatch):
    calls = []

    def broken(messages):
        calls.append(messages)
        raise RuntimeError('model unavailable')
    monkeypatch.setattr(closeout, 'judge', broken)

    async def go():
        pid, sid = await board_chat(env, repo='')
        turn(env, sid, 'Draft it', 'Here is the draft.')
        turn(env, sid, 'send it', 'Sent.')
        for _ in range(2):
            assert (await check(env, pid))['status'] == 'needs_you'
        assert len(calls) == 1
    run(go(), env)


def test_a_message_sent_during_the_check_wins(env, monkeypatch):
    async def go():
        pid, sid = await board_chat(env, repo='')
        turn(env, sid, 'Draft it', 'Here is the draft.')
        turn(env, sid, 'send it', 'Sent.')

        def judge(messages):
            start(env, sid, 'wait, change the subject')
            return True
        monkeypatch.setattr(closeout, 'judge', judge)
        assert (await check(env, pid))['status'] == 'running'
        assert stored(env, pid)['completed_by'] is None
    run(go(), env)
