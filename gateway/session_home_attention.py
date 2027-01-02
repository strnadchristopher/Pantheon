"""Oracle's attention feed (``home_attention``): every session that needs the person, is working, or
recently finished, in one owner-scoped read.

The feed is built from state the gateway already holds: board cards and their pull requests
(``projects.db``), the prompts parked on live sessions (``PendingControls``), the running turns
(``authority.executing``) and their newest action (``session_latest``), the Project Manager bindings,
Oracle's dispatch ledger, and the recent chat rows. Nothing here is a second copy of that state. Two
things are stored, in ``state_meta``, so they hold across restarts and clients: the person's choices about
the feed itself (folded groups, dismissed Done rows; ``home_attention.v1``), and when each live row was
first seen (``home_attention.since.v1``), which nothing else records and clients sort by.

``home.attention`` returns three groups in order (Needs You, In Progress, Done), each split by project,
rows newest first by ``since`` (ties by key). Clients show that order and never sort rows again. ``home.attention.changed`` is pushed to every client of the
profile when the feed may have changed (at most once a second, from an in-memory signature), so no
client polls; a running row's live line rides the existing ``session.latest`` push.

The row actions go through the existing paths: ``home.attention.answer`` answers an approval or a
clarify through the session's own ``PendingControls.respond`` (the panel is not attached to the session
it answers, so the subscription check gives way to an owner check), and a pull request merges, and a
finished card is marked done, through ``projects.board.act``. Each is safe to repeat.
"""
from __future__ import annotations

import asyncio
import hashlib
import json
import logging
import time
from pathlib import Path

from pydantic import ValidationError

from gateway import asks, work
from gateway.agent_identity import agents_for
from gateway.owner_identity import host_owner_subject, same_owner
from gateway.session_authorities import require_serving
from gateway.session_pending_work import will_wake
from gateway.session_persistence import authority_persistence
from gateway.session_waiting import missed, missed_rpc, subject
from hermes_cli import project_board as board
from persistence.core.errors import AuthorityRefusal
from tui_gateway.contracts.home_attention import ASK_MAX, CHOICE_MAX, LINE_MAX
from tui_gateway.transport import send_to_all

logger = logging.getLogger(__name__)

EVENT = 'home.attention.changed'
PREFS_KEY = 'home_attention.v1'
SINCE_KEY = 'home_attention.since.v1'
#: After a restart the turns come back one by one: a stored time waits this long for its row.
SINCE_GRACE = 120
GROUPS = (('needs_you', 'Needs You'), ('running', 'In Progress'), ('done', 'Done'))
NO_PROJECT = 'No project'
#: A finished session stays in Done this long unless dismissed.
DONE_WINDOW = 24 * 3600
ROWS_MAX = 200
DONE_MAX = 60
TITLE_MAX = 120
CHOICES_MAX = 8
_WATCH_EVERY = 1.0
_SOURCES = ('cli', 'tui', 'gui', 'desktop', 'local')
_APPROVAL_LABELS = {'once': 'Approve', 'session': 'Allow for this chat', 'always': 'Always allow', 'deny': 'Deny'}
_CHECKS = {'success': 'passing', 'no_checks': 'none', 'failure': 'failing', 'error': 'failing',
           'pending': 'pending', 'expected': 'pending'}
_WRITE_TOOLS = ('write_file', 'patch', 'edit_file', 'str_replace_editor', 'create_file')


def _line(text, limit=LINE_MAX):
    from gateway.session_latest import one_line
    return one_line(text or '', limit)


def _ask(text):
    """What the person is asked, all of it: only a prompt longer than any row can hold loses its end."""
    return _line(board.whole_line(text), ASK_MAX)


# --- the person's choices about the feed ------------------------------------------------------------

def _prefs(store):
    try:
        held = json.loads(store.state_meta.get(PREFS_KEY) or '{}')
    except ValueError:
        held = {}
    collapsed = [key for key in held.get('collapsed', ()) if isinstance(key, str)][:400]
    dismissed = {key: float(at) for key, at in (held.get('dismissed') or {}).items()
                 if isinstance(key, str) and isinstance(at, (int, float))}
    return {'collapsed': collapsed, 'dismissed': dismissed}


def _store_prefs(store, change):
    """Apply *change* (prefs -> None) to the stored choices with compare-and-swap."""
    for _ in range(8):
        raw = store.state_meta.get(PREFS_KEY)
        prefs = _prefs(store) if raw else {'collapsed': [], 'dismissed': {}}
        change(prefs)
        horizon = time.time() - 2 * DONE_WINDOW
        prefs['dismissed'] = {key: at for key, at in prefs['dismissed'].items() if at >= horizon}
        value = json.dumps(prefs, separators=(',', ':'), sort_keys=True)
        if raw is None:
            if store.state_meta.get(PREFS_KEY) is None:
                store.state_meta.set(PREFS_KEY, value)
                return prefs
            continue
        if store.state_meta.replace(PREFS_KEY, raw, value):
            return prefs
    raise AuthorityRefusal('session_busy', detail='The attention list kept changing; try again')


# --- asks ---------------------------------------------------------------------------------------

def prompt_ask(sid, prompt):
    """A parked approval or clarify as the row's ask: what it says and the answers it offers."""
    base = {'session_id': sid, 'prompt_id': prompt['prompt_id'],
            'execution_generation': prompt['execution_generation']}
    if prompt['kind'] == 'approval':
        command = _ask(prompt.get('command'))
        description = _ask(prompt.get('description'))
        text = description or (f'Wants to run {command}' if command else 'Wants your approval')
        if prompt.get('targets'):
            text = _ask('Wants to w' + subject(prompt, names=True)[1:])
        choices = [{'id': choice, 'label': _APPROVAL_LABELS.get(choice, choice.capitalize())}
                   for choice in prompt.get('choices') or () if isinstance(choice, str)]
        return text, {**base, 'kind': 'approval', 'command': command, 'choices': choices,
                      'multi_select': False, 'free_text': False}
    question = _ask(prompt.get('question')) or 'Has a question for you'
    choices = [{'id': choice, 'label': _line(choice, CHOICE_MAX)} for choice in (prompt.get('choices') or ())[:CHOICES_MAX]
               if isinstance(choice, str) and choice.strip()]
    return question, {**base, 'kind': 'clarify', 'command': '', 'choices': choices,
                      'multi_select': bool(prompt.get('multi_select')), 'free_text': not choices}


def missed_ask(sid, entry):
    """An approval nobody answered in time (``approval.missed`` asks again or lets it go). An older client
    reads ``answer``: it opens the chat."""
    return _ask(subject(entry, names=True)), {'kind': 'answer', 'session_id': sid, 'choices': [],
                                   'prompt_id': entry['prompt_id'], 'command': _ask(entry.get('command'))}


def person_ask(ask):
    """An agent's ask that reached the person (``gateway.asks``), in a question's shape: each answer is one
    tap, or he writes his own. A task he does himself is answered with Done."""
    labels = [choice['label'] for choice in ask['choices']] or (['Done'] if ask['kind'] == 'task' else [])
    return _ask(ask['message'] or ask['text']), {
        'kind': 'clarify', 'session_id': ask['session_id'], 'prompt_id': 'ask:' + ask['id'],
        'execution_generation': 0, 'command': '', 'multi_select': False, 'free_text': True,
        'choices': [{'id': label, 'label': label} for label in labels]}


def checks_state(pr):
    """``passing``, ``failing``, ``pending``, ``none`` or ``unknown`` from a stored PR's detail."""
    detail = str(pr.get('detail') or '').lower()
    _, _, checks = detail.partition('checks:')
    checks = checks.split(',')[0].strip()
    return _CHECKS.get(checks, 'unknown')


def pr_line(pr):
    number = pr.get('number')
    checks = checks_state(pr)
    if pr.get('mergeable'):
        return f'PR #{number} is ready to merge'
    if checks == 'failing':
        return f'PR #{number} · checks failing'
    if checks == 'pending':
        return f'PR #{number} · checks still running'
    state = str(pr.get('detail') or '').split(',')
    reason = state[1].strip() if len(state) > 1 else ''
    return f'PR #{number} · not mergeable yet' + (f' ({reason})' if reason and reason != 'clean' else '')


def _waiting(authority, sid):
    """The prompt parked on *sid*'s running turn (approval or clarify), else an open viewer request."""
    live = authority.sessions.get(sid)
    generation = authority.executing.get(sid)
    if live is None or generation is None:
        return None, False
    try:
        prompt = live.controls.first_waiting(generation)
    except Exception:  # health: allow BLE001 -- a row never fails over its prompt read
        logger.debug('attention prompt read failed for %s', sid, exc_info=True)
        prompt = None
    if prompt:
        return prompt, False
    from gateway.session_server_requests import open_requests
    try:
        return None, bool(open_requests(live.event_stream, sid))
    except Exception:  # health: allow BLE001 -- as above
        return None, False


# --- when each live row was first seen ---------------------------------------------------------------

class _Since:
    """``{(session id, state): epoch seconds}`` for this profile, read back from the store once."""

    def __init__(self, store):
        self.times, self.saved, self.saving = {}, [], None
        try:
            self.saved = json.loads(store.state_meta.get(SINCE_KEY) or '[]')
            self.times = {(sid, state): float(at) for sid, state, at in self.saved}
        except (ValueError, TypeError):
            logger.warning('stored attention times are unreadable; starting over')
        self.restored, self.until = set(self.times), time.time() + SINCE_GRACE

    def prune(self, seen, now):
        self.restored = self.restored - seen if now < self.until else set()
        for key in set(self.times) - seen - self.restored:
            self.times.pop(key, None)

    def dump(self):
        return sorted([sid, state, at] for (sid, state), at in list(self.times.items()))


def _since(authority):
    held = authority.__dict__.get('_attention_since')
    if held is None:
        held = authority.__dict__.setdefault('_attention_since', _Since(authority_persistence(authority)))
    return held


async def _save_since(authority, held):
    from functools import partial
    from gateway.session_runtime_workers import tracked_write
    try:
        while (times := held.dump()) != held.saved:
            await tracked_write(authority, partial(authority_persistence(authority).state_meta.set, SINCE_KEY,
                                                   json.dumps(times, separators=(',', ':'))))
            held.saved = times
    except Exception:  # health: allow BLE001 -- the next read tries again; the feed never waits for this
        logger.warning('attention times were not saved', exc_info=True)


def _keep_since(authority):
    """Save the times if a read changed them, without holding up the read."""
    held = _since(authority)
    if (held.saving is None or held.saving.done()) and held.dump() != held.saved:
        held.saving = asyncio.create_task(_save_since(authority, held))


# --- reading the sources ----------------------------------------------------------------------------

class _Reader:
    """One snapshot's reads, each source once."""

    def __init__(self, authority, principal):
        self.authority = authority
        self.principal = principal
        self.store = authority_persistence(authority)
        self.now = time.time()
        self.rows = {}
        self.projects = {}
        from gateway.session_project_manager import managers
        from gateway.session_home import is_home
        self.managers = managers(self.store)
        self.is_home = lambda sid: is_home(self.store, sid)
        from gateway.session_home_dispatch import _active
        try:
            self.ledger = _active(self.store)
        except (ValueError, TypeError):
            self.ledger = {}
        self.asks = {ask['session_id']: ask for ask in asks.listed(self.store, 'person')}
        self.since, self.seen = _since(authority), set()
        self.work = work.Asks()

    def first_seen(self, sid, state, fallback=None):
        key = (sid, state)
        self.seen.add(key)
        return self.since.times.setdefault(key, fallback or self.now)

    def title(self, sid, fallback=''):
        row = self.store.sessions.get(sid)
        title = (row.title if row else None) or fallback or 'Untitled chat'
        return _line(title, TITLE_MAX)

    def add(self, row):
        self.rows.setdefault(row['key'], row)


def _row(key, sid, title, kind, state, line, since, *, project=None, line_kind='status', ask=None,
         review=None, card=None, waiting=None):
    return {'key': key, 'session_id': sid, 'title': title, 'kind': kind, 'state': state,
            'project_id': project, 'line': _line(line, ASK_MAX if state == 'needs_you' else LINE_MAX),
            'line_kind': line_kind, 'since': float(since or 0),
            'ask': ask, 'review': review, 'card': card, 'waiting_on': waiting, 'agent_name': None, 'goal': None, 'progress': None}


def _written_file(reader, sid):
    """The file the session's last steps wrote, for Review (the artifact panel opens on it)."""
    from persistence.conversation.messages import TranscriptRead
    from gateway.project_board_sessions import _calls
    try:
        rows = reader.store.messages.read_transcript(sid, TranscriptRead(limit=12, latest=True, include_lineage=True))
    except Exception:  # health: allow BLE001 -- Review is optional
        return None
    for message in reversed(rows):
        if message.role != 'assistant' or not message.tool_calls:
            continue
        for name, arguments in reversed(list(_calls(message.tool_calls).values())):
            if name not in _WRITE_TOOLS:
                continue
            try:
                args = json.loads(arguments) if isinstance(arguments, str) else (arguments or {})
            except ValueError:
                continue
            path = args.get('path') or args.get('file_path') if isinstance(args, dict) else None
            if isinstance(path, str) and path.strip():
                return {'kind': 'artifact', 'target': path.strip()[:1024], 'label': Path(path.strip()).name[:120]}
    return None


def _card_rows(reader):
    from gateway import project_board_sessions as sessions
    if not (Path(reader.store.scope.profile_dir) / 'projects.db').is_file():
        return
    horizon = reader.now - DONE_WINDOW
    with sessions.database(reader.authority) as db:
        reader.projects = {row['id']: row['name'] for row in db.execute('SELECT id,name FROM projects WHERE archived=0')}
        rows = db.execute("""SELECT * FROM project_cards WHERE dismissed_at IS NULL
                             AND status IN ('needs_you','running','triage','pr_open','done')
                             AND (status!='done' OR coalesce(moved_at,created_at,0)>=? OR reviewed_at IS NULL
                                  OR reviewed_at>=?)
                             ORDER BY coalesce(moved_at,created_at,0),rowid""", (horizon, horizon)).fetchall()
        reader.work.load(db, reader.principal, same_owner, rows, reader.now)
    for raw in rows:
        if raw['project_id'] not in reader.projects or not same_owner(raw['owner'], reader.principal):
            continue
        try:
            card = sessions.named_card(reader.authority, board.card(raw), agent=False)  # snapshot() reads them all
        except Exception:  # health: allow BLE001 -- one bad card never costs the feed
            logger.debug('attention card read failed', exc_info=True)
            continue
        row = _card_row(reader, card)
        if row is not None:
            row['goal'] = card['goal']
            reader.add(row)


def _card_row(reader, card):
    sid, status = card['session_id'], card['status']
    key = sid or 'card:' + card['id']
    ref = {'project_id': card['project_id'], 'id': card['id'], 'revision': card['revision'], 'status': status}
    moved = card.get('moved_at') or card.get('created_at')
    common = dict(project=card['project_id'], card=ref)
    title = _line(card.get('title') or 'Untitled task', TITLE_MAX)
    prompt, asked = _waiting(reader.authority, sid) if sid else (None, False)
    if prompt:
        text, ask = prompt_ask(sid, prompt)
        return _row(key, sid, title, 'task', 'needs_you', text, reader.first_seen(key, 'ask', moved),
                    line_kind='ask', ask=ask, waiting=prompt['kind'], **common)
    lapsed = missed(reader.authority, sid) if sid and status == 'needs_you' else None
    if lapsed:
        text, ask = missed_ask(sid, lapsed)
        return _row(key, sid, title, 'task', 'needs_you', text, lapsed['at'], line_kind='ask', ask=ask,
                    waiting='approval_timeout', **common)
    if held := reader.asks.get(sid):
        text, ask = person_ask(held)
        return _row(key, sid, title, 'task', 'needs_you', text, held['level_at'], line_kind='ask', ask=ask,
                    waiting='clarify', **common)
    pr = card.get('pr') or None
    if status == 'pr_open' and pr:
        ask = {'kind': 'merge', 'session_id': sid, 'choices': [{'id': 'merge', 'label': 'Merge'}],
               'pr': {'number': pr.get('number'), 'url': pr.get('url', ''), 'repo': pr.get('repo', ''),
                      'base': pr.get('base', ''), 'head_sha': pr.get('head_sha', ''),
                      'mergeable': bool(pr.get('mergeable')), 'checks': checks_state(pr),
                      'detail': _line(pr.get('detail'), 160)}}
        review = {'kind': 'pr', 'target': pr.get('url', ''), 'label': f"PR #{pr.get('number')}"}
        # A pull request is the agents' to land: finished work once it can merge, theirs to fix until then.
        ready = bool(pr.get('mergeable'))
        idle = not ready and _idle(reader, sid, moved)
        line = f'{pr_line(pr)} · nobody is working on it' if idle else pr_line(pr)
        return _row(key, sid, title, 'task', 'done' if ready or idle else 'running', line, moved,
                    line_kind='summary' if ready or idle else 'status', ask=ask,
                    review=review if review['target'] else None, **common)
    if status == 'needs_you' or asked:
        detail = card.get('detail') or ''
        text = _ask(detail)
        if not (text or asked):  # nothing to say means nothing to ask
            return _row(key, sid, title, 'task', 'done', _done_line(card), moved, line_kind='summary', **common)
        ask = {'kind': 'answer' if asked else 'review', 'session_id': sid, 'choices': []}
        review = _written_file(reader, sid) if sid else None
        return _row(key, sid, title, 'task', 'needs_you', text, moved, line_kind='ask', ask=ask,
                    review=review, waiting='clarify' if asked else card.get('waiting_on'), **common)
    if status in {'running', 'triage'}:
        return _running_row(reader, key, sid, title, 'task', moved, fallback=card.get('activity'), **common)
    if status == 'done':
        return _row(key, sid, title, 'task', 'done', _done_line(card), moved, line_kind='summary', **common)
    return None


#: Work whose chat has been quiet this long with nothing left to wake it is not in progress.
IDLE = 3600


def _idle(reader, sid, moved):
    """Whether nobody is on *sid*'s unfinished work: no turn is running or will wake it, and none did lately."""
    if sid and (sid in reader.authority.executing or will_wake(reader.authority, sid)):
        return False
    last = reader.store.sessions.last_active(sid) if sid else None
    return reader.now - max(last or 0, moved or 0) >= IDLE


def _done_line(card):
    detail = _line(card.get('detail'))
    pr = card.get('pr') or {}
    if detail and detail == _line(pr.get('detail')):
        detail = ''  # the merge check's own shorthand, not a report
    if pr and str(pr.get('detail') or '').lower().startswith('merged'):
        merged = f"Merged PR #{pr.get('number')}"
        return f'{detail} · {merged}' if detail and 'merge' not in detail.lower() else (detail or merged)
    return detail or 'Finished'


def _running_row(reader, key, sid, title, kind, since, *, fallback=None, project=None, card=None):
    from gateway.session_latest import running_action
    action = running_action(reader.authority, sid) if sid else None
    from gateway.session_home_dispatch import STALL_SECONDS
    from gateway.live_progress import read
    progress = read(reader.authority, sid) if sid else None
    last = reader.store.sessions.last_active(sid) if sid in reader.authority.executing else None
    # A long command writes nothing to the chat, so its own signs of life come first.
    alive = progress is not None and not progress['quiet']
    if last is not None and reader.now - last >= STALL_SECONDS and not alive:
        line, line_kind = 'No progress for a while', 'stalled'
    elif action:
        line, line_kind = action, 'action'
    elif sid and sid not in reader.authority.executing and will_wake(reader.authority, sid):
        line = progress['action'] if progress and progress['action'] else 'Waiting on background work'
        line_kind = 'status'
    elif fallback:
        line, line_kind = fallback, 'action'
    else:
        line, line_kind = 'Thinking', 'thinking'
    started = reader.first_seen(key, 'running', since)
    row = _row(key, sid, title, kind, 'running', line, started, line_kind=line_kind, project=project, card=card)
    row['progress'] = progress
    return row


def _kind(reader, sid, row):
    if sid in reader.managers or (row is not None and row.chat_id in reader.managers):
        return 'manager', reader.managers.get(sid) or reader.managers.get(row.chat_id)
    task = reader.ledger.get(sid)
    if task is not None:
        return 'thread', task.get('project_id') or None
    return 'chat', _project_of(row)


def _project_of(row):
    pid = getattr(row, 'project_id', None)
    return pid if isinstance(pid, str) and pid else None


def _eligible(reader, sid, row):
    from persistence.conversation.sessions import INTERNAL_LISTING_SOURCES
    if row is None or reader.is_home(sid) or row.archived:
        return False
    if row.source in INTERNAL_LISTING_SOURCES or row.source == 'cron':
        return False
    return not row.hidden or sid in reader.managers


def _home_row(reader):
    """The main chat, only while an approval or a question in it waits for the person, or one ran out
    unanswered: its ordinary turns are never rows."""
    from gateway.agent_identity import main_agent_name
    from gateway.session_home import HOME_SESSION_KEY
    saved = reader.store.state_meta.get(HOME_SESSION_KEY)
    if not saved:
        return
    sid = next((sid for sid in list(reader.authority.executing) if reader.is_home(sid)), None)
    sid = sid or str(reader.store.lineage.tip(saved))
    prompt, _ = _waiting(reader.authority, sid)
    if prompt:
        (text, ask), since, waiting = prompt_ask(sid, prompt), reader.first_seen(sid, 'ask'), prompt['kind']
    elif lapsed := missed(reader.authority, sid):
        (text, ask), since, waiting = missed_ask(sid, lapsed), lapsed['at'], 'approval_timeout'
    else:
        return
    reader.add(_row(sid, sid, _line(main_agent_name(reader.store), TITLE_MAX), 'chat', 'needs_you', text, since,
                    line_kind='ask', ask=ask, waiting=waiting))


def _ask_rows(reader):
    """Asks from agents without a card: a Project Manager's own, or the main agent's."""
    for sid, held in reader.asks.items():
        row = reader.store.sessions.get(sid)
        if sid in reader.rows or row is None:
            continue
        kind, project = _kind(reader, sid, row)
        text, ask = person_ask(held)
        reader.add(_row(sid, sid, reader.title(sid), kind, 'needs_you', text, held['level_at'],
                        project=project if project in reader.projects else None, line_kind='ask', ask=ask,
                        waiting='clarify'))


def _live_rows(reader):
    """Running turns outside the board: Project Managers, Oracle's threads, delegated and ordinary chats."""
    for sid in list(reader.authority.executing):
        if sid in reader.rows:
            continue
        row = reader.store.sessions.get(sid)
        if not _eligible(reader, sid, row):
            continue
        kind, project = _kind(reader, sid, row)
        if kind == 'manager' and not any(_waiting(reader.authority, sid)):
            continue  # a manager at work is who is on it: its threads are the work
        project = project if project in reader.projects else None
        title = reader.title(sid, (reader.ledger.get(sid) or {}).get('title', ''))
        prompt, asked = _waiting(reader.authority, sid)
        if prompt:
            text, ask = prompt_ask(sid, prompt)
            reader.add(_row(sid, sid, title, kind, 'needs_you', text, reader.first_seen(sid, 'ask'),
                            project=project, line_kind='ask', ask=ask, waiting=prompt['kind']))
        elif asked:
            reader.add(_row(sid, sid, title, kind, 'needs_you', 'Waiting for your answer in the chat',
                            reader.first_seen(sid, 'ask'), project=project, line_kind='ask', waiting='clarify',
                            ask={'kind': 'answer', 'session_id': sid, 'choices': []}))
        else:
            reader.add(_running_row(reader, sid, sid, title, kind, None, project=project))


def _recent_rows(reader):
    """Chats and Oracle's threads whose last turn finished within the Done window."""
    from persistence.conversation.sessions import SessionWindow
    try:
        entries = reader.store.sessions.search_sessions(sources=_SOURCES, skip_launch_stubs=True,
                                                        window=SessionWindow(limit=120))
    except Exception:  # health: allow BLE001 -- an older store without the read leaves Done to the board
        logger.debug('attention recent read failed', exc_info=True)
        return
    horizon = reader.now - DONE_WINDOW
    candidates = []
    for entry in entries:
        row, sid = entry.session, str(entry.session.session_id)
        if (entry.last_active or 0) < horizon:
            break
        if sid in reader.rows or sid in reader.authority.executing or not _eligible(reader, sid, row):
            continue
        kind, project = _kind(reader, sid, row)
        if kind == 'manager':
            continue  # a Project Manager's outcomes are its board's cards
        candidates.append((sid, row, kind, project, entry.last_active))
    if not candidates:
        return
    try:
        newest = reader.store.sessions.latest_messages([sid for sid, *_ in candidates])
    except Exception:  # health: allow BLE001 -- as above
        newest = {}
    for sid, row, kind, project, at in candidates:
        role, text = newest.get(sid) or (None, None)
        if role != 'assistant' or not (text or '').strip():
            continue
        project = project if project in reader.projects else None
        if lapsed := missed(reader.authority, sid):
            line, ask = missed_ask(sid, lapsed)
            reader.add(_row(sid, sid, reader.title(sid), kind, 'needs_you', line, lapsed['at'], project=project,
                            line_kind='ask', ask=ask, waiting='approval_timeout'))
            continue
        if will_wake(reader.authority, sid):
            reader.add(_running_row(reader, sid, sid, reader.title(sid), kind, at, project=project))
            continue
        reader.add(_row(sid, sid, reader.title(sid), kind, 'done', text, at, project=project,
                        line_kind='summary', review=None))


def _assignment_rows(reader):
    """Oracle's finished assignments outside projects that the person has not seen, however old."""
    waiting = [sid for sid, row in reader.work.loose.items()
               if row['reviewed_at'] is None and sid not in reader.rows and sid not in reader.authority.executing]
    waiting = [sid for sid in waiting if _eligible(reader, sid, reader.store.sessions.get(sid))]
    for sid, (role, text) in (reader.store.sessions.latest_messages(waiting) if waiting else {}).items():
        if role == 'assistant' and (text or '').strip() and sid not in reader.ledger:
            reader.add(_row(sid, sid, reader.title(sid), 'thread', 'done', text,
                            reader.store.sessions.last_active(sid), line_kind='summary'))


# --- the snapshot -------------------------------------------------------------------------------

def _sendable(row):
    """Whether the contract takes *row*: one it refuses would fail the whole list for every client."""
    from tui_gateway.contracts.home_attention import AttentionRow
    try:
        AttentionRow.model_validate({**row, 'dismissible': False})
    except ValidationError as exc:
        logger.warning('attention row %s left out: %s', row['key'], exc.errors(include_input=False)[:3])
        return False
    return True


def _grouped(reader, prefs):
    collapsed = set(prefs['collapsed'])
    dismissed = prefs['dismissed']
    reader.rows = {key: row for key, row in reader.rows.items() if _sendable(row)}
    rows = [row for row in reader.rows.values()
            if not (row['state'] == 'done' and dismissed.get(row['key'], -1) >= row['since'])
            and not (row['state'] == 'done' and not row['ask'] and row['since'] < reader.now - DONE_WINDOW)]
    rows.sort(key=lambda row: (-row['since'], row['key']))
    # Needs You first, so the cap never drops an old ask for newer work.
    by_state = {state: [row for row in rows if row['state'] == state] for state in ('needs_you', 'running', 'done')}
    rows = (by_state['needs_you'] + by_state['running'] + by_state['done'][:DONE_MAX])[:ROWS_MAX]
    groups = []
    for state, label in GROUPS:
        members = [row for row in rows if row['state'] == state]
        by_project = {}
        for row in members:
            row['dismissible'] = state == 'done'
            by_project.setdefault(row['project_id'], []).append(row)
        order = sorted(by_project, key=lambda pid: (pid is None, (reader.projects.get(pid) or '').lower(), pid or ''))
        projects = [{'key': f'{state}:{pid or ""}', 'project_id': pid,
                     'name': _line(reader.projects.get(pid) or NO_PROJECT, 200), 'count': len(by_project[pid]),
                     'collapsed': f'{state}:{pid or ""}' in collapsed, 'rows': by_project[pid]} for pid in order]
        groups.append({'key': state, 'label': label, 'count': len(members), 'collapsed': state in collapsed,
                       'projects': projects})
    return groups


def snapshot(authority, principal):
    reader = _Reader(authority, principal)
    _card_rows(reader)
    _home_row(reader)
    _ask_rows(reader)
    _live_rows(reader)
    _recent_rows(reader)
    _assignment_rows(reader)
    reader.since.prune(reader.seen, reader.now)
    agents = agents_for(authority, [*(row['session_id'] for row in reader.rows.values()),
                                    *(row['session_id'] for row in reader.work.handoffs.values())])
    for row in reader.rows.values():
        row['agent_name'] = agents.get(row['session_id'])
    prefs = _prefs(reader.store)
    groups = _grouped(reader, prefs)
    shown = [row for row in reader.rows.values() if not (
        row['state'] == 'done' and prefs['dismissed'].get(row['key'], -1) >= row['since'] and not reader.work.unseen(row['key']))]
    for row in shown:
        row['dismissible'] = row['state'] == 'done'
    asked = work.items(reader, shown, agents)
    body = json.dumps([groups, asked], sort_keys=True, separators=(',', ':'), default=str)
    return {'revision': hashlib.sha256(body.encode()).hexdigest()[:16], 'groups': groups, 'work': asked,
            'headline': work.headline(asked)}


def summary(authority, principal, *, limit=24):
    """The feed as Oracle reads it: one compact entry per row that needs the person or is working."""
    entries = []
    for group in snapshot(authority, principal)['groups']:
        for project in group['projects']:
            for row in project['rows']:
                entry = {'key': row['key'], 'title': row['title'], 'state': group['label'],
                         'project': project['name'],
                         'line': row['line'] if row['state'] == 'needs_you' else board.whole_line(row['line'], 160)}
                ask = row.get('ask') or {}
                if ask.get('kind') in {'approval', 'clarify'}:
                    entry['answers'] = [choice['id'] for choice in ask['choices']][:CHOICES_MAX]
                elif ask.get('kind') == 'merge':
                    entry['merge'] = {'ready': ask['pr']['mergeable'], 'checks': ask['pr']['checks']}
                entries.append(entry)
    return entries[:limit]


# --- the wire -----------------------------------------------------------------------------------

def _authorize(connection, capability='session:read'):
    authority, actor = connection.authority, connection.actor
    require_serving(authority)
    if actor.profile_id != authority.profile_id:
        raise AuthorityRefusal('profile_mismatch')
    if capability not in actor.capabilities or not same_owner(host_owner_subject(), actor.subject):
        raise AuthorityRefusal('permission_denied')
    return authority, actor


async def _next_snapshot(authority, principal):
    """The first snapshot to start after this call, shared by everyone who asks before it starts.

    A push reaches every client at once and each reads back. One read runs at a time, so the feed holds at
    most one of the shared worker threads; a caller never gets a read that began before it asked."""
    waiting = authority.__dict__.setdefault('_attention_reads', {})
    lock = authority.__dict__.setdefault('_attention_read_lock', asyncio.Lock())

    async def read():
        async with lock:
            waiting.pop(principal, None)
            return await asyncio.to_thread(snapshot, authority, principal)

    task = waiting.get(principal)
    if task is None:
        task = waiting[principal] = asyncio.create_task(read())
    return dict(await asyncio.shield(task))  # one client leaving must not cancel the others' read


async def attention_rpc(connection, ref, params):
    if (set(params) - {'if_none_match', 'work', 'profile'} or not isinstance(params.get('if_none_match', ''), str)
            or not isinstance(params.get('work', False), bool)):
        raise AuthorityRefusal('invalid_params')
    authority, actor = _authorize(connection)
    watch(authority)
    result = await _next_snapshot(authority, actor.subject)
    _keep_since(authority)
    if params.get('if_none_match') and params['if_none_match'] == result['revision']:
        return {'revision': result['revision'], 'groups': [], 'not_modified': True}
    if not params.get('work'):  # an older client reads the rows alone
        del result['work'], result['headline']
    return result


def _bump(authority):
    authority._attention_prefs_revision = getattr(authority, '_attention_prefs_revision', 0) + 1


async def dismiss_rpc(connection, ref, params):
    """Hide Done rows until they finish again: ``rows`` names each row's key and the ``since`` it showed."""
    rows = params.get('rows')
    if (set(params) - {'rows', 'profile'} or not isinstance(rows, list) or not 0 < len(rows) <= ROWS_MAX
            or not all(isinstance(row, dict) and set(row) == {'key', 'since'} and isinstance(row['key'], str)
                       and 0 < len(row['key']) <= 200 and isinstance(row['since'], (int, float)) for row in rows)):
        raise AuthorityRefusal('invalid_params', field='rows')
    authority, _ = _authorize(connection)

    def change(prefs):
        for row in rows:
            prefs['dismissed'][row['key']] = max(prefs['dismissed'].get(row['key'], 0), float(row['since']))

    await asyncio.to_thread(_store_prefs, authority_persistence(authority), change)
    _bump(authority)
    return {'dismissed': len(rows)}


async def fold_rpc(connection, ref, params):
    key, collapsed = params.get('key'), params.get('collapsed')
    if (set(params) - {'key', 'collapsed', 'profile'} or not isinstance(key, str) or not 0 < len(key) <= 200
            or not isinstance(collapsed, bool)):
        raise AuthorityRefusal('invalid_params')
    authority, _ = _authorize(connection)

    def change(prefs):
        held = [item for item in prefs['collapsed'] if item != key]
        prefs['collapsed'] = held + [key] if collapsed else held

    await asyncio.to_thread(_store_prefs, authority_persistence(authority), change)
    _bump(authority)
    return {'key': key, 'collapsed': collapsed}


async def answer(authority, actor, sid, generation, prompt_id, kind, response):
    """Answer a parked prompt from the attention list through the session's own controls.

    ``authority.respond`` requires the answering viewer to be attached to the session; the attention
    list observes every session at once, so the host owner's grant stands in for the attachment. An
    answer already given elsewhere reads ``already_resolved``, as the attached path does."""
    from gateway.session_contract import SessionRef
    capability = {'approval': 'session:approve', 'clarify': 'session:respond'}.get(kind)
    if capability is None or not isinstance(prompt_id, str) or not prompt_id or type(generation) is not int:
        raise AuthorityRefusal('invalid_params')
    if prompt_id.startswith('ask:'):
        from gateway import ask_flow
        outcome, _ = await ask_flow.answer(authority, actor, prompt_id.removeprefix('ask:'),
                                           text=response.get('answer') or '')
        _bump(authority)
        return {'status': 'resolved' if outcome == 'accepted' else 'already_resolved', 'prompt_id': prompt_id}
    ref = SessionRef(authority.profile_id, sid)
    authority.authorize(actor, ref, capability)
    live = authority.sessions.get(sid)
    if live is None or authority.executing.get(sid) != generation:
        return {'status': 'already_resolved', 'prompt_id': prompt_id}
    result = await authority.with_running_generation_async(
        sid, generation, lambda: live.controls.respond(sid, generation, prompt_id, response, kind=kind))
    _bump(authority)
    return result


async def answer_rpc(connection, ref, params):
    allowed = {'session_id', 'execution_generation', 'prompt_id', 'kind', 'choice', 'answer', 'profile'}
    kind = params.get('kind')
    field = 'choice' if kind == 'approval' else 'answer'
    if (set(params) - allowed or kind not in {'approval', 'clarify'} or not isinstance(params.get(field), str)
            or not isinstance(params.get('session_id'), str) or len(params.get(field)) > 16384):
        raise AuthorityRefusal('invalid_params')
    authority, actor = _authorize(connection, 'session:read')
    try:
        return await answer(authority, actor, params['session_id'], params.get('execution_generation'),
                            params.get('prompt_id'), kind, {field: params[field]})
    except AuthorityRefusal as exc:
        if exc.reason == 'stale_generation':
            return {'status': 'already_resolved', 'prompt_id': params.get('prompt_id')}
        raise


def handlers(connection):
    from functools import partial
    return {'home.attention': partial(attention_rpc, connection),
            'home.attention.review': partial(work.review_rpc, connection),
            'home.attention.dismiss': partial(dismiss_rpc, connection),
            'home.attention.fold': partial(fold_rpc, connection),
            'home.attention.answer': partial(answer_rpc, connection),
            'approval.missed': partial(missed_rpc, connection)}


# --- the change push ----------------------------------------------------------------------------

def signature(authority):
    """What the feed depends on that can change without a client asking, read from memory and two stats."""
    executing = tuple(sorted((str(sid), str(gen)) for sid, gen in list(authority.executing.items())))
    prompts = []
    for sid in executing:
        live = authority.sessions.get(sid[0])
        pending = getattr(getattr(live, 'controls', None), 'pending', None)
        if pending:
            prompts.append((sid[0], tuple(sorted(pending))))
    stats = []
    try:
        base = Path(authority_persistence(authority).scope.profile_dir)
        for name in ('projects.db', 'projects.db-wal'):
            path = base / name
            if path.exists():
                info = path.stat()
                stats.append((name, info.st_mtime_ns, info.st_size))
    except OSError:
        pass
    # The supervisor's last look at the asks (``ask_flow.drive``).
    held = authority.__dict__.get('_asks_seen', ())
    return executing, tuple(prompts), tuple(stats), held, getattr(authority, '_attention_prefs_revision', 0)


def push(authority):
    frame = {"jsonrpc": "2.0", "method": "event", "params": {"type": "home.attention.changed", "session_id": "",
                                                             "payload": {'profile_id': str(authority.profile_id),
                                                                         'at': time.time()}}}
    send_to_all(list(getattr(authority, 'events', {}).values()), frame, logger)


async def _watch(authority):
    from gateway import live_progress, work_activity
    previous = signature(authority)
    while not authority.retiring and not getattr(authority, 'retired', False):
        await asyncio.sleep(_WATCH_EVERY)
        try:
            current = signature(authority)
        except Exception:  # health: allow BLE001 -- the watcher outlives one bad read
            logger.debug('attention signature failed', exc_info=True)
            continue
        if current != previous:
            previous = current
            push(authority)
        try:
            await live_progress.tick(authority)
        except Exception:  # health: allow BLE001 -- the next pass sends what this one could not
            logger.warning('Live progress pass failed', exc_info=True)
        try:
            await work_activity.look(authority)
        except Exception:  # health: allow BLE001 -- the lock screen catches up on the next pass
            logger.warning('Live Activity update failed', exc_info=True)


def watch(authority):
    """Start the change push for this authority once a client reads the feed (idempotent)."""
    task = getattr(authority, '_attention_watch', None)
    if task is not None and not task.done():
        return
    try:
        authority._attention_watch = asyncio.get_running_loop().create_task(_watch(authority))
    except RuntimeError:
        authority._attention_watch = None


# --- Oracle's tool --------------------------------------------------------------------------------

TOOL = 'home_attention'


def tool_schema():
    from pydantic import BaseModel, ConfigDict, Field
    from typing import Literal

    class Act(BaseModel):
        model_config = ConfigDict(extra='forbid', strict=True, str_strip_whitespace=True)

        action: Literal['list', 'answer', 'merge', 'done', 'dismiss'] = Field(description=(
            'list: what needs the user, what is working and what finished. answer: reply to a row\'s '
            'approval (once, session, always or deny) or question. merge: merge a row\'s ready pull request. '
            'done: mark a finished task the user has read as done. dismiss: clear a finished row.'))
        row: str = Field(default='', max_length=200, description='The row key from list (or its @session: link).')
        answer: str = Field(default='', max_length=16384, description='For answer: the choice id or the reply text.')

    schema = {'name': TOOL, 'parameters': Act.model_json_schema(), 'description': (
        "List and act on the user's attention list: approvals, questions, ready pull requests, finished work. "
        'Act only on what the user asked for in this turn.')}
    return schema, Act


def _find(authority, principal, key):
    key = key.removeprefix('@session:').strip()
    for group in snapshot(authority, principal)['groups']:
        for project in group['projects']:
            for row in project['rows']:
                if key and key in {row['key'], row['session_id']}:
                    return row
    raise AuthorityRefusal('not_found', detail='That row is no longer on the attention list; list it again.')


async def act_tool(authority, parent, row, generation, request):
    """``home_attention`` in an Oracle turn the user started (Home's routing grant)."""
    from gateway import project_board_rpc as rpc
    from gateway.session_authorities import async_owner_scope
    from gateway.session_contract import SessionActor
    from gateway.session_home_dispatch import _INPUT, _home_principal
    from tui_gateway.contracts.project_board import BoardActParams
    async with async_owner_scope(authority):
        store = authority_persistence(authority)
        principal = await _home_principal(authority, store, parent, row, _INPUT)
        if request.action == 'list':
            return {'rows': await asyncio.to_thread(summary, authority, principal, limit=40)}
        target = await asyncio.to_thread(_find, authority, principal, request.row)
        ask = target.get('ask') or {}
        actor = SessionActor(principal, authority.profile_id,
                             frozenset({'session:read', 'session:approve', 'session:respond', 'session:control',
                                        'session:submit',
                                        'session:operator'}), TOOL)
        if request.action == 'answer':
            if ask.get('kind') not in {'approval', 'clarify'}:
                raise AuthorityRefusal('invalid_params', detail='That row is not waiting for an answer here.')
            field = 'choice' if ask['kind'] == 'approval' else 'answer'
            if ask['kind'] == 'approval' and request.answer not in {c['id'] for c in ask['choices']}:
                raise AuthorityRefusal('invalid_params', detail='Answer with one of: '
                                       + ', '.join(c['id'] for c in ask['choices']))
            return await answer(authority, actor, ask['session_id'], ask['execution_generation'],
                                ask['prompt_id'], ask['kind'], {field: request.answer})
        if request.action == 'dismiss':
            if target['state'] != 'done':
                raise AuthorityRefusal('invalid_params', detail='Only finished rows are dismissed.')
            await asyncio.to_thread(_store_prefs, store, lambda prefs: prefs['dismissed'].__setitem__(
                target['key'], max(prefs['dismissed'].get(target['key'], 0), target['since'])))
            _bump(authority)
            return {'status': 'dismissed'}
        card = target.get('card')
        if card is None:
            raise AuthorityRefusal('invalid_params', detail='That row is not a board task.')
        if request.action == 'merge':
            pr = ask.get('pr') if ask.get('kind') == 'merge' else None
            if not pr or not pr['mergeable']:
                raise AuthorityRefusal('revision_conflict', detail='That pull request is not ready to merge.')
            params = BoardActParams(project_id=card['project_id'], id=card['id'], revision=card['revision'],
                                    action='merge', expected_head_sha=pr['head_sha'], expected_base=pr['base'])
        else:
            if target['state'] != 'needs_you' or ask.get('kind') != 'review':
                raise AuthorityRefusal('invalid_params', detail='Only finished work waiting for review is marked done.')
            params = BoardActParams(project_id=card['project_id'], id=card['id'], revision=card['revision'],
                                    action='complete')
        result = await rpc._locked_act(rpc.BoardCaller(authority, actor), params)
        return {'status': 'merged' if request.action == 'merge' else 'done', 'card': result['card']['status']}
