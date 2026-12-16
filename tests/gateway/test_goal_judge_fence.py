"""The gateway's post-turn goal judge never saves over a goal changed while it ran.

A ``/goal continue N`` (a fresh round of the same goal) sent while the slow post-turn judge is out
must keep its new budget: the judge's stale verdict is dropped with its notice and continuation.
"""
from types import SimpleNamespace

import pytest

from gateway.config import GatewayConfig, Platform
from hermes_cli.goals import manager as goals


@pytest.mark.asyncio
async def test_a_continue_sent_while_the_gateway_judge_runs_keeps_its_round(monkeypatch):
    from gateway.run import GatewayRunner
    from hermes_cli.goal_command import dispatch_goal_command

    goals._DB_CACHE.clear()
    sid = 'gateway-continue-race'
    goals.GoalManager(session_id=sid, default_max_turns=2).set('ship the feature')

    def judge(*_a, **_kw):  # the user continues the goal while its judge call is still out
        dispatch_goal_command(goals.GoalManager(session_id=sid), 'continue 5', authorize_gate=lambda: None)
        return ('continue', 'not yet', False, None, False)

    monkeypatch.setattr(goals, 'judge_goal', judge)
    runner = GatewayRunner(GatewayConfig())
    notices, deliveries = [], []

    async def manager(*_a, **_kw):
        return goals.GoalManager(session_id=sid, default_max_turns=2)

    async def executor(fn):
        return fn()

    async def notice(_source, message, **_kw):
        notices.append(message)

    monkeypatch.setattr(runner, '_post_turn_manager', manager)
    monkeypatch.setattr(runner, '_run_in_executor_with_context', executor)
    monkeypatch.setattr(runner, '_defer_goal_status_notice_after_delivery', notice)
    monkeypatch.setattr(runner, '_delivery_adapter_for', lambda source: deliveries.append(source))

    await runner._post_turn_goal_continuation(
        session_entry=SimpleNamespace(session_id=sid), source=SimpleNamespace(platform=Platform.TELEGRAM),
        final_response='worked on it')

    state = goals.load_goal(sid)
    assert (state.status, state.turns_used, state.max_turns, state.round) == ('active', 0, 5, 1)
    assert notices == [] and deliveries == []
