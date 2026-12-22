"""A Stop for a turn whose execution already returned never reaches the next turn's agent (#143290)."""
import asyncio
from types import SimpleNamespace

import pytest

from tests.gateway.test_session_authority_cancel_settlement import ACTOR, REF, _authority, _submit


@pytest.mark.asyncio
async def test_stop_while_the_finished_turn_settles_spares_the_next_turns_agent(tmp_path, monkeypatch):
    from gateway import session_finite, session_settlement_recovery

    db, authority = _authority(tmp_path, monkeypatch)
    stops = []
    next_agent = SimpleNamespace(interrupt=lambda *a, **k: stops.append('next'))
    # Own-agent runs (/v1/runs) install the next turn's agent on the route before it is claimed.
    authority.runner._running_agents = {'route': next_agent}
    authority.runner._resident_agent_for = lambda route: next_agent
    returned, settle = asyncio.Event(), asyncio.Event()
    settle_with_retry = session_settlement_recovery.settle_with_retry

    async def lagging_settlement(*args):
        returned.set()
        await asyncio.wait_for(settle.wait(), 5)
        return await settle_with_retry(*args)
    monkeypatch.setattr(session_settlement_recovery, 'settle_with_retry', lagging_settlement)
    async def finished(authority, ref, row):
        # As every real execution path does once its worker returned: the result waits for settlement.
        authority.pending_results[row['admission_id']] = {'result': {'final_response': 'done'}, 'usage': {}}
        return 'done'
    monkeypatch.setattr(session_finite, 'execute_finite_admission', finished)

    with db:
        await _submit(authority, 'finished')
        await asyncio.wait_for(returned.wait(), 5)
        handle = authority._handle(REF)
        assert handle.execution_state == 'running'  # the lagging settlement still reads as its claim
        await authority.interrupt(ACTOR, REF, handle.execution_generation)
        settle.set()
        await asyncio.wait_for(authority.sessions['s'].task, 5)
    assert stops == [], 'the Stop for the returned turn must not cancel the next one'


@pytest.mark.asyncio
@pytest.mark.parametrize('returned', [True, False])
async def test_a_stop_or_steer_lands_only_on_a_turn_that_has_not_returned(tmp_path, monkeypatch, returned):
    """The turn's own adopted agent, its result stored and only settlement left: a Stop reaches just the
    children it registered, reports it did not land, and a steer finds no agent. A live turn takes both."""
    from gateway import session_finite

    db, authority = _authority(tmp_path, monkeypatch)
    hits, landed = [], []
    child = SimpleNamespace(interrupt=lambda *a, **k: hits.append('child'))
    agent = SimpleNamespace(interrupt=lambda *a, **k: hits.append('turn'), steer=lambda *a, **k: True,
                            _active_children=[child])
    parked, proceed = asyncio.Event(), asyncio.Event()

    async def turn(authority, ref, row):
        authority.adopt_agent('s', row['generation'], agent)
        if returned:
            authority.pending_results[row['admission_id']] = {'result': {'final_response': 'done'}, 'usage': {}}
        parked.set()
        await asyncio.wait_for(proceed.wait(), 5)
        return 'done'
    monkeypatch.setattr(session_finite, 'execute_finite_admission', turn)

    with db:
        await _submit(authority, 'turn')
        await asyncio.wait_for(parked.wait(), 5)
        generation = authority._handle(REF).execution_generation
        with authority.sessions['s'].event_stream.lock:
            assert authority.steer_agent(REF, generation, 'more') == (None if returned else agent, False)
        await authority.interrupt(ACTOR, REF, generation, on_stopped=landed.append)
        assert (hits, landed) == ((['child'], [False]) if returned else (['turn'], [True]))
        proceed.set()
        await asyncio.wait_for(authority.sessions['s'].task, 5)
