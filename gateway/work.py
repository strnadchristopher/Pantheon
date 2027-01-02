"""One line for each thing the person asked for (``work`` in ``gateway.ready`` ``features``).

A work item is one ask. Every project thread that shares a goal is one item, and a thread, an assignment or a
chat that stands alone is an item of its own. An item is as far along as its most urgent part: Needs You, In
Progress, Ready for Review, Done. Nobody sets that state: it is read from the rows of the attention feed.

``work_items`` holds what the board cannot know: the person's own words for a handoff (``id`` is the Project
Manager input that took it, which each of its cards carries as ``request``) and the threads the main agent started
itself, in a project or not (``id`` is their chat). ``reviewed_at``, there and on a card, is the person saying they have seen the result:
finished work is Ready for Review until then.
"""
from functools import partial
import json

from gateway.session_restart_resume import MAX_ATTEMPTS, REQUEST_PREFIX, latest_attempt
from gateway.session_runtime_workers import tracked_write
from hermes_cli import project_board as board, projects_db
from hermes_cli.sqlite_util import write_txn
from persistence.core.errors import AuthorityRefusal

#: How the request id of a handoff from the main agent to a Project Manager starts.
HANDOFF = 'home-project:'
STATES = (('needs_you', 'Needs You'), ('running', 'In Progress'), ('review', 'Ready for Review'), ('done', 'Done'))
KINDS = ('new', 'better', 'fix', 'answer')
ASKED_MAX = 600
SUMMARY_MAX = 400
HOW_MAX = 600
ITEMS_MAX = 120
DONE_MAX = 40
#: A handoff nobody turned into a thread in this long was answered or dropped.
_PLANNING = 2 * 24 * 3600


def _database(store):
    from pathlib import Path
    return projects_db.connect_closing(Path(store.scope.profile_dir) / 'projects.db')


# --- what was asked -----------------------------------------------------------------------------------

def record(store, *, identity, owner, title, asked, session_id, project_id=None, model=None, effort=None):
    """Remember one handoff in the person's words. Repeating it keeps the first record."""
    with _database(store) as db, write_txn(db):
        db.execute("""INSERT OR IGNORE INTO work_items(id,owner,project_id,title,asked,session_id,model,effort,created_at)
                      VALUES(?,?,?,?,?,?,?,?,?)""",
                   (identity, owner, project_id, title, board.whole_line(asked, ASKED_MAX), session_id, model, effort,
                    board.now()))


def holder(store, sid):
    """Who first hears what the project thread *sid* needs: whoever gave it the work."""
    with _database(store) as db:
        mine = db.execute('SELECT 1 FROM work_items WHERE id=? AND session_id=id', (sid,)).fetchone()
    return 'main' if mine else 'manager'


def turn_of(store, row):
    """What a Project Manager's running turn is known by: the handoff it took, also after a restart continued it
    in a new turn, else its own admission."""
    request = row['request_id']
    for _ in range(MAX_ATTEMPTS + 2):
        if not request.startswith(REQUEST_PREFIX):
            break
        before = store.admissions.get(admission_id=request.removeprefix(REQUEST_PREFIX).partition(':')[0])
        request = before.request_id if before else ''
    return request if request.startswith(HANDOFF) else row['admission_id']


def handoff(db, turn):
    """The ask a Project Manager's *turn* took, or None when the person wrote to the manager directly."""
    return db.execute('SELECT * FROM work_items WHERE id=? AND project_id IS NOT NULL', (turn,)).fetchone()


def result(text, kind='', how=''):
    """What finished work amounts to, as it is stored, or None when the agent said nothing about it."""
    summary, how = board.whole_line(text, SUMMARY_MAX), (how or '').strip()[:HOW_MAX]
    if not (summary or how):
        return None
    return json.dumps({'kind': kind if kind in KINDS else None, 'summary': summary, 'how': how}, ensure_ascii=False)


def stored(raw):
    """:func:`result` read back: ``{kind, summary, how}``, or None."""
    try:
        held = json.loads(raw or 'null')
    except ValueError:
        return None
    return held if isinstance(held, dict) else None


def reviewable(row, loose=()):
    """Whether a card's result is delivered to the person, rather than made with them in their own chat."""
    return row['id'] != row['session_id'] or row['session_id'] in loose


# --- the items ----------------------------------------------------------------------------------------

class Asks:
    """What one read of the feed needs beside its rows: handoffs, assignments, and the cards' own marks."""

    def __init__(self):
        self.handoffs, self.loose, self.cards, self.artifacts = {}, {}, {}, {}

    def load(self, db, principal, same_owner, cards, now, since=None):
        rows = db.execute('SELECT * FROM work_items WHERE created_at>=? OR (project_id IS NULL AND reviewed_at IS NULL)',
                          (now - 30 * 24 * 3600 if since is None else since,)).fetchall()
        for row in rows:
            if same_owner(row['owner'], principal):
                (self.handoffs if row['project_id'] else self.loose)[row['id']] = row
        self.cards = {row['session_id'] or 'card:' + row['id']: row for row in cards}
        for row in db.execute('SELECT session_id,title,path FROM artifacts ORDER BY created_at DESC LIMIT 400'):
            self.artifacts.setdefault(row['session_id'], []).append(row)

    def unseen(self, key):
        """Whether the finished row *key* still waits for the person to look at it."""
        if card := self.cards.get(key):
            return card['reviewed_at'] is None and reviewable(card, self.loose)
        return key in self.loose and self.loose[key]['reviewed_at'] is None

    def asked(self, key):
        card = self.cards.get(key)
        return self.loose.get(key) or (self.handoffs.get(card['request']) if card else None)

    def result(self, key):
        held = self.cards.get(key) or self.loose.get(key)
        return stored(held['result']) if held else None


def _delivered(asks, row):
    """What a finished part leaves to open: its pull request and the newest things its thread made."""
    found, sid = [], row['session_id']
    review = row['review']
    card = asks.cards.get(row['key'])
    pr = json.loads(card['pr']) if card and card['pr'] else None
    if pr and pr.get('url'):
        found.append({'kind': 'pr', 'target': pr['url'][:1024], 'label': f"PR #{pr.get('number')}", 'session_id': sid})
    elif review:
        found.append({**review, 'session_id': sid})
    for made in asks.artifacts.get(sid, ())[:3]:
        if len(made['path']) <= 1024:
            found.append({'kind': 'artifact', 'target': made['path'], 'label': made['title'][:120], 'session_id': sid})
    return found


def _state(asks, row):
    return 'review' if row['state'] == 'done' and (
        asks.unseen(row['key']) or (row['ask'] or {}).get('kind') == 'merge') else row['state']


_URGENT = {state: index for index, (state, _) in enumerate(STATES)}


def _item(asks, projects, identity, rows):
    """One ask from its rows, its most urgent and newest part first in line for the words."""
    states = {row['key']: _state(asks, row) for row in rows}
    rows = sorted(rows, key=lambda row: (row['since'], row['key']))
    lead = min(rows, key=lambda row: (_URGENT[states[row['key']]], -row['since']))
    state = states[lead['key']]
    goal = lead['goal'] if identity.startswith('goal:') else None
    ask = next((found for row in rows if (found := asks.asked(row['key']))), None)
    finished = [row for row in rows if row['state'] == 'done']
    results = [found for row in finished if (found := asks.result(row['key']))]
    told = next((found for found in reversed(results) if found.get('summary')), None)
    line, kind = lead['line'], lead['line_kind']
    if state in {'review', 'done'} and told:
        line, kind = told['summary'], 'summary'
    pid = lead['project_id']
    return {
        'id': identity, 'title': (goal or lead['title'])[:120], 'project_id': pid, 'project_name': projects.get(pid),
        'state': state, 'line': line, 'line_kind': kind, 'since': lead['since'], 'lead': lead['key'],
        'session_id': lead['session_id'], 'asked': ask['asked'] if ask else None,
        'asked_at': float(ask['created_at']) if ask else None,
        'parts': [{'state': states[row['key']], 'row': row} for row in rows],
        'kind': next((found['kind'] for found in reversed(results) if found.get('kind')), None),
        'how': '\n'.join(dict.fromkeys(found['how'] for found in results if found.get('how')))[:HOW_MAX * 2],
        'delivered': [made for row in finished for made in _delivered(asks, row)][:8] if state in {'review', 'done'} else []}


def unstarted(store, asks, now):
    """``(ask, turn, waiting)`` of each handoff whose Project Manager has not started a thread for it yet."""
    started = {row['request'] for row in asks.cards.values()}
    for ask in asks.handoffs.values():
        if ask['id'] in started or ask['reviewed_at'] is not None or ask['created_at'] < now - _PLANNING:
            continue
        turn, waiting = latest_attempt(store, next(iter(store.admissions.match(
            request_id=ask['id'], session_id=ask['session_id'])), None))
        if turn is None or turn.status == 'terminal' and turn.outcome == 'completed' and not waiting:
            continue  # answered in words, which the main agent relays
        yield ask, turn, waiting


def _planning(store, asks, executing, agents, now):
    for ask, turn, waiting in unstarted(store, asks, now):
        agent = agents.get(ask['session_id']) or 'Its Project Manager'
        if turn.status == 'terminal' and not waiting:
            line, state, kind = f'{agent} stopped before starting this. Ask again, or open the chat.', 'needs_you', 'ask'
        else:
            busy = ask['session_id'] in executing and turn.status != 'queued'
            line, state, kind = f"{agent} is {'working out the plan' if busy else 'about to start'}", 'running', 'status'
        yield {'id': 'ask:' + ask['id'], 'title': ask['title'][:120], 'project_id': ask['project_id'], 'state': state,
               'line': line, 'line_kind': kind, 'since': float(ask['created_at']), 'lead': None,
               'session_id': ask['session_id'], 'asked': ask['asked'], 'asked_at': float(ask['created_at']), 'parts': [],
               'kind': None, 'how': '', 'delivered': []}


def headline(items):
    """The whole list in one sentence, the same on every screen."""
    count = {state: sum(item['state'] == state for item in items) for state, _ in STATES}
    said = [f"{count[state]} {words}" for state, words in (
        ('needs_you', 'needs you' if count['needs_you'] == 1 else 'need you'), ('running', 'in progress'),
        ('review', 'ready to review')) if count[state]]
    return ' · '.join(said) or 'Nothing in progress'


def items(reader, rows, agents):
    """Every ask, most urgent state first and newest first inside one. *rows* are the feed's."""
    asks, grouped = reader.work, {}
    for row in rows:
        if row['kind'] == 'manager' and row['state'] != 'needs_you':
            continue  # a manager is who is on it, never the work
        goal = f"goal:{row['project_id']}:{row['goal']}" if row['goal'] and row['project_id'] else row['key']
        grouped.setdefault(goal, []).append(row)
    found = [_item(asks, reader.projects, identity, members) for identity, members in grouped.items()]
    for item in _planning(reader.store, asks, reader.authority.executing, agents, reader.now):
        item['project_name'] = reader.projects.get(item['project_id'])
        found.append(item)
    found.sort(key=lambda item: (_URGENT[item['state']], -item['since'], item['id']))
    done = [item for item in found if item['state'] == 'done'][:DONE_MAX]
    return [item for item in found if item['state'] != 'done'][:ITEMS_MAX] + done


# --- the person's review ------------------------------------------------------------------------------

def _mark(store, principal, marked):
    """Say the person has seen *marked*, ``{item id: [row, ...]}``. Work with an open pull request stays."""
    from gateway.owner_identity import same_owner
    at, count = board.now(), 0
    with _database(store) as db, write_txn(db):
        for identity, rows in marked.items():
            seen = 0
            for row in rows:
                card = row['card']
                if card:
                    held = board.get(db, card['project_id'], card['id'])
                    if held['status'] == 'done' and same_owner(held['owner'], principal):
                        seen += db.execute('UPDATE project_cards SET reviewed_at=? WHERE project_id=? AND id=?',
                                           (at, card['project_id'], card['id'])).rowcount
                seen += db.execute('UPDATE work_items SET reviewed_at=? WHERE id=? AND reviewed_at IS NULL',
                                   (at, row['key'])).rowcount
            if identity.startswith('ask:'):
                seen += db.execute('UPDATE work_items SET reviewed_at=? WHERE id=?',
                                   (at, identity.removeprefix('ask:'))).rowcount
            count += bool(seen)
    return count


async def review(authority, principal, identities):
    """Move each named item's finished parts from Ready for Review to Done. Repeating it is safe."""
    from gateway.session_home_attention import _bump, _next_snapshot
    from gateway.session_persistence import authority_persistence
    found = {item['id']: [part['row'] for part in item['parts'] if part['state'] == 'review']
             for item in (await _next_snapshot(authority, principal))['work'] if item['id'] in identities}
    count = await tracked_write(authority, partial(_mark, authority_persistence(authority), principal, found)) if found else 0
    _bump(authority)
    return count


async def review_rpc(connection, ref, params):
    from gateway.session_home_attention import _authorize
    ids = params.get('ids')
    if (set(params) - {'ids', 'profile'} or not isinstance(ids, list) or not 0 < len(ids) <= ITEMS_MAX
            or not all(isinstance(item, str) and 0 < len(item) <= 400 for item in ids)):
        raise AuthorityRefusal('invalid_params', field='ids')
    authority, actor = _authorize(connection)
    return {'reviewed': await review(authority, actor.subject, set(ids))}
