"""``session.suggest_next`` on the canonical owner: bounded, echoed, quiet when there is nothing to follow."""
from agent import next_prompt
from tests.gateway import test_session_assist
from tests.gateway.test_session_assist import create, rpc, run

env = test_session_assist.env


def test_a_chat_without_a_reply_gets_no_guess_and_no_helper_call(env, monkeypatch):
    asked = []
    monkeypatch.setattr(next_prompt, 'suggest', lambda *a, **k: asked.append(a) or 'never')

    async def go():
        sid = await create(env)
        answer = await rpc(env, 'session.suggest_next', session_id=sid, after='42')
        assert answer == {'session_id': sid, 'after': '42', 'suggestion': None}
        assert asked == []  # nothing settled to follow: no helper call at all
    run(go(), env)


def test_suggest_only_for_the_requested_latest_reply(env, monkeypatch):
    asked = []
    monkeypatch.setattr(next_prompt, 'suggest', lambda _, user, reply, **kw: asked.append((user, reply)) or 'go')

    async def go():
        sid = await create(env)
        messages = test_session_assist.authority_persistence(env['authority']).messages
        test_session_assist.persist_turn(env, sid, 'first', 'A', at=100)
        old = str(messages.latest_row_id(sid, role='assistant'))
        test_session_assist.persist_turn(env, sid, 'second', 'B', at=102)
        latest = str(messages.latest_row_id(sid, role='assistant'))
        stale = await rpc(env, 'session.suggest_next', session_id=sid, after=old)
        assert stale['suggestion'] is None and not asked
        current = await rpc(env, 'session.suggest_next', session_id=sid, after=latest)
        assert current['suggestion'] == 'go' and asked == [('second', 'B')]
    run(go(), env)


def test_the_request_shape_is_checked(env):
    async def go():
        sid = await create(env)
        for params in ({'session_id': sid}, {'session_id': sid, 'after': 7},
                       {'session_id': sid, 'after': 'x' * 201}, {'session_id': sid, 'after': '1', 'extra': True}):
            response = await env['owner'].dispatch({'id': 1, 'method': 'session.suggest_next', 'params': params})
            assert 'error' in response, params
    run(go(), env)