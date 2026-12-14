"""A session whose model quota is exhausted does not start turns for machine notices."""
import asyncio
from types import SimpleNamespace

import pytest

from gateway import quota_hold
from gateway.platforms.event import MessageEvent
from gateway.session_home_threads import _idle_gap_elapsed
from session_rules.turns import HOME_HISTORY_DIGEST
from tests.waiting import async_wait_until


def _row(role, kind=None, metadata=None, text=''):
    return SimpleNamespace(role=role, display_kind=kind, display_metadata=metadata, content=text)


def _failed(resets_at, model='claude-opus'):
    return _row('assistant', 'failed_turn', {'error_surface': {'code': 'usage_window', 'resets_at': resets_at,
                                                                'model': model}})


class _Store:
    def __init__(self, rows, model='claude-opus'):
        self.rows = rows
        self.model = model
        self.reads = 0
        self.messages = SimpleNamespace(read_conversation=self.read_conversation)
        self.sessions = SimpleNamespace(get=lambda sid: SimpleNamespace(model=self.model))

    def read_conversation(self, sid, request):
        self.reads += 1
        return tuple(self.rows)


def _notice(n):
    event = MessageEvent(text=f'process {n} finished\n\n[INTERNAL NOTIFICATION — x]', internal=True,
                         metadata={'display_kind': 'process_complete', 'display_text': f'Background Process Finished: {n}'})
    return event, {'type': 'completion', 'session_id': f'p{n}'}


@pytest.fixture
def clock(monkeypatch):
    now = [1000.0]
    monkeypatch.setattr(quota_hold, '_now', lambda: now[0])
    monkeypatch.setattr(quota_hold, 'POLL_SECONDS', 0.01)
    return now


def _wire(monkeypatch, store):
    monkeypatch.setattr(quota_hold, 'authority_persistence', lambda authority: store)
    admitted = []

    async def admit(runner, authority, adapter, event, evt, identity):
        admitted.append((event, evt, identity))

    return SimpleNamespace(), admitted, admit


def test_quota_until_reads_the_latest_outcome(clock):
    assert quota_hold.quota_until(_Store([_row('user'), _failed(2000.0), _row('user')]), 's') [0] == 2000.0
    assert quota_hold.quota_until(_Store([_failed(900.0)]), 's') is None  # reset passed
    assert quota_hold.quota_until(_Store([_failed(2000.0), _row('assistant')]), 's') is None  # a reply since
    assert quota_hold.quota_until(_Store([_failed(2000.0)], model='other'), 's') is None  # model changed
    assert quota_hold.quota_until(_Store([_failed(2000.0), _row('assistant', HOME_HISTORY_DIGEST)]), 's') is not None


@pytest.mark.asyncio
async def test_notices_after_a_quota_failure_are_held_then_delivered_once(clock, monkeypatch):
    store = _Store([_row('user'), _failed(2000.0)])
    runner, admitted, admit = _wire(monkeypatch, store)
    for n in range(5):
        event, evt = _notice(n)
        assert await quota_hold.hold_if_exhausted(runner, None, object(), event, evt, f'id{n}', 's', admit)
    release = runner._quota_held['s'].task
    await async_wait_until(lambda: store.reads >= 3, what='the release task to poll again')
    assert admitted == []  # no wake, so no provider call and no boundary row
    assert [r.display_kind for r in store.rows] == [None, 'failed_turn']
    clock[0] = 2001.0
    await asyncio.wait_for(release, timeout=10)
    assert len(admitted) == 1
    event, _evt, _identity = admitted[0]
    assert all(f'process {n} finished' in event.text for n in range(5))
    assert event.metadata['automation_identities'] == [f'id{n}' for n in range(5)]


@pytest.mark.asyncio
async def test_a_successful_reply_releases_the_hold_early(clock, monkeypatch):
    store = _Store([_failed(2000.0)])
    runner, admitted, admit = _wire(monkeypatch, store)
    for n in range(2):
        event, evt = _notice(n)
        assert await quota_hold.hold_if_exhausted(runner, None, object(), event, evt, f'id{n}', 's', admit)
    release = runner._quota_held['s'].task
    store.rows.append(_row('assistant', text='fine'))  # the user's prompt succeeded
    await asyncio.wait_for(release, timeout=10)
    assert len(admitted) == 1


@pytest.mark.asyncio
async def test_no_quota_failure_means_no_hold(clock, monkeypatch):
    runner, _admitted, admit = _wire(monkeypatch, _Store([_row('user'), _row('assistant')]))
    event, evt = _notice(0)
    assert not await quota_hold.hold_if_exhausted(runner, None, object(), event, evt, 'id0', 's', admit)


def test_a_quota_failure_is_no_reason_for_a_new_home_thread(tmp_path):
    history = [{'role': 'assistant', 'content': 'hi', 'timestamp': 1.0},
               {'role': 'assistant', 'content': 'x', 'display_kind': 'failed_turn', 'timestamp': 500.0,
                'display_metadata': {'error_surface': {'resets_at': 9999.0}}}]
    store = SimpleNamespace(scope=SimpleNamespace(profile_dir=tmp_path),
                            usage=SimpleNamespace(prompt_cache_clock=lambda sid: None))
    assert _idle_gap_elapsed(store, 's', history[:1], 300, 1000.0) is True  # cold without the failure
    assert _idle_gap_elapsed(store, 's', history, 300, 1000.0) is False


def test_the_stored_failed_row_names_the_reset(monkeypatch):
    import time
    from agent.turn_failure_copy import quota_failure_line
    resets = time.time() + 3600
    line = quota_failure_line({'code': 'usage_window', 'layer': 'billing', 'resets_at': resets,
                               'message': "Claude 5-hour limit reached"})
    assert line.startswith('Claude 5-hour limit reached. Resets ')
    assert quota_failure_line({'code': 'rate_limit', 'resets_at': resets}).startswith(
        'The model provider is rate-limiting requests. Resets ')
    assert quota_failure_line({'code': 'rate_limit'}) is None
