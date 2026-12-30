"""Home's subagent roster: one ledger-backed definition for Home's guidance and every client's count."""
import asyncio
import json
from types import SimpleNamespace

import pytest

from gateway import session_home_dispatch as dispatch
from gateway.session_authority import SessionAuthority
from gateway.session_local import create_local_session
from persistence_assembly import close_stores_under
from tests.fixtures.storage_read import transcript_rows
from tests.gateway.test_home_dispatch import _notices, _stop, rpc
from tests.gateway.test_shared_home import _local, _resume, _viewer, synthetic_owner
from tests.waiting import async_wait_until

pytestmark = pytest.mark.usefixtures('authority_cwd_in_tmp', 'synthetic_owner')


def _frames_with(frames, key):
    return [frame for frame in frames if frame.get('method') == 'event'
            and frame['params'].get('type') == 'session.updated'
            and (frame['params'].get('payload') or {}).get(key)]


@pytest.mark.asyncio
async def test_finished_and_stuck_subagents_leave_the_working_count(tmp_path, monkeypatch):
    """A finished task drops out once its outcome posts; a task whose session stops advancing reads
    stalled, not working. Neither session is ended or archived."""
    schedule = SessionAuthority._schedule
    _runner, authority, _, actor = await _local(tmp_path, monkeypatch)
    monkeypatch.setattr(SessionAuthority, '_schedule', schedule)  # Home's outcome notes really run
    frames = []
    viewer = _viewer(authority, actor, frames)
    store = authority.persistence
    try:
        home = (await _resume(viewer))['session_id']
        done = create_local_session(authority, actor, {'source': 'gui', 'request_id': 'done-task'}).session_id
        stuck = create_local_session(authority, actor, {'source': 'gui', 'request_id': 'stuck-task'}).session_id
        store.state_meta.set(dispatch._ACTIVE, json.dumps({
            done: {'principal': 'p', 'request_id': 'r-done', 'title': 'Beta fast lane', 'phase': 'started'},
            stuck: {'principal': 'p', 'request_id': 'r-stuck', 'title': 'Accelerate agent iteration',
                    'phase': 'started'},
        }))
        # Before supervision both are listed as working: that is the bug's starting point.
        listed = await rpc(viewer, 'subagent.list', session_id=home)
        assert [(t['session'], t['phase']) for t in listed['thralls']] == [(done, 'started'), (stuck, 'started')]

        rows = {
            done: (SimpleNamespace(status='terminal', outcome='completed', admission_id='a-done'),
                   {'final_response': 'Fast lane shipped. Builds publish on merge.'}),
            # A turn parked in a tool call (a blocking wait) that never comes back.
            stuck: (SimpleNamespace(status='started', generation=1, admission_id='a-stuck'), {}),
        }
        monkeypatch.setattr(dispatch, '_read_task', lambda _store, sid, _task: rows[sid])

        assert await dispatch._observe(authority)
        await async_wait_until(lambda: not store.admissions.list(session_id=home), what='outcome card settles')
        assert [row['display_metadata']['home_task']['phase'] for row in _notices(transcript_rows(store, home))] \
            == ['finished']
        listed = await rpc(viewer, 'subagent.list', session_id=home)
        assert [(t['session'], t['phase']) for t in listed['thralls']] == [(stuck, 'started')], \
            'the finished task left the roster; the recent one still works'

        # Hours of silence: the same pass now marks it stalled and tells Home's viewers.
        monkeypatch.setattr(dispatch, 'STALL_SECONDS', 0)
        assert await dispatch._observe(authority)
        listed = await rpc(viewer, 'subagent.list', session_id=home)
        assert listed['thralls'] == [{'session': stuck, 'title': 'Accelerate agent iteration', 'phase': 'stalled'}]
        assert _frames_with(frames, 'thralls_changed'), 'Home viewers re-read the roster on a stall'

        # Activity resumes: back to working, with one more notice. A second quiet pass changes nothing.
        monkeypatch.setattr(dispatch, 'STALL_SECONDS', 10 ** 9)
        seen = len(_frames_with(frames, 'thralls_changed'))
        assert await dispatch._observe(authority)
        assert dispatch.roster(store) == [{'session': stuck, 'title': 'Accelerate agent iteration',
                                           'phase': 'started'}]
        assert await dispatch._observe(authority)
        assert len(_frames_with(frames, 'thralls_changed')) == seen + 1

        # Done and stuck sessions stay open and reopenable: liveness is not archival.
        for sid in (done, stuck):
            saved = store.sessions.get(sid)
            assert saved.ended_at is None and not saved.archived

        # Other sessions never carry Home's roster.
        assert 'thralls' not in await rpc(viewer, 'subagent.list', session_id=stuck)
    finally:
        await _stop(authority)
        await viewer.close()
        close_stores_under(tmp_path)


def test_blocked_beats_stalled_in_the_roster():
    store = SimpleNamespace(state_meta=SimpleNamespace(get=lambda _key: json.dumps({
        's': {'title': 'T', 'phase': 'blocked', 'stalled': True}})))
    assert dispatch.roster(store) == [{'session': 's', 'title': 'T', 'phase': 'blocked'}]
