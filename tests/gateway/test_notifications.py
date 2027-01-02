"""What notifies the person (docs/notifications-contract.md): real ledger turns, prompts and RPCs through the
authority. The model that reads a finished reply and Apple are the only stand-ins."""
import asyncio
import json
import signal
import time
from types import SimpleNamespace
import uuid

import pytest

from approval import gate as approval_gate
from approval.gateway_wait import _ApprovalEntry
from gateway import asks, notification_wording as wording, notifications, phone_push, project_board_sessions
from gateway.session_persistence import authority_persistence
from tests.gateway import test_project_board_status as board
from tests.gateway.test_session_assist import create, rpc, run, submit

pytestmark = pytest.mark.usefixtures('authority_cwd_in_tmp')
assist_environment = board.assist_environment
env = board.env

TEST_TIMEOUT = 120  # seconds for one test, its setup excluded


@pytest.fixture(autouse=True)
def fails_fast(request, env):
    """A test that spins without yielding never reaches ``run``'s own timeout, so a signal ends it."""
    if not hasattr(signal, 'SIGALRM'):
        yield
        return

    def expired(signum, frame):
        raise TimeoutError(f'{request.node.name} ran longer than {TEST_TIMEOUT}s')
    before = signal.signal(signal.SIGALRM, expired)
    # It repeats, because the event loop swallows an exception raised inside one of its callbacks.
    signal.setitimer(signal.ITIMER_REAL, TEST_TIMEOUT, 1)
    try:
        yield
    finally:
        signal.setitimer(signal.ITIMER_REAL, 0)
        signal.signal(signal.SIGALRM, before)


NO_ASK = {'needs_you': False, 'ask': '', 'yes_no': False}


@pytest.fixture
def world(env, monkeypatch):
    """``told``: every event a client got; ``pushed``: every Apple push; ``reads``: what the model was given."""
    state = SimpleNamespace(env=env, told=[], pushed=[], reads=[], verdict=NO_ASK, authority=env['authority'])

    def model(instructions, text):
        state.reads.append(text)
        if isinstance(state.verdict, Exception):
            raise state.verdict
        return json.dumps(state.verdict) if instructions == wording._JUDGE else 'The work is finished.'
    monkeypatch.setattr(wording, '_model', model)
    monkeypatch.setattr(phone_push, '_send', lambda home, payload, collapse=None: state.pushed.append(payload) or 1)

    def write(frame):
        if frame['params']['type'] == 'notification.changed':
            state.told.append(dict(frame['params']['payload']['notification']))
    monkeypatch.setattr('gateway.session_home_attention.host_owner_subject', lambda: env['owner'].actor.subject)
    state.authority.events['desk'] = SimpleNamespace(write=write)
    state.authority.events['phone'] = SimpleNamespace(write=lambda frame: None)
    return state


async def look(world):
    """Two passes with everything they started finished: the second must have nothing to add."""
    for _ in range(2):
        await notifications.look(world.authority)
        held = notifications.gate(world.authority)
        while held.tasks:
            await asyncio.gather(*held.tasks)
            await asyncio.sleep(0)  # gathering finished tasks does not yield, and a callback empties the set
        if held.last_push:
            await held.last_push


def opened(world):
    return [wire for wire in world.told if wire['state'] == 'open']


def say(world, sid, user, reply, **kwargs):
    """One whole turn, ending the way ``_execute_claimed`` ends it."""
    board.turn(world.env, sid, user, reply, **kwargs)
    notifications.turn_ended(world.authority, sid)


async def answer(world, wire, choice, request_id=None):
    return await rpc(world.env, 'notifications.answer', id=wire['id'], answer=choice,
                     request_id=request_id or uuid.uuid4().hex)


def park(world, sid, command, request_id):
    """An approval parked on *sid*'s running turn."""
    world.authority.executing[sid] = 1
    entry = _ApprovalEntry({'command': command, 'description': 'needs a decision', 'choices': ['once', 'deny'],
                            'request_id': request_id})
    route = f'route-{request_id}'
    with approval_gate._lock:
        approval_gate._gateway_queues.setdefault(route, []).append(entry)
    world.authority.sessions[sid].controls.register(sid, route, 1, entry.data)
    return entry


def test_turn_ends_and_workers_are_silent(world):
    async def go():
        sid = await create(world.env)
        say(world, sid, 'Look into the flood', 'I looked into it and here is what I found.')
        world.verdict = {'needs_you': True, 'ask': 'Should I go on?', 'yes_no': True}
        worker = await create(world.env, 'worker')
        authority_persistence(world.authority).sessions.set_hidden(worker, True)
        say(world, worker, 'Do a slice', 'Slice finished. Should I go on?')
        await look(world)
        assert world.told == world.pushed == world.reads == []
        # A closing question that needs nobody is read, and stays silent.
        world.verdict = NO_ASK
        say(world, sid, 'And the logs?', 'The logs are clean. Want me to also tidy them?')
        await look(world)
        assert len(world.reads) == 1 and world.told == []
    run(go(), world.env)


def test_every_turn_the_gateway_runs_is_read_when_it_ends(world):
    async def go():
        sid = await create(world.env)
        await submit(world.env, sid, 'hello', 'i1')
        assert sid in world.authority._notification_ended
        await look(world)
        assert world.authority._notification_ended == {} and world.told == []  # it failed; that alone is no ask
    run(go(), world.env)


def test_a_finished_assignment_says_done_once(world):
    async def go():
        await notifications.look(world.authority)
        pid, sid = await board.board_chat(world.env, repo='')
        claimed = board.start(world.env, sid, 'Rename the variable')
        project_board_sessions.complete_from_agent(world.authority, sid)
        board.write(world.env, sid, {'role': 'user', 'content': 'Rename the variable'},
                    {'role': 'assistant', 'content': 'Renamed.'})
        board.finish(world.env, claimed, 'Renamed.')
        notifications.turn_ended(world.authority, sid)
        await observe(world, pid)
        await look(world)
        done, = opened(world)
        assert (done['kind'], done['title'], done['body'], done['session_id'], done['answers']) == (
            'done', f"Ready for Review: {done['session_name']}", 'Renamed.', sid, [])
        # A later silent wake, a second look and a restarted gateway tell nothing new.
        say(world, sid, 'Process finished', '[SILENT]', automation=True)
        world.authority.__dict__.pop('_notifications')
        await observe(world, pid)
        await look(world)
        assert len(opened(world)) == 1 and len(world.pushed) == 1
    run(go(), world.env)


async def observe(world, pid):
    """What the board observer hands the gate for one project."""
    card = await board.listed(world.env, pid)
    notifications.cards_seen(world.authority, SimpleNamespace(id=pid, name='Sample'), [card],
                             [board.stored(world.env, pid)])


def request_cards(world, *statuses):
    """One manager request with a card per status, as the board observer hands it over."""
    now = world.at = getattr(world, 'at', int(time.time()) + 1)
    cards = [{'id': f'c{i}', 'title': f'Part {i}', 'status': status, 'session_id': None, 'detail': f'Result {i}.', 'pr': None,
              'moved_at': now} for i, status in enumerate(statuses)]
    notifications.cards_seen(world.authority, SimpleNamespace(id='p', name='Sample'), cards,
                             [{'id': card['id'], 'completed_by': 'agent', 'request': 'turn-1', 'goal': None, 'result': None, 'pr': None}
                              for card in cards])


@pytest.mark.parametrize('words, bodies', [
    ('All three fixes are in.', ['All three fixes are in.']),  # the main agent's own text
    ('', ['The work is finished.']),                           # silence never hides finished work
    (None, ['The work is finished.']),                         # no main agent: told plainly, never dropped
])
def test_a_request_is_told_once_when_its_last_thread_is_done(world, monkeypatch, words, bodies):
    asked = []

    async def main_agent(authority, key, facts):
        asked.append(facts)
        return words
    monkeypatch.setattr(notifications, '_main_agent_words', main_agent)
    monkeypatch.setattr(wording, 'BODY_MAX', 30)

    async def go():
        await notifications.look(world.authority)
        for unfinished in ('running', 'needs_you', 'pr_open'):
            request_cards(world, 'done', 'done', unfinished)
            await look(world)
            assert asked == [] and opened(world) == []
        request_cards(world, 'done', 'done', 'done')
        await look(world)
        world.authority.__dict__.pop('_notifications')  # a restarted gateway
        await look(world)
        request_cards(world, 'done', 'done')  # one card dismissed, or moved on to follow-up work
        await look(world)
        facts, = asked
        assert [item['result'] for item in facts['results']] == ['Result 0.', 'Result 1.', 'Result 2.']
        assert [(wire['kind'], wire['body']) for wire in opened(world)] == [('done', body) for body in bodies]
        assert len(world.pushed) == len(bodies)
    run(go(), world.env)


@pytest.mark.parametrize('outcome, declared, pr, told', [
    ('completed', None, None, True),
    ('interrupted', None, None, False),
    ('failed', None, None, False),
    ('interrupted', 'agent', None, True),
    ('interrupted', None, 'merged', True),
    ('interrupted', None, 'closed', False),
])
def test_a_stopped_thread_is_not_announced_as_done(world, monkeypatch, outcome, declared, pr, told):
    turn = SimpleNamespace(admission_id='a1', status='terminal', outcome=outcome)
    monkeypatch.setattr(notifications, '_standing', lambda authority, sid: (turn, turn))
    monkeypatch.setattr(notifications, '_card_result', lambda authority, card: ('done:s:a1', 'Result.'))
    card = {'id': 'c', 'title': 'Part', 'status': 'done', 'session_id': 's', 'moved_at': int(time.time()) + 1,
            'pr': pr and {'detail': pr}}
    row = {'id': 'c', 'completed_by': declared, 'request': 'turn-1', 'goal': None, 'result': None, 'pr': pr and json.dumps({'detail': pr})}
    held = notifications.gate(world.authority)
    notifications.cards_seen(world.authority, SimpleNamespace(id='p', name='Sample'), [card], [row])
    found, _ = notifications._finished_requests(world.authority, held)
    assert bool(found) is told


def test_a_merge_outranks_the_threads_older_words(world, monkeypatch):
    asked = []

    async def no_main_agent(authority, key, facts):
        asked.append(facts)
    monkeypatch.setattr(notifications, '_main_agent_words', no_main_agent)
    pr = {'detail': 'Merged'}
    card = {'id': 'c', 'title': 'Export fix', 'status': 'done', 'session_id': None, 'pr': pr,
            'detail': 'The pull request is ready to merge.', 'moved_at': int(time.time()) + 1}
    row = {'id': 'c', 'completed_by': None, 'request': 'turn-1', 'goal': None, 'result': None, 'pr': json.dumps(pr)}

    async def go():
        await notifications.look(world.authority)
        notifications.cards_seen(world.authority, SimpleNamespace(id='p', name='Sample'), [card], [row])
        await look(world)
        assert asked[0]['results'][0]['pull_request'] == 'merged'
        assert [wire['body'] for wire in opened(world)] == ['Export fix: Merged.']
    run(go(), world.env)


def test_a_card_he_marks_done_himself_is_silent(world):
    async def go():
        await notifications.look(world.authority)
        pid, sid = await board.board_chat(world.env, repo='')
        say(world, sid, 'Research the options', 'Which option do you want?')
        await board.listed(world.env, pid)  # reading the turn records its question
        store = authority_persistence(world.authority)
        asks.climb(store, asks.open_for(store, sid)['id'], 'person')
        await rpc(world.env, 'projects.board.act', project_id=pid, id='task', action='complete',
                  revision=(await board.listed(world.env, pid))['revision'])
        await observe(world, pid)
        await look(world)
        assert board.stored(world.env, pid)['completed_by'] == 'user' and opened(world) == []
    run(go(), world.env)


def test_an_oracle_assignment_waits_for_its_answer_and_survives_a_restart(world):
    async def go():
        sid = await create(world.env)
        world.verdict = {'needs_you': True, 'ask': 'Merge PR #131 into beta?', 'yes_no': True}
        say(world, sid, 'Fix the bug', 'Fixed. PR #131 is ready. Merge it?')
        notifications.assignment_settled(world.authority, sid, 'Fix the bug')
        await look(world)
        assert [wire['kind'] for wire in opened(world)] == ['needs_you']
        world.verdict = NO_ASK
        say(world, sid, 'Yes', 'Merged.')
        world.authority.__dict__.pop('_notifications')
        world.authority.__dict__.pop('_notification_ended')
        await look(world)
        assert [(wire['kind'], wire['title']) for wire in opened(world)][1:] == [('done', 'Ready for Review: Fix the bug')]
    run(go(), world.env)


def test_a_finished_turns_ask_is_whole_and_yes_reaches_that_chat_once(world):
    async def go():
        sid = await create(world.env)
        ask = 'Merge PR #131 into beta?'
        world.verdict = {'needs_you': True, 'ask': ask, 'yes_no': True}
        report = 'Long background. ' * 60 + 'Should I merge PR #131 into beta?'
        say(world, sid, 'Fix it', report)
        await look(world)
        wire, = opened(world)
        assert wire['title'] == f"Needs You: {wire['session_name']}" and wire['body'] == ask
        assert [choice['id'] for choice in wire['answers']] == ['yes', 'no']
        assert world.pushed[0]['notification'] == wire and world.pushed[0]['aps']['category'] == 'needs_you_yes_no'
        assert report in world.reads[0], 'the ask is read from the whole reply'
        tap = uuid.uuid4().hex
        first = await answer(world, wire, 'yes', tap)
        assert first['outcome'] == 'accepted' and first['notification']['cleared_reason'] == 'answered'
        assert (await answer(world, wire, 'yes', tap))['outcome'] == 'accepted', 'a retry of the same tap'
        other = await answer(world, wire, 'no')
        assert other['outcome'] == 'already_answered' and 'nothing was done' in other['message']
        sent = [row.payload['text'] for row in authority_persistence(world.authority).admissions.list(
            session_id=sid, pending_only=False) if ask in row.payload.get('text', '')]
        assert len(sent) == 1 and sent[0].startswith('Yes.')
    run(go(), world.env)


def test_an_answer_after_he_wrote_back_does_nothing_and_says_so(world):
    async def go():
        sid = await create(world.env)
        world.verdict = {'needs_you': True, 'ask': 'Delete the old branch?', 'yes_no': True}
        say(world, sid, 'Clean up', 'Delete the old branch?')
        await look(world)
        wire, = opened(world)
        board.turn(world.env, sid, 'Keep it, but rename it', 'Renamed.')
        late = await answer(world, wire, 'yes')
        assert late['outcome'] == 'already_answered' and 'nothing was done' in late['message']
        texts = [row.payload.get('text', '') for row in authority_persistence(world.authority).admissions.list(
            session_id=sid, pending_only=False)]
        assert not any('Delete the old branch?' in text for text in texts)
        assert (await rpc(world.env, 'notifications.list'))['notifications'] == []
    run(go(), world.env)


def test_yes_approves_the_exact_command_shown_and_never_the_next_one(world):
    async def go():
        sid = await create(world.env)
        first = park(world, sid, 'git push origin fix', 'appr-1')
        await look(world)
        wire, = opened(world)
        assert wire['body'] == 'Run “git push origin fix”?'
        assert (await answer(world, wire, 'yes'))['outcome'] == 'accepted' and first.result == 'once'
        second = park(world, sid, 'rm -rf build', 'appr-2')
        assert (await answer(world, wire, 'yes'))['outcome'] == 'already_answered' and second.result is None
        await look(world)
        later = opened(world)[-1]
        assert later['body'] == 'Run “rm -rf build”?' and later['id'] != wire['id']
        # The turn ends with the approval unanswered: the notice goes, and a late tap does nothing.
        world.authority.executing.pop(sid)
        await look(world)
        assert world.told[-1]['id'] == later['id'] and world.told[-1]['state'] == 'cleared'
        late = await answer(world, later, 'yes')
        assert late['outcome'] == 'expired' and 'nothing was done' in late['message'] and second.result is None
    run(go(), world.env)


def test_an_approval_in_the_main_chat_notifies_once_even_when_its_row_is_archived(world):
    async def go():
        sid = await create(world.env)
        store = authority_persistence(world.authority)
        store.sessions.bind_home(sid)
        store.sessions.set_archived(sid, True)
        entry = park(world, sid, 'git push origin fix', 'appr-home')
        await look(world)
        wire, = opened(world)
        assert wire['session_id'] == sid and len(world.pushed) == 1
        assert (await answer(world, wire, 'yes'))['outcome'] == 'accepted' and entry.result == 'once'

        other = await create(world.env, 'put-away')
        store.sessions.set_archived(other, True)
        park(world, other, 'rm -rf build', 'appr-put-away')
        await look(world)
        assert len(opened(world)) == 1, 'any other archived chat stays silent'
    run(go(), world.env)


def test_clearing_on_one_device_clears_every_device(world):
    async def go():
        phone = []
        world.authority.events['phone'] = SimpleNamespace(write=phone.append)
        sid = await create(world.env)
        park(world, sid, 'make deploy', 'appr-3')
        await look(world)
        wire, = opened(world)
        assert await rpc(world.env, 'notifications.clear', ids=[wire['id'], 'unknown'], reason='opened') == {'cleared': 1}
        assert await rpc(world.env, 'notifications.clear', ids=[wire['id']], reason='opened') == {'cleared': 0}
        await look(world)
        cleared = [frame['params']['payload']['notification'] for frame in phone
                   if frame['params']['type'] == 'notification.changed'][-1]
        assert (cleared['id'], cleared['state'], cleared['cleared_reason']) == (wire['id'], 'cleared', 'opened')
        assert world.pushed[-1] == {'aps': {'content-available': 1}, 'notification_cleared': [wire['id']]}
        assert len(opened(world)) == 1, 'a cleared notification never opens again'
    run(go(), world.env)


def test_an_answer_the_notification_does_not_offer_is_refused(world):
    async def go():
        sid = await create(world.env)
        park(world, sid, 'x' * 300, 'appr-4')  # too long to show, so not something to approve blind
        await look(world)
        wire, = opened(world)
        assert wire['answers'] == [] and wire['body'].endswith('.')
        response = await world.env['owner'].dispatch({'id': 1, 'method': 'notifications.answer', 'params': {
            'id': wire['id'], 'answer': 'yes', 'request_id': 'r'}})
        assert 'error' in response
        gone = await answer(world, {'id': 'n_unknown'}, 'yes')
        assert (gone['outcome'], gone['notification']) == ('expired', None)
    run(go(), world.env)


@pytest.mark.parametrize('reply, body, offered', [
    ('It is ready. Should I merge PR #9 into beta?', 'Should I merge PR #9 into beta?', True),
    ('Two ways work. Should I use A or B?', 'Should I use A or B?', False),
    ('Should I ' + 'really ' * 40 + 'go?', 'Should I ' + 'really ' * 40 + 'go?', True),
    ('Should I ' + 'really ' * 90 + 'go?', wording._OPEN_CHAT, False),
])
def test_without_a_model_the_closing_question_is_used_whole(monkeypatch, reply, body, offered):
    def down(*args):
        raise RuntimeError('no model')
    monkeypatch.setattr(wording, '_model', down)
    ask = wording.judge('Chat', reply)
    assert ask.body == body and bool(ask.values) is offered
    assert wording.judge('Chat', 'All finished.') is None


def test_a_model_line_that_is_too_long_is_never_cut(monkeypatch):
    long = 'Should I ' + 'really ' * 40 + 'go?'
    monkeypatch.setattr(wording, '_model', lambda *args: json.dumps({'needs_you': True, 'ask': long, 'yes_no': True}))
    assert wording.judge('Chat', 'I am stuck on the key.').body == wording._OPEN_CHAT
    monkeypatch.setattr(wording, '_model', lambda *args: long)
    assert wording.shorten_ask(long) == wording._OPEN_CHAT


def test_an_ask_reaches_him_whole(monkeypatch):
    monkeypatch.setattr(wording, '_model', lambda *args: pytest.fail('an ask that fits is never reworded'))
    ask = ('The installer is built and signed, and every check on the release branch passed late last night. '
           'It replaces the copy on the office Mac, which closes the app for a minute. Should I install it now?')
    assert len(ask) > wording.BODY_MAX
    assert wording.asked(ask) == ask
    assert wording.question({'question': ask}).body == ask
    assert wording.asked('Run ```sudo python __init__.py``` on Noah.') == 'Run sudo python __init__.py on Noah.'


def test_an_ask_at_the_ledger_limit_still_fits_a_notification():
    from gateway import asks
    assert wording.ASK_MAX >= asks.TEXT_MAX
