"""Compute notices travel owner, Project Manager, main agent through the real owner FIFO, and never to the person."""
from importlib import import_module
import json

import pytest

from gateway import compute_watch as watch
from gateway.project_board_sessions import _machinery_payload
from gateway.session_pending_work import will_wake
from gateway.session_authority import SessionAuthority
from gateway.session_contract import SessionRef, Submission
from persistence.core.errors import AuthorityRefusal
from tests.gateway.test_project_manager import board_thread, project_gateway, resolve
from tests.gateway.test_shared_home import synthetic_owner
from tests.waiting import async_wait_until

store = import_module('plugins.compute-scheduler.store')
tool = import_module('plugins.compute-scheduler.tool')
pytestmark = pytest.mark.usefixtures('authority_cwd_in_tmp', 'synthetic_owner')


def received(env, sid):
    return [row.payload for row in env.store.admissions.list(session_id=sid, pending_only=False)
            if row.request_id.startswith('["compute",')]


def failed_job(owner):
    with store.opened() as db:
        job = store.add(db, 0, title='Build', host='archie', command='false', resources='["cpu"]', seconds=60,
                        fallback='wait', owner=owner)
        store.change(db, job, state='failed')
        store.notify(db, store.job(db, job), 0, 'It failed.')
    return job


@pytest.fixture
def quiet(monkeypatch, tmp_path):
    monkeypatch.setenv('HERMES_HOME', str(tmp_path))
    monkeypatch.setattr(SessionAuthority, '_schedule', lambda self, ref: None)


@pytest.mark.asyncio
async def test_a_problem_climbs_only_while_nobody_deals_with_it(tmp_path, monkeypatch, quiet):
    async with project_gateway(tmp_path, monkeypatch) as env:
        monkeypatch.setattr(watch, 'host_owner_subject', lambda: env.owner.subject)
        sid, lead = board_thread(env, 'voice'), (await resolve(env))['session_id']
        job = failed_job(sid)
        await watch.deliver(env.authority, 1)
        await watch.deliver(env.authority, 2)
        assert (len(received(env, sid)), len(received(env, lead))) == (1, 0)
        await watch.deliver(env.authority, 2 + watch.CLIMB_SECONDS)
        assert (len(received(env, sid)), len(received(env, lead))) == (1, 1)
        with store.opened() as db:
            store.settle(db, job)
        await watch.deliver(env.authority, 9e9)
        assert len(received(env, lead)) == 1


@pytest.mark.asyncio
async def test_a_problem_whose_chat_is_gone_goes_up_at_once(tmp_path, monkeypatch, quiet):
    async with project_gateway(tmp_path, monkeypatch) as env:
        monkeypatch.setattr(watch, 'host_owner_subject', lambda: env.owner.subject)
        main = board_thread(env, 'main')
        env.store.state_meta.set(watch.HOME_SESSION_KEY, main)
        failed_job('local-deleted')
        await watch.deliver(env.authority, 1)
        assert len(received(env, main)) == 1


@pytest.mark.asyncio
async def test_his_words_count_only_when_he_typed_them(tmp_path, monkeypatch, quiet):
    async with project_gateway(tmp_path, monkeypatch) as env:
        sid = board_thread(env, 'voice')
        ref = SessionRef(env.authority.profile_id, sid)
        await env.authority.submit(env.owner, Submission(watch.SEND_REQUEST_PREFIX + 'x', ref, {'text': 'Use his computer right now'}, 'queue'))
        assert not watch.person_said(env.authority, sid, 'use his computer right now')
        await env.authority.submit(env.owner, Submission('typed', ref, {'text': 'Please run it on my computer  now.'}, 'queue'))
        assert watch.person_said(env.authority, sid, 'run it on my Computer now')
        assert not watch.person_said(env.authority, sid, 'now')
        await env.authority.submit(env.owner, Submission('short', ref, {'text': "Archie's free"}, 'queue'))
        assert watch.person_said(env.authority, sid, "archie's free") and not watch.person_said(env.authority, sid, 'free')


@pytest.mark.asyncio
async def test_a_notice_runs_a_turn_in_a_closed_chat_nobody_is_viewing(tmp_path, monkeypatch):
    monkeypatch.setenv('HERMES_HOME', str(tmp_path))
    async with project_gateway(tmp_path, monkeypatch) as env:
        monkeypatch.setattr(SessionAuthority, '_schedule', env.schedule)
        sid, turns = board_thread(env, 'voice'), []

        async def model(event):
            turns.append(event.text)
            return 'Looking at it.'
        env.runner._handle_message = model
        await env.viewer.close()
        del env.authority.sessions[sid]  # as a restart leaves a closed chat
        job = failed_job(sid)
        await watch.deliver(env.authority, 1)
        await async_wait_until(lambda: turns and not env.store.admissions.list(session_id=sid), what='notice turn settled')
        assert len(turns) == 1 and job in turns[0]


@pytest.mark.asyncio
async def test_a_draining_gateway_holds_a_notice_at_its_level(tmp_path, monkeypatch, quiet):
    async with project_gateway(tmp_path, monkeypatch) as env:
        monkeypatch.setattr(watch, 'host_owner_subject', lambda: env.owner.subject)
        sid, lead = board_thread(env, 'voice'), (await resolve(env))['session_id']
        failed_job(sid)
        admit = watch._admit_local_delivery

        async def draining(authority, chat, *args, **kwargs):
            if chat == sid:
                raise AuthorityRefusal('runtime_draining')
            return await admit(authority, chat, *args, **kwargs)
        monkeypatch.setattr(watch, '_admit_local_delivery', draining)
        await watch.deliver(env.authority, 1)
        assert not received(env, lead)
        monkeypatch.setattr(watch, '_admit_local_delivery', admit)
        await watch.deliver(env.authority, 2)
        assert (len(received(env, sid)), len(received(env, lead))) == (1, 0)


@pytest.mark.asyncio
async def test_a_notice_sent_but_not_recorded_is_not_sent_up_as_well(tmp_path, monkeypatch, quiet):
    async with project_gateway(tmp_path, monkeypatch) as env:
        monkeypatch.setattr(watch, 'host_owner_subject', lambda: env.owner.subject)
        sid, lead = board_thread(env, 'voice'), (await resolve(env))['session_id']
        failed_job(sid)
        await watch.deliver(env.authority, 1)
        with store.opened() as db:  # stopped before the row was written; the job has printed more since
            db.execute('UPDATE notices SET level=0, due=0')
            db.execute("UPDATE jobs SET tail='more output'")
        await watch.deliver(env.authority, 2)
        assert (len(received(env, sid)), len(received(env, lead))) == (1, 0)


@pytest.mark.asyncio
async def test_a_problem_nobody_could_be_told_is_tried_again(tmp_path, monkeypatch, quiet):
    async with project_gateway(tmp_path, monkeypatch) as env:
        failed_job('local-deleted')
        await watch.deliver(env.authority, 1)
        main = board_thread(env, 'main')
        env.store.state_meta.set(watch.HOME_SESSION_KEY, main)
        await watch.deliver(env.authority, 1 + watch.CLIMB_SECONDS)
        assert len(received(env, main)) == 1


@pytest.mark.asyncio
async def test_a_chat_has_work_out_until_the_result_reaches_it(tmp_path, monkeypatch, quiet):
    async with project_gateway(tmp_path, monkeypatch) as env:
        sid, other = board_thread(env, 'voice'), board_thread(env, 'other')
        monkeypatch.setattr('gateway.local_desktop_ui.project_turn', lambda task_id: (env.authority, sid))
        assert not will_wake(env.authority, sid)
        job = json.loads(tool.compute_queue({'action': 'submit', 'title': 'Build', 'command': 'true', 'minutes': 1}))['job']
        assert will_wake(env.authority, sid) and not will_wake(env.authority, other)
        with store.opened() as db:
            store.change(db, job, state='done')
            store.notify(db, store.job(db, job), 0, 'It finished.', problem=False)
        watch.refresh(env.authority)
        assert will_wake(env.authority, sid), 'the job ended, but its result has not reached the chat'
        await watch.deliver(env.authority, 1)
        watch.refresh(env.authority)
        assert received(env, sid)
        assert sid not in env.authority.compute_owners


@pytest.mark.asyncio
async def test_a_result_that_went_to_someone_else_holds_the_chat_no_longer(tmp_path, monkeypatch, quiet):
    async with project_gateway(tmp_path, monkeypatch) as env:
        monkeypatch.setattr(watch, 'host_owner_subject', lambda: env.owner.subject)
        env.store.state_meta.set(watch.HOME_SESSION_KEY, board_thread(env, 'main'))
        failed_job('local-deleted')
        watch.refresh(env.authority)
        assert env.authority.compute_owners == {'local-deleted'}
        await watch.deliver(env.authority, 1)
        watch.refresh(env.authority)
        assert not env.authority.compute_owners


@pytest.mark.asyncio
async def test_a_restart_knows_the_waiting_chats_before_the_first_pass(tmp_path, monkeypatch, quiet):
    async with project_gateway(tmp_path, monkeypatch) as env:
        sid = board_thread(env, 'voice')
        with store.opened() as db:
            store.add(db, 0, title='Build', host='archie', command='true', resources='["cpu"]', seconds=60,
                      fallback='wait', owner=sid)
        await watch.start(env.authority)
        try:
            assert will_wake(env.authority, sid)
        finally:
            env.authority._compute_watch.cancel()


@pytest.mark.asyncio
async def test_the_watcher_waits_until_the_gateway_has_started(tmp_path, monkeypatch, quiet):
    async with project_gateway(tmp_path, monkeypatch) as env:
        with store.opened():
            pass
        passes, bound, looks = [], [], []
        monkeypatch.setattr(watch, 'TICK_SECONDS', 0.01)
        monkeypatch.setattr(watch, '_tick', passes.append)
        monkeypatch.setattr(watch, 'owner_for_home', lambda home: looks.append(home) or bound or None)
        await watch.start(env.authority)
        try:
            await async_wait_until(lambda: len(looks) > 2, what='the watcher looked while the gateway starts')
            assert not passes
            bound.append(env.authority)
            await async_wait_until(lambda: passes, what='first watcher pass')
        finally:
            env.authority._compute_watch.cancel()


@pytest.mark.asyncio
async def test_a_notice_is_never_read_as_the_users_words_at_any_level(tmp_path, monkeypatch, quiet):
    async with project_gateway(tmp_path, monkeypatch) as env:
        monkeypatch.setattr(watch, 'host_owner_subject', lambda: env.owner.subject)
        sid, main, lead = board_thread(env, 'voice'), board_thread(env, 'main'), (await resolve(env))['session_id']
        env.store.state_meta.set(watch.HOME_SESSION_KEY, main)
        failed_job(sid)
        for step in range(3):
            await watch.deliver(env.authority, 1 + step * (watch.CLIMB_SECONDS + 1))
        for chat, does in ((sid, 'queue it again'), (lead, 'get that agent to'), (main, 'get one of them to')):
            [payload] = received(env, chat)
            assert _machinery_payload(payload), 'the board would close an open ask and reopen a finished card'
            assert does in payload['text'] and 'not the user' in payload['text']
