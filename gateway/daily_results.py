"""``results.days``: finished work grouped by local day and project.

Done project cards (dismissed ones and archived chats included) are results. Any other chat is only a
candidate until the day's one small-model call (``agent/day_summary.py``) says something came of it. That
call runs in the background after a read asked for the day; the read never waits for it. What it wrote is
kept in the profile's ``projects.db`` with a fingerprint of the candidates it saw.

Days before the profile's ``results.summaries_since`` never cost a model call. They still list their chats."""
import asyncio
from dataclasses import dataclass, field
from datetime import date, datetime, timedelta
import hashlib
import json
import logging
import time

from pydantic import ValidationError

from agent import day_summary
from gateway import project_board_sessions as sessions
from gateway.agent_identity import agents_for
from gateway.daily_asks import Book
from gateway.owner_identity import same_owner
from gateway.runtime_bootstrap import _PURPOSE_CAPABILITIES
from gateway.session_authorities import async_owner_scope, require_serving
from gateway.session_contract import SessionRef
from gateway.session_persistence import authority_persistence
from hermes_cli.config import load_config_readonly
from hermes_cli.config_backend import ConfigBackendUnavailable
from hermes_cli.sqlite_util import write_txn
from hermes_time import get_timezone
from persistence.authority.vocabulary import HOME_SESSION_KEY
from persistence.core.errors import AuthorityRefusal
from tui_gateway.contracts.daily_results import ResultsDaysParams

logger = logging.getLogger(__name__)
_PAGE_DAYS = 7
_REPLY_CHARS = 500
# Today changes with every finished chat: write it again at most this often.
_TODAY_SECONDS = 15 * 60
_RETRY_SECONDS = 10 * 60


@dataclass
class Candidate:
    session_id: str
    at: float
    title: str
    project: tuple[str, str] | None  # (id, name)
    done: bool  # a done project card: a result without being judged
    segment: str = ''
    pr: int | None = None
    reply: str = ''


@dataclass
class Day:
    day: date
    candidates: list[Candidate]
    items: list[dict] = field(default_factory=list)
    fingerprint: str = ''
    stored: dict | None = None
    closed: bool = False  # before ``results.summaries_since``: never written (again)


def handlers(connection):
    return {'results.days': lambda ref, params: _days(connection, params)}


def _name_agents(authority, days):
    results = [result for day in days for project in day['projects'] for result in project['results']]
    agents = agents_for(authority, [result['session_id'] for result in results])
    for result in results:
        result['agent_name'] = agents.get(result['session_id'])


async def _days(connection, params):
    actor, authority = connection.actor, connection.authority
    require_serving(authority)
    if actor.profile_id != authority.profile_id:
        raise AuthorityRefusal('profile_mismatch')
    if not _PURPOSE_CAPABILITIES['interactive'] <= actor.capabilities:
        raise AuthorityRefusal('permission_denied')
    try:
        request = ResultsDaysParams.model_validate(params, strict=True)
        before = date.fromisoformat(request.before) if request.before is not None else None
    except ValidationError as exc:
        raise AuthorityRefusal('invalid_params', field=str(exc.errors()[0]['loc'][0])) from exc
    except ValueError as exc:
        raise AuthorityRefusal('invalid_params', field='before') from exc
    today = datetime.now(get_timezone()).date()
    book = await asyncio.to_thread(Book, authority, actor.subject) if request.work else None
    days, more = await asyncio.to_thread(_page, authority, actor, before, book)
    shown = [_shown(day, today, _refresh(authority, actor.subject, day, today)) for day in days]
    await asyncio.to_thread(_name_agents, authority, shown)
    if book:
        _by_ask(book, shown)
    return {'days': [day for day in shown if day['projects'] or day['pending'] or day.get('open')],
            'next': days[-1].day.isoformat() if more else None}


def _by_ask(book, shown):
    """Each day as asks: what shipped, and what was asked that day and is still open."""
    made = {day.isoformat(): asks for day, asks in book.days(get_timezone()).items()}
    for day in shown:
        asked = made.get(day['day'], [])
        for project in day['projects']:
            project['asks'] = book.shipped(project.pop('results'))
            project['results'] = []
        day['open'] = book.still_open(asked)
        day['asked'], day['shipped'] = len(asked), sum(len(project['asks']) for project in day['projects'])


def _summaries_since():
    """The first local day the model may write. A value nobody can read allows none: it was set to save calls."""
    try:
        results = load_config_readonly().get('results')
    except ConfigBackendUnavailable:
        return date.max
    value = results.get('summaries_since') if isinstance(results, dict) else None
    if value is None or value == '':
        return date.min
    try:
        return date.fromisoformat(str(value).strip())  # unquoted YAML dates arrive as ``date``
    except ValueError:
        logger.warning('results.summaries_since is not a YYYY-MM-DD date: %r. No daily summaries are written.', value)
        return date.max


# ── candidates ────────────────────────────────────────────────────────────────


def _local_day(at):
    return datetime.fromtimestamp(at, get_timezone()).date()


def _readable(authority, actor, row):
    """The board's rule for a card (``project_board_rpc._list``)."""
    if 'session:operator' in actor.capabilities:
        return True
    if not same_owner(row['owner'], actor.subject):
        return False
    try:
        authority.authorize(actor, SessionRef(authority.profile_id, row['session_id']), 'session:read')
    except AuthorityRefusal as exc:
        if exc.reason not in {'permission_denied', 'not_found'}:
            raise
        return exc.reason == 'not_found'  # a chat this owner has not restored since it started
    return True


def _cards(authority, actor):
    """``(done cards, {session id: status} of every card)``."""
    with sessions.database(authority) as db:
        rows = db.execute('SELECT c.*, p.name AS project_name FROM project_cards c JOIN projects p ON p.id=c.project_id '
                          'WHERE c.session_id IS NOT NULL').fetchall()
    done = [Candidate(row['session_id'], row['moved_at'], row['title'], (row['project_id'], row['project_name']), True,
                      pr=json.loads(row['pr'])['number'] if row['pr'] else None)
            for row in rows if row['status'] == 'done' and row['moved_at'] and _readable(authority, actor, row)]
    return done, {row['session_id']: row['status'] for row in rows}


def _chats(authority, actor, carded):
    """Every other chat the caller's own chat list offers, archived ones included, latest first."""
    from gateway.session_assist import decorate_rows
    from gateway.session_listing import stored_picker_sessions
    home = authority_persistence(authority).state_meta.get(HOME_SESSION_KEY)
    cursor = None
    while True:
        page = stored_picker_sessions(authority, actor, limit=200, picker=True, chats_only=True,
                                      archived='include', cursor=cursor)
        for row in decorate_rows(authority, page['sessions']):
            sid, at = row['session_id'], row.get('last_active_at')
            if not at or row['running'] or home in {sid, row['resolved_id']} or row['source'] == 'webhook':
                continue
            # A card still on the board is unfinished work, unless its chat was put away.
            if sid in carded and not (carded[sid] == 'needs_you' and row['archived']):
                continue
            project = row.get('project')
            yield Candidate(sid, at, row['title'], (project['id'], project['name']) if project else None, False)
        cursor = page['next_cursor']
        if cursor is None:
            return


def _page(authority, actor, before, book=None):
    """``(the next days with finished work, whether older ones exist)``, newest first."""
    done, carded = _cards(authority, actor)
    # A day whose asks are all still open has nothing finished, and is a day all the same.
    found = {day: [] for day, asks in book.days(get_timezone()).items() if book.still_open(asks)} if book else {}
    for card in done:
        found.setdefault(_local_day(card.at), []).append(card)
    if before is not None:
        found = {day: cards for day, cards in found.items() if day < before}
    for chat in _chats(authority, actor, carded):
        day = _local_day(chat.at)
        if before is not None and day >= before:
            continue
        if sum(known > day for known in found) >= _PAGE_DAYS:
            found.setdefault(day, [])  # chats arrive latest first: the rest are past the page
            break
        found.setdefault(day, []).append(chat)
    newest = sorted(found, reverse=True)
    since = _summaries_since()
    days = [Day(day, sorted(found[day], key=lambda c: c.at, reverse=True), closed=day < since)
            for day in newest[:_PAGE_DAYS]]
    _fill(authority, actor, days)
    return days, len(newest) > _PAGE_DAYS


def _failed(store, sid):
    latest = store.admissions.latest_admission(session_id=sid, payload_marker='text')
    if latest is None:
        return False
    return latest.status != 'terminal' or latest.outcome != 'completed' or bool(sessions._settled(store, latest).get('failed'))


def _fill(authority, actor, days):
    """Read the replies, drop what did not finish, and load what was already written for each day."""
    store = authority_persistence(authority)
    ids = [c.session_id for day in days for c in day.candidates]
    segments = store.lineage.current_segments(ids) if ids else {}
    for day in days:
        kept = []
        for candidate in day.candidates:
            candidate.segment = segments.get(candidate.session_id, candidate.session_id)
            if candidate.done:
                record = store.sessions.get(candidate.segment)
                if record is None:
                    continue  # the chat was deleted
                candidate.title = (record.title or '').strip() or candidate.title
            elif _failed(store, candidate.session_id):
                continue
            kept.append(candidate)
        latest = store.sessions.latest_messages([c.segment for c in kept]) if kept else {}
        for candidate in kept:
            role, text = latest.get(candidate.segment) or ('', '')
            candidate.reply = text[:_REPLY_CHARS] if role == 'assistant' else ''
        day.candidates = [c for c in kept if c.done or c.reply]
        judged = sorted(day.candidates, key=lambda c: not c.done)[:day_summary.MAX_CANDIDATES]
        day.items = [{'id': c.session_id, 'title': c.title[:120], 'reply': c.reply,
                      **({'project': c.project[1]} if c.project else {}), **({'pr': c.pr} if c.pr else {})}
                     for c in judged]
        # Order does not matter: a chat that moved within its day has nothing new to say.
        identity = [day_summary.VERSION, sorted(day.items, key=lambda item: item['id'])]
        day.fingerprint = hashlib.sha256(json.dumps(identity, sort_keys=True).encode()).hexdigest()
    with sessions.database(authority) as db:
        for day in days:
            row = db.execute('SELECT * FROM daily_results WHERE owner=? AND day=?',
                             (actor.subject, day.day.isoformat())).fetchone()
            day.stored = {**dict(row), 'judged': json.loads(row['judged'])} if row else None


# ── the day's summary ─────────────────────────────────────────────────────────


def _refresh(authority, owner, day, today):
    """Have *day* written in the background when it changed: ``(pending, stored summary still holds)``."""
    if day.closed:
        return False, True
    if not day.items:
        return False, False
    if day.stored and day.stored['fingerprint'] == day.fingerprint:
        return False, True
    if day.stored and day.day == today and time.time() - day.stored['generated_at'] < _TODAY_SECONDS:
        return False, True
    tasks = authority.__dict__.setdefault('_daily_results_tasks', {})
    failed = authority.__dict__.setdefault('_daily_results_failed', {})
    key = (owner, day.day.isoformat())
    if key not in tasks:
        if key in failed and time.monotonic() - failed[key] < _RETRY_SECONDS:
            return False, False
        task = tasks[key] = asyncio.create_task(_write(authority, key, day, failed))
        task.add_done_callback(lambda _: tasks.pop(key, None))
    return True, True


async def _write(authority, key, day, failed):
    lock = authority.__dict__.setdefault('_daily_results_lock', asyncio.Lock())
    try:
        async with async_owner_scope(authority), lock:  # one day at a time
            if authority.retiring:
                return
            # Short ids: the model copies them back, and a session id says nothing to it.
            ids = {f'r{index}': item['id'] for index, item in enumerate(day.items, 1)}
            items = [{**item, 'id': short} for short, item in zip(ids, day.items)]
            summary, judged = await asyncio.to_thread(day_summary.summarize, items)
            await asyncio.to_thread(_store, authority, key, day.fingerprint, summary,
                                    {ids[short]: outcome for short, outcome in judged.items()})
            failed.pop(key, None)
    except Exception:  # health: allow BLE001 -- the day keeps its done cards and shows no summary
        failed[key] = time.monotonic()
        logger.warning('Daily results summary failed for %s', key[1], exc_info=True)


def _store(authority, key, fingerprint, summary, judged):
    with sessions.database(authority) as db, write_txn(db):
        db.execute('INSERT OR REPLACE INTO daily_results(owner,day,fingerprint,summary,judged,generated_at) '
                   'VALUES(?,?,?,?,?,?)', (*key, fingerprint, summary, json.dumps(judged), int(time.time())))


def day_label(day, today):
    if day == today:
        return 'Today'
    if day == today - timedelta(days=1):
        return 'Yesterday'
    return f'{day:%A, %B} {day.day}'


def _shown(day, today, state):
    from gateway.session_home_dispatch import recap
    pending, holds = state
    judged = day.stored['judged'] if day.stored else {}
    groups = {}
    for candidate in day.candidates:
        outcome = judged.get(candidate.session_id)
        unjudged = candidate.session_id not in judged
        if outcome is None and not candidate.done and not (day.closed and unjudged):
            continue  # noise, or not judged yet
        groups.setdefault(candidate.project, []).append({
            'session_id': candidate.session_id, 'title': candidate.title or 'Untitled',
            'outcome': outcome or recap(candidate.reply) or '', 'pr': candidate.pr})
    # Projects by their latest result; chats outside projects last.
    projects = [{'id': project[0] if project else None, 'name': project[1] if project else 'Other', 'results': results}
                for project, results in sorted(groups.items(), key=lambda group: group[0] is None)]
    return {'day': day.day.isoformat(), 'label': day_label(day.day, today), 'pending': pending, 'projects': projects,
            'summary': day.stored['summary'] if day.stored and holds and projects else ''}
