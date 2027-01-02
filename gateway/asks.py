"""What agents ask of the person: one durable record per open ask, and who holds it.

Needs You is admitted here. A thread states a question, or a task it cannot do itself, and the ask climbs
``manager`` -> ``main`` -> ``person``. Only an ask at ``person`` waits on the person; below that the thread
waits on another agent. An ask nobody handled in ``HOLD`` seconds climbs by itself, so a real blocker is
never lost to a coordinator that said nothing.

An ask ends when it is answered, or cleared: the thread was given new input, finished its work, or an agent
found the task already done (a person may run the installer without ever replying in the chat).
"""
import hashlib
import json
import re
import time

from gateway.notification_wording import is_yes_no
from persistence.core.errors import AuthorityRefusal

KEY = 'asks.v1'
LEVELS = ('manager', 'main', 'person')
KINDS = ('question', 'task')
TEXT_MAX = 600
CHOICES_MAX = 4
HOLD = 20 * 60
NEW_INPUT = 'the thread was given new input'  # the one reason a Stop takes back (``reopen``)
REPLACED = 'replaced'
KEEP = 7 * 24 * 3600  # settled asks stay this long, so a late answer reads as already answered
YES_NO = ({'id': 'yes', 'label': 'Yes'}, {'id': 'no', 'label': 'No'})
_OPEN = re.compile(r'\b(?:which|what|when|where|who|whom|whose|why|how|or)\b', re.IGNORECASE)


def _refuse(detail):
    raise AuthorityRefusal('invalid_params', detail=detail)


def _line(text, limit=TEXT_MAX):
    text = ' '.join(text.split()) if isinstance(text, str) else ''
    if len(text) > limit:
        _refuse(f'Keep it under {limit} characters.')
    return text


def _offered(kind, text):
    """The answers offered when the asker named none. "Which branch?" gets none: he writes that one."""
    fits = kind == 'question' and text.endswith('?') and (is_yes_no(text) or not _OPEN.search(text))
    return [dict(item) for item in YES_NO] if fits else []


def _load(raw):
    try:
        held = json.loads(raw or '{}')
    except ValueError:
        return {}
    return {key: ask for key, ask in held.items() if isinstance(ask, dict)} if isinstance(held, dict) else {}


def _change(store, edit):
    """Run *edit* on the asks under compare-and-swap and return what it returned."""
    if store.state_meta.get(KEY) is None:
        store.state_meta.set(KEY, '{}')
    for _ in range(16):
        raw = store.state_meta.get(KEY)
        asks = _load(raw)
        result = edit(asks)
        horizon = time.time() - KEEP
        asks = {key: ask for key, ask in asks.items() if ask['state'] == 'open' or ask['settled_at'] >= horizon}
        value = json.dumps(asks, separators=(',', ':'), sort_keys=True)
        if value == raw or store.state_meta.replace(KEY, raw, value):
            return result
    raise AuthorityRefusal('session_busy', detail='The asks kept changing; try again.')


def get(store, ask_id):
    return _load(store.state_meta.get(KEY)).get(ask_id)


def listed(store, level=None):
    """The open asks, oldest first."""
    asks = [ask for ask in _load(store.state_meta.get(KEY)).values()
            if ask['state'] == 'open' and level in {None, ask['level']}]
    return sorted(asks, key=lambda ask: (ask['created_at'], ask['id']))


def open_for(store, session_id):
    return next((ask for ask in listed(store) if ask['session_id'] == session_id), None)


def raised_since(store, session_id, seq):
    """Whether *session_id* already stated an ask in turn *seq* or later, settled or not."""
    return any(ask['session_id'] == session_id and ask['seq'] >= seq
               for ask in _load(store.state_meta.get(KEY)).values())


def create(store, *, session_id, seq, kind, text, why, level, project_id=None, choices=None, worded=True, replace=True,
           climbs=True, now=None):
    """Record what *session_id* needs, replacing its previous open ask. Repeating the same ask keeps the
    first record and the level it reached. *seq* is the turn that asked. An ask that is not *worded* only says
    that something is missing: it stays with the agents until one of them states it (:func:`climb`).
    Without *replace*, another open ask of that chat stands and this one is refused. One that does not
    *climb* is told to its first holder once and then waits there, until an agent hands it up in words."""
    text, why = _line(text), _line(why)
    if kind not in KINDS or level not in LEVELS:
        _refuse('An ask is a question or a task.')
    if kind == 'question' and not text.endswith('?'):
        _refuse('Ask one specific question, ending with a question mark.')
    if not text or not why:
        _refuse('Say exactly what is needed, and why no agent can settle it.')
    options = []
    for choice in choices or ():
        label = _line(choice, 80)
        if label and label not in {item['label'] for item in options}:
            options.append({'id': str(len(options) + 1), 'label': label})
    if len(options) > CHOICES_MAX or len(options) == 1:
        _refuse(f'Offer two to {CHOICES_MAX} choices, or none for Yes and No.')
    now = time.time() if now is None else now
    ask_id = hashlib.sha256(json.dumps([session_id, seq, kind, text]).encode()).hexdigest()[:20]

    def edit(asks):
        if ask_id in asks and asks[ask_id]['state'] != 'open':
            return dict(asks[ask_id])  # that turn's ask was settled: reading the turn again never reopens it
        for ask in asks.values():
            if ask['session_id'] == session_id and ask['state'] == 'open':
                if (ask['kind'], ask['text']) == (kind, text):
                    ask['seq'] = max(ask['seq'], seq)
                    return dict(ask)
                if not replace:
                    _refuse(f'This chat already has an open ask, {ask["id"]}: "{ask["message"] or ask["text"]}" '
                            'Settle it if it is done, or leave it open. Yours was not recorded.')
                _settle(ask, 'cleared', now, reason=REPLACED)
        asks[ask_id] = {
            'id': ask_id, 'session_id': session_id, 'project_id': project_id, 'seq': seq, 'kind': kind,
            'text': text, 'why': why, 'worded': worded, 'message': '', 'level': level, 'level_at': now, 'created_at': now,
            'climbs': climbs,
            'choices': options or _offered(kind, text),
            'state': 'open', 'settled_at': 0, 'answer': '', 'reason': ''}
        return dict(asks[ask_id])

    return _change(store, edit)


def _settle(ask, state, now, *, answer='', reason=''):
    ask.update(state=state, settled_at=now, answer=answer, reason=reason)


def climb(store, ask_id, level, message='', now=None):
    """Hand an open ask up to *level*. *message* is how the main agent words it for the person, who never
    gets one that says nothing specific."""
    message = _line(message)
    now = time.time() if now is None else now

    def edit(asks):
        ask = asks.get(ask_id)
        if ask is None or ask['state'] != 'open':
            return None
        if message:
            ask.update(message=message, climbs=True)
            if not ask['choices'] or ask['choices'] == list(YES_NO):  # the asker named none: fit the new words
                ask['choices'] = _offered(ask['kind'], message)
        if LEVELS.index(level) > LEVELS.index(ask['level']) and (
                level != 'person' or ask['message'] or ask['worded']):
            ask.update(level=level, level_at=now)
        return dict(ask)

    return _change(store, edit)


def overdue(store, now=None):
    """Open asks a coordinator has held too long, for the supervisor to hand up."""
    now = time.time() if now is None else now
    return [ask for ask in listed(store)
            if ask['level'] != 'person' and climbs(ask) and now - ask['level_at'] >= HOLD]


def climbs(ask):
    return ask.get('climbs', True)


def above(level):
    return LEVELS[min(LEVELS.index(level) + 1, len(LEVELS) - 1)]


def words(ask, choice='', text=''):
    """The answer as the thread reads it: the choice's label, or what the person wrote."""
    text = text.strip()
    label = next((item['label'] for item in ask['choices'] if item['id'] == choice), '')
    if bool(choice) == bool(text) or (choice and not label):
        _refuse('Pick one of the choices or write an answer.')
    return text or label


def answer(store, ask_id, *, choice='', text='', now=None):
    """``(outcome, ask)``: ``accepted`` once, then ``already_answered``, or ``expired`` for a cleared ask."""
    now = time.time() if now is None else now

    def edit(asks):
        ask = asks.get(ask_id)
        if ask is None or ask['state'] == 'cleared':
            return 'expired', dict(ask) if ask else None
        if ask['state'] == 'answered':
            return 'already_answered', dict(ask)
        _settle(ask, 'answered', now, answer=words(ask, choice, text))
        return 'accepted', dict(ask)

    return _change(store, edit)


def clear(store, *, ask_id=None, session_id=None, reason='', before_seq=None, up_to=None, now=None):
    """End matching open asks without an answer. *before_seq* spares an ask raised in that turn or later, *up_to* one
    that climbed above that level."""
    if (ask_id is None) == (session_id is None):
        raise ValueError('clear one ask or one session')
    now = time.time() if now is None else now

    def edit(asks):
        ended = []
        for ask in asks.values():
            if ask['state'] == 'open' and (ask['id'] == ask_id or ask['session_id'] == session_id) and (
                    before_seq is None or ask['seq'] < before_seq) and (
                    up_to is None or LEVELS.index(ask['level']) <= LEVELS.index(up_to)):
                _settle(ask, 'cleared', now, reason=reason)
                ask['cleared_for'] = before_seq if reason == NEW_INPUT else None
                ended.append(dict(ask))
        return ended

    return _change(store, edit)


def cleared_by_input(store, session_id):
    """The last ask of a chat that new input cleared, if nothing replaced it since."""
    held = [ask for ask in _load(store.state_meta.get(KEY)).values() if ask['session_id'] == session_id]
    if any(ask['state'] == 'open' for ask in held):
        return None
    return max((ask for ask in held if ask['state'] == 'cleared' and ask.get('cleared_for')),
               key=lambda ask: ask['cleared_for'], default=None)


def reopen(store, ask_id, seq):
    """Put a cleared ask back where it was: every turn up to *seq* was stopped before it dealt with it."""
    def edit(asks):
        ask = asks.get(ask_id)
        if ask and ask['state'] == 'cleared' and ask.get('cleared_for'):
            ask.update(state='open', settled_at=0, reason='', cleared_for=None, seq=seq)

    _change(store, edit)
