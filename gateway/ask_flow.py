"""How an ask climbs: thread -> Project Manager -> main agent -> person, and how the answer gets back.

``gateway.asks`` holds the records. Here the agents act on them (``desktop_project`` ``ask``, ``escalate`` and
``settle``), the supervisor hands each one to whoever holds it (:func:`drive`), and the person's answer becomes
the asking chat's next turn (:func:`answer`).

An ask is handed over as an agent message, so its holder reads it in a turn of its own with its tools. A task
on the person's list is looked at again by the thread that wants it: he may do it without replying anywhere.
"""
import asyncio
from functools import partial
import logging
import time

from gateway import agent_stops as stops, asks, work
from gateway.owner_identity import host_owner_subject
from gateway.session_agent_message import (CAPABILITIES, MAX_HOPS, HOURLY_LIMIT, act_on_stop, agents_of, ask_request, calling,
                                           from_tool, hops_of, sent_this_hour, stamp, submission_text)
from gateway.session_authorities import async_owner_scope
from gateway.session_contract import SessionActor, SessionRef, Submission
from gateway.session_persistence import authority_persistence
from gateway.session_project_manager import resolve as resolve_manager
from gateway.session_runtime_workers import tracked_write
from persistence.core.errors import AuthorityRefusal

logger = logging.getLogger(__name__)

CHECK_PRODUCER = 'ask-check'
STATE_PRODUCER = 'ask-state'
#: When a task waiting on the person is checked again, in seconds since it reached him.
CHECKS = (3600, 6 * 3600, 24 * 3600)
_LEVEL = {'thread': 'manager', 'manager': 'main', 'main': 'person'}
_HANDED = (
    '[{name} (@session:{session_id}) needs something before it can go on. It is not from the user.\n'
    'Ask {ask_id} ({kind}): {text}\nWhy it could not settle this: {why}\n{wording}'
    'Settle it without the user if any agent can: decide it, do it, or find the answer, then send it with '
    'desktop_project message to "{session_id}" (kind result, ask {ask_id}). If it is already done, check that and call desktop_project settle '
    'with this ask id and what you found. {up} Do not address the user in this reply; one short line is enough.]')
_UP = {
    'manager': 'Only if it truly needs the user (a choice that is his, or something no agent can do), call '
               'desktop_project escalate with this ask id and text saying what is needed; the main agent decides next.',
    'main': 'You have the final say on whether the user hears about it. Only if it truly needs him, call '
            'desktop_project escalate with this ask id and text: the exact question or task, as a short text '
            'message from you that makes sense with no other context.'}
_CHECK = (
    '[Automatic check. The user was asked to do this and has not replied: {text}\n'
    'He may have done it without saying so. Look, without changing anything. If it is done, call desktop_project '
    'settle with ask id {ask_id} and what you found, then carry on with the work. If not, reply [SILENT].]')


def _refuse(detail):
    raise AuthorityRefusal('invalid_params', detail=detail)


_STATE = (
    '[Automatic check. Your last turn left something open, and nobody has settled it. If it is still open, call '
    'desktop_project ask with the one exact question, or the one task no agent can do. If it is not, carry on, and '
    'call desktop_project settle with ask id {ask_id} and what changed. Do not address the user in this reply.]')


# --- the agents' tool -------------------------------------------------------------------------------

async def _act(authority, session_id, args):
    store = authority_persistence(authority)
    async with async_owner_scope(authority):
        turn, _, _, me, check = await calling(authority, session_id)
        session_id = me.session_id  # a scheduled run asks and settles from the chat of the agent it acts for
        action, text = args['action'], str(args.get('text') or '').strip()
        if action == 'ask':
            level = _LEVEL[me.role]
            if level == 'manager':
                level = await asyncio.to_thread(work.holder, store, session_id)
            create = partial(asks.create, store, session_id=session_id, seq=turn.seq, project_id=me.project_id,
                           kind='task' if args.get('kind') == 'task' else 'question', text=text,
                           why=args.get('why'), choices=args.get('choices'), level=level,
                           replace=not me.schedule)  # a fresh run was never told what its chat has open
            check()
            ask = await tracked_write(authority, create)
            holder = {'manager': 'your Project Manager', 'main': 'the main agent', 'person': 'the user'}[ask['level']]
            return {'success': True, 'ask': ask['id'], 'with': holder,
                    'note': 'Do what does not depend on it, then end your turn. The answer arrives as its own turn. '
                            'Call settle if it gets answered or done any other way.'}
        ask = await asyncio.to_thread(asks.get, store, str(args.get('ask') or ''))
        manages = ask and (me.role == 'main' or (me.role == 'manager' and ask['project_id'] == me.project_id))
        if ask is None or not (manages or ask['session_id'] == session_id):
            _refuse('No such ask here.')
        if ask['state'] != 'open':
            return {'success': True, 'ask': ask['id'], 'note': 'That ask is already settled.'}
        if not text:
            _refuse('Say in text what is needed.' if action == 'escalate' else 'Say in text what you found.')
        check()
        if action == 'settle':
            await tracked_write(authority, partial(asks.clear, store, ask_id=ask['id'], reason=text[:asks.TEXT_MAX]))
            return {'success': True, 'ask': ask['id'],
                    'note': '' if ask['session_id'] == session_id else 'Message the thread if it should go on.'}
        if not manages or ask['session_id'] == session_id:
            _refuse('Only its Project Manager or the main agent hands an ask up.')
        if me.role == 'main' and ask['kind'] == 'question' and '?' not in text:
            _refuse('Word it as the question he should answer.')
        level = _LEVEL[me.role]
        await tracked_write(authority, partial(asks.climb, store, ask['id'], level, text))
        return {'success': True, 'ask': ask['id'], 'with': 'the user' if level == 'person' else 'the main agent'}


def act(authority, session_id, args):
    """``desktop_project`` ``ask`` / ``escalate`` / ``settle``, and ``stopped`` / ``release``, from the tool's thread."""
    if args['action'] in ('stopped', 'release') or (
            args['action'] == 'settle' and str(args.get('ask') or '').startswith(stops.PREFIX)):
        return from_tool(authority, act_on_stop(authority, session_id, args))
    return from_tool(authority, _act(authority, session_id, args))


# --- the supervisor's step --------------------------------------------------------------------------

async def _hand(authority, store, actor, agents, asker, ask):
    """Give *ask* to its holder, once per level. Returns False when there is nobody to hold it."""
    handed = authority.__dict__.setdefault('_asks_handed', set())
    key = (ask['id'], ask['level'])
    if key in handed:
        return True
    latest = await asyncio.to_thread(store.admissions.latest_admission, session_id=ask['session_id'],
                                     payload_marker='text')
    hops = (await asyncio.to_thread(hops_of, store, ask['session_id'], latest) if latest else 0) + 1
    if ask['level'] == 'manager':
        if hops > MAX_HOPS or not ask['project_id']:
            return False  # the two of them are going in circles
        target = (await resolve_manager(authority, actor, ask['project_id']))['session_id']
    else:
        target = next((agent.session_id for agent in agents if agent.role == 'main'), None)
        if target is None:
            return False
    request_id = ask_request(ask)
    if await asyncio.to_thread(store.admissions.find, principal_id=actor.subject, session_id=target,
                               request_id=request_id) is None:
        sent = sent_this_hour(authority, f'ask:{ask["session_id"]}')  # its messages never use up its asks
        if len(sent) >= HOURLY_LIMIT:
            return True  # not now; an ask nobody could take climbs after ``asks.HOLD``
        sent.append(time.monotonic())
        # The main agent can always send one answer back.
        sender = {'agent_name': asker.name or 'A thread', 'session_id': ask['session_id'],
                  'hops': min(hops, MAX_HOPS - 1)}
        stamped = stamp(sender, ask['text'], 'an agent')
        stamped['cli_turn_v1']['api_text'] = _HANDED.format(
            name=sender['agent_name'], session_id=ask['session_id'], ask_id=ask['id'], kind=ask['kind'],
            text=ask['text'], why=ask['why'], up=_UP[ask['level']],
            wording=f'Its Project Manager adds: {ask["message"]}\n' if ask['message'] else '')
        await authority.submit(
            actor, Submission(request_id, SessionRef(authority.profile_id, target),
                              {'text': submission_text(sender, ask['text'])}, 'queue'), _agent_message=stamped)
    handed.add(key)
    return True


async def _check_again(authority, ask, wake, now):
    due = sum(now - ask['level_at'] >= after for after in CHECKS)
    checked = authority.__dict__.setdefault('_asks_checked', {})
    if ask['kind'] == 'task' and due > checked.get(ask['id'], 0) and ask['session_id'] not in authority.executing:
        if await wake(authority, ask['session_id'], _CHECK.format(text=ask['text'], ask_id=ask['id']), {},
                      f'{ask["id"]}:{due}', CHECK_PRODUCER):
            checked[ask['id']] = due


async def _state_it(authority, ask, wake):
    """Nobody could say what the thread needs, so the thread is asked, once. The person never gets it unsaid."""
    stated = authority.__dict__.setdefault('_asks_stated', set())
    if ask['id'] not in stated and ask['session_id'] not in authority.executing:
        if await wake(authority, ask['session_id'], _STATE.format(ask_id=ask['id']), {}, ask['id'], STATE_PRODUCER):
            stated.add(ask['id'])


async def drive(authority, wake, now=None):
    """One pass: hand each open ask to its holder, climb what nobody took, drop what nobody wants any more."""
    store = authority_persistence(authority)
    held = await asyncio.to_thread(asks.listed, store)
    authority.__dict__['_asks_seen'] = tuple((ask['id'], ask['level'], ask['message']) for ask in held)
    if not held:
        return
    now = time.time() if now is None else now
    actor = SessionActor(host_owner_subject(), authority.profile_id, CAPABILITIES, 'ask')
    agents = await asyncio.to_thread(agents_of, authority, actor)
    asker_of = {agent.session_id: agent for agent in agents if agent.session_id}
    overdue = {ask['id'] for ask in asks.overdue(store, now)}
    for ask in held:
        try:
            asker = asker_of.get(ask['session_id'])
            if asker is None:
                await tracked_write(authority, partial(asks.clear, store, ask_id=ask['id'],
                                                       reason='its thread left the board'))
            elif ask['level'] == 'person':
                await _check_again(authority, ask, wake, now)
            elif ask['level'] == 'main' and ask['id'] in overdue and not (ask['message'] or ask['worded']):
                await _state_it(authority, ask, wake)
            elif ask['id'] in overdue or (not await _hand(authority, store, actor, agents, asker, ask)
                                          and asks.climbs(ask)):
                await tracked_write(authority, partial(asks.climb, store, ask['id'], asks.above(ask['level']), now=now))
        except AuthorityRefusal:
            logger.warning('Ask %s could not be handed on', ask['id'], exc_info=True)


# --- the person's answer ----------------------------------------------------------------------------

async def answer(authority, actor, ask_id, *, choice='', text=''):
    """``(outcome, ask)``. The answer is the asking chat's next turn, in the person's own name."""
    from gateway.session_local_recovery import restore_local_session
    store = authority_persistence(authority)
    async with authority.__dict__.setdefault('_asks_answering', asyncio.Lock()):
        ask = await asyncio.to_thread(asks.get, store, ask_id)
        if ask is None or ask['state'] != 'open':
            return ('already_answered' if ask and ask['state'] == 'answered' else 'expired'), ask
        said = asks.words(ask, choice, text)
        ref = SessionRef(authority.profile_id, ask['session_id'])
        authority.authorize(actor, ref, 'session:submit')
        if ask['session_id'] not in authority.sessions:
            restore_local_session(authority, ask['session_id'])
        # Sent before it is settled: a crash between the two leaves the ask to the input it just got, and
        # the id is the ask's, so sending again finds the same admission.
        await authority.submit(actor, Submission('ask:' + ask_id, ref, {
            'text': f'{said}\n\n(Answering: “{ask["message"] or ask["text"]}”)'}, 'queue'), resumes_hold=True)
        await tracked_write(authority, partial(asks.answer, store, ask_id, choice=choice, text=text))
        return 'accepted', await asyncio.to_thread(asks.get, store, ask_id)
