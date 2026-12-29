"""Compute notices travel owner, Project Manager, main agent through the real owner FIFO, and never to the person."""
from importlib import import_module

import pytest

from gateway import compute_watch as watch
from gateway.session_authority import SessionAuthority
from gateway.session_contract import SessionRef, Submission
from tests.gateway.test_project_manager import board_thread, project_gateway, resolve
from tests.gateway.test_shared_home import synthetic_owner

store = import_module('plugins.compute-scheduler.store')
pytestmark = pytest.mark.usefixtures('authority_cwd_in_tmp', 'synthetic_owner')


def received(env, sid):
    return [row.payload for row in env.store.admissions.list(session_id=sid, pending_only=False)
            if row.request_id.startswith('["compute",')]


def failed_job(owner):
    with store.opened() as db:
        job = store.add(db, 0, title='Build', host='archie', command='false', resources='["cpu"]', seconds=60,
                        fallback='wait', owner=owner)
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
