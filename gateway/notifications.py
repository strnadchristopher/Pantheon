"""The one gate for what notifies the person (``notifications`` in ``gateway.ready`` ``features``).

The wire is ``docs/notifications-contract.md``: two kinds (``Needs You: {name}``, ``Done: {name}``), one
event (``notification.changed``), and ``notifications.list`` / ``.answer`` / ``.clear``. Clients show what
this module sends and nothing else, so a finished turn, a message or a worker's report is silent by default.

What opens one:

- a prompt parked on a running turn (approval, clarify, password): the ask is the prompt itself;
- a finished turn that leaves something only the person can decide: a short model call reads that turn's
  last reply only (``notification_wording.judge``) and writes the ask;
- everything that serves one ask is finished (``project_requests``), once, in the main agent's words; an Oracle
  dispatch that reached Done;
- a routine that needs the person (``routine_attention.look`` calls :func:`open_routine`).

Every event has a stable key; a key is spent once, in ``state_meta`` (``notifications.v1``), so neither a
restart nor a second look tells it again. A record keeps the exact question it is about, and an answer
goes to that question or nowhere.
"""
from __future__ import annotations

import asyncio
from collections import OrderedDict
from functools import partial
import hashlib
import json
import logging
import time

from gateway import asks, notification_wording as wording, phone_push, project_requests, work
from gateway.agent_identity import agent_name
from gateway.session_persistence import authority_persistence
from hermes_cli import project_pull_request
from persistence.core.errors import AuthorityRefusal
from tui_gateway.transport import send_to_all

logger = logging.getLogger(__name__)

KEY = 'notifications.v1'
EVERY = 1.0
KEEP = {'done': 24 * 3600, 'needs_you': 7 * 24 * 3600}
#: How long a spent key and a cleared record are remembered.
_REMEMBER = 30 * 24 * 3600
_CLEARED_MAX = 300
#: How long a turn that stopped executing may take to store its result.
_SETTLE = 60
#: How long a finished request waits for the main agent's words before it is told plainly.
_WORDS = 600
_YES_NO = [{'id': 'yes', 'label': 'Yes'}, {'id': 'no', 'label': 'No'}]
_NOT_WAITING = 'That question is no longer waiting, so nothing was done.'
_ANSWERED = 'That was already answered, so nothing was done.'

# Prompt ids a person answered, so a prompt that closes reads as answered rather than timed out.
_answered: OrderedDict[str, None] = OrderedDict()


def note_answered(prompt_id):
    """A person's answer settled *prompt_id* (called by the paths that accept one)."""
    _answered[prompt_id] = None
    while len(_answered) > 512:
        _answered.popitem(last=False)


# --- state ------------------------------------------------------------------------------------------

class _Gate:
    """One profile's notifications: the stored state, and what this process has seen running."""

    def __init__(self, authority):
        self.lock = asyncio.Lock()
        self.judging = {}
        self.looked = {}
        self.tasks = set()
        self.last_push = None
        try:
            held = json.loads(authority_persistence(authority).state_meta.get(KEY) or '{}')
        except ValueError:
            held = {}
        # Whatever happened before the gate first ran is history, not news.
        self.unsaved = 'since' not in held
        self.since = held.get('since') or time.time()
        # Oracle assignments whose turn completed but that still wait on him: ``{session id: title}``.
        self.assigned = held.get('assigned') or {}
        # A restart may have come between such a turn and its Done: read those chats again.
        for sid in self.assigned:
            turn_ended(authority, sid)
        # Finished requests the main agent is being told about: ``{key: facts}``, so a restart finishes the job.
        self.telling = held.get('telling') or {}
        self.seen = held.get('seen') or {}
        self.records = {record['wire']['id']: record for record in held.get('records') or []}

    def dump(self):
        horizon = time.time() - _REMEMBER
        self.seen = {key: at for key, at in self.seen.items() if at > horizon}
        cleared = [key for key, record in self.records.items() if record['wire']['state'] == 'cleared']
        for key in cleared[:-_CLEARED_MAX]:
            del self.records[key]
        return json.dumps({'since': self.since, 'seen': self.seen, 'assigned': self.assigned,
                           'telling': self.telling,
                           'records': list(self.records.values())},
                          separators=(',', ':'))

    def open(self):
        return [record for record in self.records.values() if record['wire']['state'] == 'open']


def _identity(key):
    return 'n_' + hashlib.sha256(key.encode()).hexdigest()[:16]


def gate(authority):
    held = authority.__dict__.get('_notifications')
    if held is None:
        held = authority.__dict__['_notifications'] = _Gate(authority)
    return held


async def _save(authority, held):
    from gateway.session_runtime_workers import tracked_write
    await tracked_write(authority, partial(authority_persistence(authority).state_meta.set, KEY, held.dump()))


# --- delivery ---------------------------------------------------------------------------------------

def _broadcast(authority, wire):
    frame = {"jsonrpc": "2.0", "method": "event", "params": {
        "type": "notification.changed", "session_id": "", "payload": {"notification": dict(wire)}}}
    send_to_all(list(getattr(authority, 'events', {}).values()), frame, logger)


def _phones(authority, held, send):
    """Run *send* after the pushes before it, so a clear never overtakes its alert. The task's result is
    how many phones Apple accepted it for."""
    previous = held.last_push

    async def run():
        if previous is not None and not previous.done():
            await asyncio.wait({previous})
        try:
            return await asyncio.to_thread(send)
        except Exception:  # health: allow BLE001 -- open clients already have the event
            logger.warning('notification push failed', exc_info=True)
            return 0

    held.last_push = asyncio.get_running_loop().create_task(run(), name='notification-push')
    return held.last_push


def _clear(authority, held, records, reason):
    """Clear open *records* on every device. The caller holds the lock and saves."""
    cleared = [record for record in records if record['wire']['state'] == 'open']
    for record in cleared:
        record['wire'].update(state='cleared', cleared_reason=reason)
        record['cleared_at'] = time.time()
        _broadcast(authority, record['wire'])
    if cleared:
        _phones(authority, held, partial(phone_push.send_cleared, authority.profile_id,
                                         [record['wire']['id'] for record in cleared]))
    return len(cleared)


def _place(authority, session_id):
    """``(project name, agent name)`` of the chat a notification is about."""
    from gateway.session_assist import session_project
    if not session_id:
        return None, None
    try:
        project = session_project(authority, session_id)
        return project and project['name'], agent_name(authority, session_id)
    except Exception:  # health: allow BLE001 -- a notification never fails over its labels
        logger.debug('notification labels read failed for %s', session_id, exc_info=True)
        return None, None


async def open_notification(authority, key, kind, name, body, *, session_id=None, routine_id=None, target=None,
                            answers=False, phones=True):
    """Tell the person once about *key*. Returns the phone push task, or None when *key* was already told."""
    held = gate(authority)
    async with held.lock:
        if key in held.seen:
            return None
        identity = _identity(key)
        held.seen[key] = time.time()
        name = wording.session_name(name)
        project, agent = await asyncio.to_thread(_place, authority, session_id)
        wire = {'id': identity, 'kind': kind, 'session_id': session_id, 'routine_id': routine_id,
                'session_name': name, 'project_name': project, 'agent_name': agent,
                'title': f"{'Ready for Review' if kind == 'done' else 'Needs You'}: {name}", 'body': body,
                'answers': [dict(choice) for choice in _YES_NO] if answers else [], 'created_at': time.time(),
                'state': 'open', 'cleared_reason': None}
        subject = ('session_id', session_id) if session_id else ('routine_id', routine_id)
        _clear(authority, held, [record for record in held.open() if record['wire'][subject[0]] == subject[1]],
               'superseded')
        held.records[identity] = {'key': key, 'wire': wire, 'target': target}
        # Stored before anyone is told: a crash here loses one notice, never repeats it.
        await _save(authority, held)
        _broadcast(authority, wire)
        if not phones:
            return None
        return _phones(authority, held, partial(phone_push.send_notification, authority.profile_id, dict(wire)))


# --- prompts on a running turn ----------------------------------------------------------------------

def _facing(store, sid):
    """``(row, routine)`` when *sid* is a chat the person has, or a routine's run; else None: an internal
    or hidden session (a worker, a subagent) never notifies. The main chat always faces them: an archived
    flag on its row hides it from the chat list, not from the person using it."""
    from gateway.session_home import is_home
    from gateway.session_project_manager import managers
    from persistence.conversation.sessions import INTERNAL_LISTING_SOURCES
    row = store.sessions.get(sid)
    if row is None:
        return None
    if is_home(store, sid):
        return row, False
    if row.archived:
        return None
    if row.source == 'cron':
        return row, True
    if row.source in INTERNAL_LISTING_SOURCES or (row.hidden and sid not in managers(store)):
        return None
    return row, False


def _name(store, sid, row):
    from gateway.session_home import is_home
    from gateway.agent_identity import main_agent_name
    return main_agent_name(store) if is_home(store, sid) else row.title or 'Untitled chat'


def _prompts(authority):
    """``{key: facts}`` for each running turn that is parked on the person."""
    from gateway.session_prompt_hooks import PERSON_METHODS
    from gateway.session_server_requests import open_requests
    store, found = authority_persistence(authority), {}
    for sid, generation in list(authority.executing.items()):
        live = authority.sessions.get(sid)
        if live is None:
            continue
        try:
            if prompt := live.controls.first_waiting(generation):
                key = 'prompt:' + prompt['prompt_id']
                target = {'type': 'prompt', 'prompt_id': prompt['prompt_id'], 'generation': generation,
                          'kind': prompt['kind']}
                ask = wording.approval(prompt) if prompt['kind'] == 'approval' else wording.question(prompt)
            else:
                request = next((item for item in open_requests(live.event_stream, sid)
                                if item['method'] in PERSON_METHODS), None)
                if request is None:
                    continue
                key = 'prompt:' + request['id']
                questions = request['params'].get('questions') or []
                target = {'type': 'request', 'prompt_id': request['id'],
                          'question_id': questions[0].get('qid') if len(questions) == 1 else None}
                ask = wording.viewer_request(request['method'], questions)
            found[key] = {'session_id': sid, 'target': target, 'ask': ask}
        except Exception:  # health: allow BLE001 -- one odd session never hides the rest
            logger.debug('notification prompt read failed for %s', sid, exc_info=True)
    return {key: facts for key, facts in found.items() if _facing(store, facts['session_id'])}


async def _open_prompt(authority, key, facts):
    from gateway.routine_attention import _job_id
    store, sid, ask, target = authority_persistence(authority), facts['session_id'], facts['ask'], facts['target']
    row, routine = await asyncio.to_thread(_facing, store, sid) or (None, False)
    if row is None:
        return
    body = ask.body or await asyncio.to_thread(wording.shorten_ask, ask.full)
    await open_notification(
        authority, key, 'needs_you', await asyncio.to_thread(_name, store, sid, row), body, session_id=sid,
        routine_id=await asyncio.to_thread(_job_id, authority, sid) if routine else None,
        target={**target, 'values': ask.values}, answers=bool(ask.values))


# --- finished turns ---------------------------------------------------------------------------------

def turn_ended(authority, sid):
    """*sid*'s turn is ending. Its result is stored a moment later, so the watcher reads it then."""
    authority.__dict__.setdefault('_notification_ended', {})[sid] = time.time()


def _standing(authority, sid):
    """``(latest, reported)``: the chat's newest turn, and the one whose words still stand (a background
    wake that said nothing leaves the turn before it standing). ``(None, None)`` for an empty chat."""
    from gateway.project_board_sessions import reported_turn
    store = authority_persistence(authority)
    latest = store.admissions.latest_admission(session_id=sid, payload_marker='text')
    return (latest, reported_turn(store, sid, latest)) if latest else (None, None)


def _settling(authority, sid):
    latest, _ = _standing(authority, sid)
    return latest is not None and latest.status in {'queued', 'started'}


def _finished_turn(authority, sid):
    """``(latest, reported, reply, name)`` of a chat that has come to rest on a completed turn, else None."""
    from gateway.project_board_sessions import _machinery, _settled
    from gateway.session_home import is_home
    from gateway.session_pending_work import will_wake
    from gateway.session_project_manager import managers
    store = authority_persistence(authority)
    facing = _facing(store, sid)
    if facing is None or facing[1] or sid in authority.executing or will_wake(authority, sid):
        return None
    latest, reported = _standing(authority, sid)
    if latest is None or latest.status != 'terminal' or reported.outcome != 'completed':
        return None
    # Oracle's and a Project Manager's own updates repeat what a thread already asked.
    if _machinery(reported) and (is_home(store, sid) or sid in managers(store)):
        return None
    result = _settled(store, reported)
    reply = (result.get('final_response') or '').strip()
    return None if result.get('failed') or not reply else (latest, reported, reply, _name(store, sid, facing[0]))


async def _turn_settled(authority, sid, assigned=False):
    """Read a chat that came to rest: what it needs from the person or, for an assignment, that it is done."""
    turn = await asyncio.to_thread(_finished_turn, authority, sid)
    if turn is None:
        return
    held = gate(authority)
    if any(card['session_id'] == sid for card in _cards(authority)):
        # A board thread asks through its Project Manager (``_look_at_asks``), and its board says when it is done.
        async with held.lock:
            if held.assigned.pop(sid, None) is not None:
                await _save(authority, held)
        return
    title = held.assigned.get(sid)
    if not (assigned or title or '?' in turn[2]):
        return
    key = f'turn:{turn[1].admission_id}'
    task = held.judging.get(key)
    if task is None:
        task = held.judging[key] = asyncio.ensure_future(_judge(authority, sid, key, turn))
        task.add_done_callback(lambda _: held.judging.pop(key, None))
    asked = await asyncio.shield(task)
    if title and not asked and held.assigned.get(sid) == title:
        await _open_done(authority, await asyncio.to_thread(_assignment, authority, sid), title, turn[2], sid)
        async with held.lock:
            held.assigned.pop(sid, None)
            await _save(authority, held)


async def _look_at_asks(authority, held):
    """Tell him about each ask that reached him, in the main agent's words."""
    store = authority_persistence(authority)
    for ask in await asyncio.to_thread(asks.listed, store, 'person'):
        key, sid = 'ask:' + ask['id'], ask['session_id']
        row = None if key in held.seen else await asyncio.to_thread(store.sessions.get, sid)
        if row is None:
            continue
        text = ask['message'] or ask['text']
        body = await asyncio.to_thread(wording.asked, text)
        yes_no = [choice['id'] for choice in ask['choices']] == ['yes', 'no']
        await open_notification(
            authority, key, 'needs_you', await asyncio.to_thread(_name, store, sid, row), body, session_id=sid,
            answers=yes_no, target={'type': 'ask', 'ask_id': ask['id'],
                                    'values': {'yes': 'Yes', 'no': 'No'} if yes_no else None})


async def _judge(authority, sid, key, turn):
    """Whether the finished *turn* leaves the person an ask; the first look tells him."""
    held, (latest, reported, reply, name) = gate(authority), turn
    if key in held.seen:
        return _identity(key) in held.records
    ask = await asyncio.to_thread(wording.judge, name, reply)
    if ask is None:
        async with held.lock:
            held.seen[key] = time.time()
            await _save(authority, held)
        return False
    now, _ = await asyncio.to_thread(_standing, authority, sid)
    if now.admission_id == latest.admission_id:  # else he wrote back while this was being read
        await open_notification(authority, key, 'needs_you', name, ask.body, session_id=sid, answers=bool(ask.values),
                                target={'type': 'turn', 'admission_id': reported.admission_id, 'values': ask.values})
    return True


# --- finished assignments ---------------------------------------------------------------------------

def _vouched(row):
    """Whether more than its last turn says the card's work is finished: a declaration, or a merged pull request."""
    return bool(row['completed_by'] or _merged(json.loads(row['pr'] or 'null')))


def _merged(pr):
    return bool(pr) and project_pull_request.stored_state(pr) == 'MERGED'


def cards_seen(authority, project, cards, rows):
    """The board observer's current cards of one project (``rows``: their stored rows)."""
    saved = {row['id']: row for row in rows}
    authority.__dict__.setdefault('_notification_cards', {})[project.id] = [
        dict(card, by_user=saved[card['id']]['completed_by'] == 'user', finished=_vouched(saved[card['id']]),
             project_name=project.name, said=(work.stored(saved[card['id']]['result']) or {}).get('summary'),
             request=project_requests.key(saved[card['id']])) for card in cards]


def _cards(authority):
    return [card for cards in list(authority.__dict__.get('_notification_cards', {}).values()) for card in cards]


def assignment_settled(authority, sid, title):
    """An Oracle assignment's turn completed. It is Done once the chat rests without asking for anything."""
    held = gate(authority)
    held.assigned[sid] = title
    held.unsaved = True
    turn_ended(authority, sid)


def _assignment(authority, sid):
    """The key of the work *sid* finished: the last turn a person or a manager started, so a later
    background wake, and a chat that is both an Oracle assignment and a board card, stay one Done."""
    from gateway.project_board_sessions import reported_turn
    latest, _ = _standing(authority, sid)
    asked = reported_turn(authority_persistence(authority), sid, latest, asked=True) if latest else None
    return f'done:{sid}:{asked.admission_id if asked else None}'


async def _open_done(authority, key, title, reply, sid):
    held = gate(authority)
    if key in held.seen or key in held.judging:
        return
    held.judging[key] = None
    try:
        body = await asyncio.to_thread(wording.done, title, reply)
        await open_notification(authority, key, 'done', title, body, session_id=sid)
    finally:
        held.judging.pop(key, None)


def _card_result(authority, card):
    from gateway.project_board_sessions import _settled
    sid, detail = card['session_id'], card.get('said') or card.get('detail') or ''
    if not sid:
        return f"done:{card['id']}:{card.get('moved_at')}", detail
    _, reported = _standing(authority, sid)
    reply = _settled(authority_persistence(authority), reported).get('final_response') if reported else None
    return _assignment(authority, sid), card.get('said') or reply or detail


def _stopped(authority, card):
    """Whether a Done card only came to rest: its last turn was stopped or broke, and nothing else finished it."""
    if card['finished'] or not card['session_id']:
        return False
    _, reported = _standing(authority, card['session_id'])
    return reported is not None and reported.status == 'terminal' and reported.outcome != 'completed'


# --- finished requests ------------------------------------------------------------------------------

def _finished_requests(authority, held):
    """``({key: facts}, turns)``: the requests that newly came to rest with every thread done, and the turns
    of those the person finished himself."""
    from gateway.session_project_manager import managers
    by_project = {pid: sid for sid, pid in managers(authority_persistence(authority)).items()}
    told = set(held.seen).union(*(facts['turns'] for facts in held.telling.values()))
    found, his = {}, []
    for pid, cards in list(authority.__dict__.get('_notification_cards', {}).items()):
        manager = by_project.get(pid)
        if manager in authority.executing:
            continue  # it may still be starting threads for this request
        for group in project_requests.finished(cards):
            last = max(group, key=lambda card: card.get('moved_at') or card.get('created_at') or 0)
            moved = last.get('moved_at') or last.get('created_at') or 0
            if moved < max(int(held.since), time.time() - KEEP['done']):
                continue
            looked = tuple((card['id'], card.get('moved_at'), card.get('revision')) for card in group)
            if held.looked.get(group[0]['request']) == looked:
                continue
            held.looked[group[0]['request']] = looked
            recent = [card for card in group if (card.get('moved_at') or card.get('created_at') or 0)
                      >= max(int(held.since), time.time() - KEEP['done'])]  # a goal outlives one request
            results = [(card, *_card_result(authority, card)) for card in recent if not _stopped(authority, card)]
            if last['by_user']:
                his += [turn for _, turn, _ in results]
                continue
            # News is a turn he has not heard about. A card that leaves the group (dismissed, or sent
            # follow-up work) makes the rest look like a new request, and they are not.
            results = [result for result in results if result[1] not in told]
            if not results:
                continue
            turns = sorted(turn for _, turn, _ in results)
            key = turns[0] if len(turns) == 1 else 'request:' + hashlib.sha256(json.dumps(turns).encode()).hexdigest()
            one = group[0] if len(group) == 1 else None
            found[key] = {
                'project': last['project_name'],
                'name': last.get('goal') or (one['title'] if one else last['project_name']) or 'Task',
                'session_id': one['session_id'] if one else manager or last['session_id'],
                'turns': turns,
                'results': [{'title': card['title'], 'result': wording.tail(reply, 6000 // len(results)),
                             **({'pull_request': 'merged'} if _merged(card['pr']) else {})}
                            for card, _, reply in results]}
    return found, his


async def _look_at_requests(authority, held):
    found, his = await asyncio.to_thread(_finished_requests, authority, held)
    if found or his:
        async with held.lock:
            held.telling.update(found)
            held.seen.update(dict.fromkeys(his, time.time()))
            await _save(authority, held)
    for key, facts in list(held.telling.items()):
        if key not in held.judging:
            held.judging[key] = None
            _spawn(authority, _tell_request(authority, key, facts))


async def _tell_request(authority, key, facts):
    """The person hears once about every request that is done, in the main agent's words."""
    held = gate(authority)
    try:
        said = await _main_agent_words(authority, key, facts)
        if not said:  # no main agent, or it said nothing: a finished request is never dropped
            # A thread's last words may predate its merge ("ready to merge"), so a merge speaks for itself.
            results = [dict(item, result='Merged.') if item.get('pull_request') else item for item in facts['results']]
            said = results[0]['result'] if len(results) == 1 and not results[0].get('pull_request') else '\n'.join(
                f"{item['title']}: {item['result']}" for item in results)
        await open_notification(authority, key, 'done', facts['name'],
                                await asyncio.to_thread(wording.done, facts['name'], said),
                                session_id=facts['session_id'])
        async with held.lock:
            held.seen.update(dict.fromkeys([key, *facts['turns']], time.time()))
            held.telling.pop(key, None)
            await _save(authority, held)
    finally:
        held.judging.pop(key, None)


async def _main_agent_words(authority, key, facts):
    """The main agent's reply to the finished request; '' when it chose silence, None when it has none."""
    from gateway.agent_identity import main_agent_name
    from gateway.project_board_sessions import _settled
    from gateway.response_filters import is_intentional_silence_response
    from gateway.session_home import admit_completion, completion_admission
    from persistence.authority.vocabulary import HOME_SESSION_KEY
    store, deadline = authority_persistence(authority), time.monotonic() + _WORDS
    if not await asyncio.to_thread(store.state_meta.get, HOME_SESSION_KEY):
        return None
    text = wording.request_prompt(await asyncio.to_thread(main_agent_name, store), facts)
    admitted = False
    while time.monotonic() < deadline and not getattr(authority, 'retiring', False):
        try:
            admitted = admitted or await admit_completion(authority, key, text)
            row = await completion_admission(authority, key) if admitted else None
        except AuthorityRefusal:
            logger.warning('a finished request could not reach the main agent', exc_info=True)
            return None
        if row is not None and row.status not in {'queued', 'started'}:
            result = await asyncio.to_thread(_settled, store, row)
            reply = (result.get('final_response') or '').strip()
            if row.outcome != 'completed' or result.get('failed') or not reply:
                return None
            return '' if is_intentional_silence_response(reply) else reply
        await asyncio.sleep(EVERY)
    if getattr(authority, 'retiring', False):
        raise asyncio.CancelledError  # still in ``telling``: the next owner finishes it
    return None


# --- routines ---------------------------------------------------------------------------------------

async def open_routine(authority, told, row, subject, body, *, phones=True):
    """A routine that needs the person (*told* is ``routine_attention``'s key for this need). Returns how
    many phones it reached. A run waiting on a prompt is told by the prompt itself."""
    need = row['needs_you']
    if need['kind'] in {'approval', 'question'}:
        return await asyncio.to_thread(phone_push.registered, authority.profile_id)
    text = wording.whole(body, wording.ASK_MAX) or wording.whole(subject) or 'It needs your help. Open the routine to see why.'
    # ``routine_attention`` remembers what it told; the same need coming back later is a new notification.
    push = await open_notification(authority, f'routine:{told}:{time.time()}', 'needs_you', row['name'], text,
                                   session_id=need.get('session_id'), routine_id=row['id'], phones=phones,
                                   target={'type': 'routine', 'told': told, 'values': None})
    return await push if push is not None else 0


async def settle_routines(authority, needing):
    """Clear the routine notices whose need is gone."""
    held = gate(authority)
    async with held.lock:
        stale = [record for record in held.open()
                 if (record['target'] or {}).get('type') == 'routine' and record['target']['told'] not in needing]
        if _clear(authority, held, stale, 'resolved'):
            await _save(authority, held)


# --- the watcher ------------------------------------------------------------------------------------

def _over(authority, record, prompts, cards):
    """Why an open record has nothing left to say, or None."""
    wire, target, sid = record['wire'], record['target'] or {}, record['wire']['session_id']
    if time.time() - wire['created_at'] > KEEP[wire['kind']]:
        return 'expired'
    if target.get('type') in {'prompt', 'request'} and record['key'] not in prompts:
        return _why_closed(authority, sid, target)
    if target.get('type') == 'ask':
        ask = asks.get(authority_persistence(authority), target['ask_id'])
        return None if ask and ask['state'] == 'open' else (
            'answered' if ask and ask['state'] == 'answered' else 'resolved')
    if target.get('type') == 'turn':
        latest, reported = _standing(authority, sid)
        if latest is None or reported.admission_id != target['admission_id']:
            from gateway.project_board_sessions import _machinery
            return 'resolved' if latest is None or _machinery(latest) else 'answered'
        if any(card['session_id'] == sid and card['status'] == 'done' for card in cards):
            return 'resolved'
    return None


def _why_closed(authority, sid, target):
    from gateway.session_waiting import missed
    if target['prompt_id'] in _answered:
        return 'answered'
    lapsed = missed(authority, sid)
    return 'expired' if lapsed and lapsed['prompt_id'] == target['prompt_id'] else 'resolved'


async def look(authority):
    """One pass: open what newly needs the person, clear what no longer does."""
    held = gate(authority)
    if held.unsaved:
        async with held.lock:
            held.unsaved = False
            await _save(authority, held)
    ended = authority.__dict__.setdefault('_notification_ended', {})
    prompts = await asyncio.to_thread(_prompts, authority)
    async with held.lock:
        cards = _cards(authority)
        reasons = await asyncio.to_thread(
            lambda: [(record, _over(authority, record, prompts, cards)) for record in held.open()])
        if sum(_clear(authority, held, [record], reason) for record, reason in reasons if reason):
            await _save(authority, held)
    for key, facts in prompts.items():
        if key not in held.seen:
            await _open_prompt(authority, key, facts)
    assigned = {card['session_id'] for card in cards}
    for sid, at in list(ended.items()):
        if sid in authority.executing or (time.time() - at < _SETTLE and await asyncio.to_thread(
                _settling, authority, sid)):
            continue
        if ended.get(sid) == at:
            del ended[sid]
        _spawn(authority, _turn_settled(authority, sid, sid in assigned))
    await _look_at_asks(authority, held)
    await _look_at_requests(authority, held)


def _spawn(authority, work):
    """Wording may wait on a model; the watcher does not."""
    from gateway.session_authorities import async_owner_scope

    async def run():
        try:
            async with async_owner_scope(authority):
                await work
        except Exception:  # health: allow BLE001 -- one notice never stops the rest
            logger.warning('notification failed', exc_info=True)

    held = gate(authority)
    task = asyncio.get_running_loop().create_task(run(), name='notification')
    held.tasks.add(task)
    task.add_done_callback(held.tasks.discard)


async def _watch(authority):
    from gateway.session_authorities import async_owner_scope
    while not (getattr(authority, 'retiring', False) or getattr(authority, 'retired', False)):
        try:
            async with async_owner_scope(authority):
                await look(authority)
        except Exception:  # health: allow BLE001 -- the watcher outlives one bad read
            logger.warning('notification look failed', exc_info=True)
        await asyncio.sleep(EVERY)


def ensure_watcher(authority):
    """Start the watcher once per serving authority (never in a test double without a running runner)."""
    if not getattr(getattr(authority, 'runner', None), '_running', False):
        return
    task = authority.__dict__.get('_notifications_task')
    if task is None or task.done():
        authority._notifications_task = asyncio.get_running_loop().create_task(_watch(authority), name='notifications')


# --- the wire ---------------------------------------------------------------------------------------

def _parse(model, params):
    from pydantic import ValidationError
    try:
        return model.model_validate(params)
    except ValidationError as exc:
        where = exc.errors()[0]['loc']
        raise AuthorityRefusal('invalid_params', field=str(where[0]) if where else None) from exc


def _authorize(connection):
    from gateway.session_home_attention import _authorize as owner
    return owner(connection)


def _sendable(wire):
    """Whether the contract takes *wire*: one it refuses would fail the whole list for every client."""
    from pydantic import ValidationError
    from tui_gateway.contracts.notifications import Notification
    try:
        Notification.model_validate(wire)
    except ValidationError as exc:
        logger.warning('notification %s left out: %s', wire.get('id'), exc.errors(include_input=False)[:3])
        return False
    return True


async def list_rpc(connection, ref, params):
    from tui_gateway.contracts.notifications import NotificationListParams
    _parse(NotificationListParams, params)
    authority, _ = _authorize(connection)
    ensure_watcher(authority)
    wires = [record['wire'] for record in gate(authority).open() if _sendable(record['wire'])]
    return {'notifications': sorted((dict(wire) for wire in wires), key=lambda wire: -wire['created_at'])}


async def clear_rpc(connection, ref, params):
    from tui_gateway.contracts.notifications import NotificationClearParams
    request = _parse(NotificationClearParams, params)
    authority, _ = _authorize(connection)
    held = gate(authority)
    async with held.lock:
        records = [held.records[identity] for identity in dict.fromkeys(request.ids) if identity in held.records]
        cleared = _clear(authority, held, records, str(request.reason))
        if cleared:
            await _save(authority, held)
    return {'cleared': cleared}


async def _answer_prompt(authority, actor, record, value):
    """True when *value* reached the exact prompt the record is about."""
    from gateway.session_contract import SessionRef
    from gateway.session_home_attention import answer
    from gateway.session_server_requests import lock_answer, owned_by
    target, sid = record['target'], record['wire']['session_id']
    if target['type'] == 'request':
        authority.authorize(actor, SessionRef(authority.profile_id, sid), 'session:respond')
        return lock_answer(target['prompt_id'], target['question_id'], value,
                           session_ok=lambda session_id, events: owned_by(authority, session_id, events)) is not None
    field = 'choice' if target['kind'] == 'approval' else 'answer'
    try:
        result = await answer(authority, actor, sid, target['generation'], target['prompt_id'], target['kind'],
                              {field: value})
    except AuthorityRefusal as exc:
        if exc.reason != 'stale_generation':
            raise
        return False
    return result.get('status') != 'already_resolved'


async def _answer_turn(authority, actor, record, value):
    """True when *value* was sent to the chat whose finished turn asked, with nothing said there since."""
    from gateway.session_contract import SessionRef, Submission
    from gateway.session_local_recovery import restore_local_session
    target, sid = record['target'], record['wire']['session_id']
    ref = SessionRef(authority.profile_id, sid)
    authority.authorize(actor, ref, 'session:submit')
    _, reported = await asyncio.to_thread(_standing, authority, sid)
    if reported is None or reported.admission_id != target['admission_id']:
        return False
    if sid not in authority.sessions:
        restore_local_session(authority, sid)
    text = f"{value}. (Answering: “{record['wire']['body']}”)"
    # The id is the notification's, so a repeated delivery finds the same admission.
    await authority.submit(actor, Submission('notification:' + record['wire']['id'], ref, {'text': text}, 'queue'),
                           resumes_hold=True)
    return True


async def _answer_ask(authority, actor, record, value):
    from gateway import ask_flow
    outcome, _ = await ask_flow.answer(authority, actor, record['target']['ask_id'], text=value)
    return outcome == 'accepted'


async def answer_rpc(connection, ref, params):
    from tui_gateway.contracts.notifications import NotificationAnswerParams
    request = _parse(NotificationAnswerParams, params)
    authority, actor = _authorize(connection)
    held = gate(authority)

    def said(outcome, message, record=None):
        return {'outcome': outcome, 'message': message, 'notification': dict(record['wire']) if record else None}

    async with held.lock:
        record = held.records.get(request.id)
        if record is None:
            return said('expired', _NOT_WAITING)
        choice = str(request.answer)
        if not record['wire']['answers']:
            raise AuthorityRefusal('invalid_params', field='answer')
        if record.get('request_id') == request.request_id:
            return said('accepted', record['message'], record)
        if record['wire']['cleared_reason'] == 'answered':
            return said('already_answered', _ANSWERED, record)
        # A notice he swiped away or that a newer one replaced may still have its question open.
        target = record['target']
        deliver = {'turn': _answer_turn, 'ask': _answer_ask}.get(target['type'], _answer_prompt)
        if await deliver(authority, actor, record, target['values'][choice]):
            message = f"{'Yes' if choice == 'yes' else 'No'} sent to {record['wire']['session_name']}."
            record.update(request_id=request.request_id, message=message)
            if not _clear(authority, held, [record], 'answered'):
                record['wire']['cleared_reason'] = 'answered'
            await _save(authority, held)
            return said('accepted', message, record)
        prompts = await asyncio.to_thread(_prompts, authority)
        reason = await asyncio.to_thread(_over, authority, record, prompts, _cards(authority)) or 'resolved'
        if _clear(authority, held, [record], reason):
            await _save(authority, held)
        if reason == 'answered':
            return said('already_answered', _ANSWERED, record)
        return said('expired', _NOT_WAITING, record)


def handlers(connection):
    return {'notifications.list': partial(list_rpc, connection),
            'notifications.answer': partial(answer_rpc, connection),
            'notifications.clear': partial(clear_rpc, connection)}
