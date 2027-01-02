"""Project membership and board projections of canonical admissions and pending controls."""
import asyncio
from dataclasses import replace
from functools import partial
import json
import logging
import re
import time
import uuid
import weakref
from pathlib import Path

from gateway import asks, work
from gateway.agent_identity import agent_name, agent_note, assign_agent
from gateway.ask_reading import UNWORDED, closing_ask
from gateway.project_board_leftovers import leftovers
from gateway.response_filters import is_intentional_silence_response
from gateway.session_pending_work import will_wake
from gateway.session_persistence import authority_persistence
from gateway.session_restart_resume import dropped, input_seq, is_waiting, marker
from gateway.session_subscriptions import ThreadRoutingClass
from gateway.session_waiting import attach, missed, subject
from hermes_cli import project_board as board, project_pull_request, projects_db
from hermes_cli.github_pr_preview import PrPreviewError
from hermes_cli.sqlite_util import write_txn
from persistence.conversation.messages import TranscriptRead, TranscriptView
from persistence.core.errors import AuthorityRefusal
from persistence.core.identity import MessageId

logger = logging.getLogger(__name__)


def creation_policy(policy, eligible):
    # Owner-written in the creation receipt. Replaying a pre-board receipt never sets this flag.
    if eligible and policy.source in {'cli', 'tui', 'gui', 'acp', 'desktop'}:
        return replace(policy, config_json=json.dumps({**json.loads(policy.config_json), '_project_board_chat': True}))
    return policy


def database(authority):
    return projects_db.connect_closing(Path(authority_persistence(authority).scope.profile_dir) / 'projects.db')


async def create_task_chat(authority, actor, request_id, project, *, client_local=False, desktop_local=False,
                           model=None, brief=None, routing_class: ThreadRoutingClass | None = None, effort=None):
    """Create a native task chat without attaching the caller as a viewer. Its agent gets a name to be reached by."""
    from gateway.session_assist import record_thread_route
    from gateway.session_local import _authorize_local_create, commit_local_session, stage_local_session
    from gateway.session_local_recovery import restore_local_session
    from gateway.session_runtime_workers import tracked_write
    from gateway.session_subscriptions import agent_thread_creation, task_model_params, warm_desktop_route, warm_thread_route
    from persistence.authority.bindings import local_session_id

    params = dict(source='gui', request_id=request_id)
    # Recognize older agent callers too. The manual board RPC is not an agent transport.
    delegated = brief is not None or actor.transport_id in {'project_manager', 'home-dispatch'}
    if model:
        params.update(await asyncio.to_thread(task_model_params, authority, model, delegated=delegated))
    if project is not None:
        params['project_id'] = project.id
        if project.primary_path:
            params.update(cwd=project.primary_path, cwd_explicit=True)
    if not delegated:
        await asyncio.to_thread(warm_desktop_route, params)
        staged = stage_local_session(authority, actor, params, client_local=client_local,
                                     desktop_local=desktop_local, project_chat=True)
    else:
        _authorize_local_create(authority, actor, params)
        authority._require_admission_open()
        if isinstance(request_id, str) and 0 < len(request_id) <= 256:
            sid = local_session_id(authority.profile_id, actor.subject, request_id)
            if authority_persistence(authority).sessions.get(sid) is None:
                await asyncio.to_thread(warm_thread_route)
        # No await in the scope; exact retries bypass selection in stage_local_session.
        with agent_thread_creation(brief or '', routing_class, effort):
            staged = stage_local_session(authority, actor, params, client_local=client_local,
                                         desktop_local=desktop_local, project_chat=True)
    if isinstance(staged, dict):
        await tracked_write(authority, partial(commit_local_session, authority_persistence(authority),
                                               epoch=authority.epoch, receipt=staged))
        staged = restore_local_session(authority, staged['session_id'])
    if delegated:
        await tracked_write(authority, partial(record_thread_route, authority, staged.session_id))
    await tracked_write(authority, partial(assign_agent, authority, staged.session_id))
    return staged


def named_card(authority, card, *, agent=True):
    """Project the current session name, its agent (and, In Progress, its latest step) without changing
    the saved task or its revision. ``agent=False`` leaves the agent to a caller that reads them in one go."""
    if agent and card['session_id'] and (name := agent_name(authority, card['session_id'])):
        card = dict(card, agent_name=name)
    if card['session_id'] and card['status'] != 'todo':
        store = authority_persistence(authority).sessions
        title = store.get_title(card['session_id'])
        if title and title.strip():
            source = store.get_title_source(card['session_id'])
            card = dict(card, title=title, title_source=source.value if source else None)
    if card['session_id'] and card['status'] == 'running':
        try:
            activity = latest_action(authority, card['session_id'])
        except Exception:  # health: allow BLE001 -- a card never fails over its activity line
            logger.debug('board activity read failed for %s', card['session_id'], exc_info=True)
            activity = None
        if activity:
            card = dict(card, activity=activity)
    if card['session_id'] and card['status'] == 'needs_you':
        card = attach(authority, card, card['session_id'])
    return card


_ACTIVITY_TAIL = 12  # transcript rows read for an In Progress card's latest step
_ACTIVITY_CHARS = 120
_ACTIVITY_KEYS = ('command', 'path', 'file_path', 'query', 'url', 'pattern', 'goal', 'name', 'action')


def _step(name, arguments):
    """``Tool · its leading argument``: one line of what the chat just did."""
    label = (name or 'tool').replace('_', ' ')
    try:
        args = json.loads(arguments) if isinstance(arguments, str) else (arguments or {})
    except ValueError:
        args = {}
    lead = next((str(args[key]) for key in _ACTIVITY_KEYS if isinstance(args, dict) and args.get(key)), '')
    lead = ' '.join(lead.split())
    line = f'{label} · {lead}' if lead else label
    return line if len(line) <= _ACTIVITY_CHARS else line[:_ACTIVITY_CHARS - 1] + '…'


def latest_action(authority, sid):
    """The chat's most recent tool step from a bounded transcript tail, else its latest reply line."""
    rows = authority_persistence(authority).messages.read_transcript(
        sid, TranscriptRead(limit=_ACTIVITY_TAIL, latest=True, include_lineage=True))
    for message in reversed(rows):
        if message.role == 'assistant' and message.tool_calls:
            calls = list(_calls(message.tool_calls).values())
            if calls:
                return _step(*calls[-1])
        if message.role == 'assistant' and (reply := _text(message.content).strip()):
            return ' '.join(reply.splitlines()[0].split())[:_ACTIVITY_CHARS]
        if message.role == 'tool' and message.tool_name:
            return _step(message.tool_name, '{}')
        if message.role == 'user':
            return None  # the turn has not taken a step yet
    return None


def recover_routing(authority):
    """An owner lost during triage may already have admitted the turn. Never submit it twice."""
    store = authority_persistence(authority)
    if not (Path(store.scope.profile_dir) / 'projects.db').is_file():
        return
    with database(authority) as db, write_txn(db):
        for row in db.execute("SELECT * FROM project_cards WHERE status='triage'").fetchall():
            admissions = store.admissions.list(session_id=row['session_id'], pending_only=False) if row['session_id'] else ()
            if any(a.request_id == row['attempt'] for a in admissions):
                board.update(db, row, status='running', detail=None)
            else:
                board.update(db, row, status='needs_you', detail='A restart stopped this task before it began. Retry it, or move it back to To Do.')


def paused(authority, sid, *, routing=False, pending=None):
    path = Path(authority_persistence(authority).scope.profile_dir) / 'projects.db'
    if not path.is_file():
        return False
    with projects_db.connect_closing(path) as db:
        row = db.execute("SELECT status, attempt, pr FROM project_cards WHERE session_id=?",
                         (sid,)).fetchone()
        if row is None:
            return False
        if row['status'] not in {'todo', 'triage'}:
            head = next((item for item in pending or () if item['status'] == 'queued'), None)
            if head is not None and not _machinery_payload(head['payload']):
                # Recovery may claim an input committed just before its owner's projection write. A
                # background notification is not new work: the merged pull request still decides.
                _retire_if_terminal(db, sid, row['pr'])
            return False
        if row['status'] == 'todo' or routing:
            return True
        # During triage a recovered FIFO may run once the new routing attempt actually committed.
        return pending is not None and all(item['request_id'] != row['attempt'] for item in pending)


def shelved_sessions(home):
    path = home / 'projects.db'
    if not path.is_file():
        return set()
    with projects_db.connect_closing(path) as db:
        return {r[0] for r in db.execute("SELECT session_id FROM project_cards WHERE status='todo' AND session_id IS NOT NULL")}


def visible_rows(home, rows):
    hidden = shelved_sessions(home)
    return [r for r in rows if hidden.isdisjoint((r.get('id'), r.get('session_id'), r.get('resolved_id')))]


def detach_home_cards(authority, lineage):
    """Keep previously linked work as standalone cards in its original projects."""
    home = Path(authority_persistence(authority).scope.profile_dir)
    if not (home / 'projects.db').is_file():
        return
    with database(authority) as db, write_txn(db):
        rows = db.execute("SELECT * FROM project_cards WHERE session_id IN (SELECT value FROM json_each(?))",
                          (json.dumps(lineage),)).fetchall()
        for row in rows:
            board.update(db, row, session_id=None, status='todo', pr=None, model=None, attempt=None,
                         prior_seq=0, detail=None, create_key=uuid.uuid4().hex)


def sync_membership(authority, sid, text=''):
    """Called on new GUI creation, membership change and submission. Never enumerate old sessions."""
    from gateway.session_assist import session_project
    store = authority_persistence(authority)
    if not (Path(store.scope.profile_dir) / 'projects.db').is_file():
        return
    from gateway.session_policy import policy_for_source
    live = authority.sessions.get(sid)
    policy = policy_for_source(authority.runner, live.source) if live and live.source else None
    if policy is None or not json.loads(policy.config_json).get('_project_board_chat'):
        return
    project = session_project(authority, sid)
    with database(authority) as db, write_txn(db):
        from gateway.session_home import is_home
        from gateway.session_project_manager import is_project_manager
        if is_home(store, sid):
            return  # Home's binder detaches any pre-existing card under this same database lock.
        if is_project_manager(store, sid):
            return
        row = db.execute('SELECT * FROM project_cards WHERE session_id=?', (sid,)).fetchone()
        if not project:
            if row and row['status'] != 'todo':
                db.execute('DELETE FROM project_cards WHERE session_id=?', (sid,))
            return
        pid = project['id']
        if row is None:
            if not text:
                historical = store.admissions.latest_admission(session_id=sid, payload_marker='text')
                if historical:
                    from hermes_cli import session_assist_db
                    original = session_assist_db.submission(store.scope.profile_dir, sid, historical.request_id)
                    text = original['original_text'] if original else historical.payload['text']
            at = board.now()
            db.execute("""INSERT INTO project_cards(project_id,id,owner,session_id,body,title,status,created_at,moved_at)
                          VALUES(?,?,?,?,?,?,?,?,?)""",
                       (pid, sid, live.source.user_id, sid, text, board.title(text), 'running' if text else 'done', at, at))
        else:
            changes = {'body': text, 'title': board.title(text)} if text and not row['body'] and row['status'] != 'todo' else {}
            if text:
                # A dismissed chat that gets a new message is live work again.
                changes['dismissed_at'] = None
                if row['status'] == 'done':
                    changes['status'] = 'running'
            board.update(db, row, project_id=pid, **changes)


def retire_terminal_link(authority, sid):
    """A newly admitted chat turn can link its own PR. An exact admission replay keeps its link."""
    if not (Path(authority_persistence(authority).scope.profile_dir) / 'projects.db').is_file():
        return
    with database(authority) as db:
        row = db.execute('SELECT pr FROM project_cards WHERE session_id=? AND pr IS NOT NULL', (sid,)).fetchone()
        if row:
            _retire_if_terminal(db, sid, row['pr'])


def _retire_if_terminal(db, sid, value):
    if value and project_pull_request.terminal_link(value):
        with write_txn(db):
            db.execute('UPDATE project_cards SET pr=NULL, revision=revision+1 WHERE session_id=? AND pr=?',
                       (sid, value))


def project_guidance(authority, sid):
    """Repo policy belongs on the current user turn, including regular chats and queued replies."""
    from gateway.session_assist import session_project
    home = Path(authority_persistence(authority).scope.profile_dir)
    if not (home / 'projects.db').exists():
        return ''
    project = session_project(authority, sid)
    if not project:  # one of Home's assignments outside projects
        return agent_note(agent_name(authority, sid))
    with database(authority) as db:
        on_board = db.execute("SELECT 1 FROM project_cards WHERE session_id=? AND status!='todo'",
                              (sid,)).fetchone() is not None
        config = board.settings(db, project['id'])
        detected = ''
        if config['repo'] and not config['quick_check']:
            found = projects_db.get_project(db, project['id'])
            root = found and (found.primary_path or next(
                (f.path for f in found.folders if f.is_primary), found.folders[0].path if found.folders else None))
            detected = board.detected_quick_check(root)
        policy = board.guidance(config, on_board, detected)
    return '\n'.join(filter(None, (agent_note(agent_name(authority, sid)), policy)))


def complete_from_agent(authority, sid, result=None):
    """``desktop_project complete``: the running turn declares its board task finished, and what came of it
    (*result*, ``work.result``). One of the main agent's assignments outside projects only leaves its result.

    The declaration covers the turn that made it; a later user turn clears it (see
    ``_declared``). A machinery turn (a background notification) does not. Work that still waits on an
    answer is not finished: the ask is settled first, with what was found."""
    store = authority_persistence(authority)
    running = next((a for a in store.admissions.list(session_id=sid) if a.status == 'started'), None)
    turn = running or store.admissions.latest_admission(session_id=sid, payload_marker='text')
    ask = asks.open_for(store, sid)
    if ask and turn and (ask['seq'] >= turn.seq or _machinery(turn)):
        raise ValueError(f'This task still has an open ask ({ask["id"]}): {ask["message"] or ask["text"]} '
                         'If it was answered or done, call settle with that id and what you checked, then complete. '
                         'If not, end your turn; the answer arrives as its own turn.')
    with database(authority) as db:
        card = db.execute("SELECT project_id FROM project_cards WHERE session_id=? AND status!='todo'",
                          (sid,)).fetchone()
        base_branch = board.settings(db, card['project_id'])['base_branch'] if card else None
    if card and (left := leftovers(store, sid, base_branch)):
        raise ValueError('This task still has work that would be left behind: ' + '; '.join(left) + '. '
                         'Commit, push and merge it, or park it with a reason: '
                         'git config branch.<name>.parked "<reason>" (a detached worktree needs a branch '
                         'first). Then complete again.')
    with database(authority) as db, write_txn(db):
        row = db.execute("SELECT * FROM project_cards WHERE session_id=? AND status!='todo'", (sid,)).fetchone()
        if row is None:
            if db.execute('UPDATE work_items SET result=? WHERE id=?', (result, sid)).rowcount:
                return
            raise ValueError('Only a project board task can be completed')
        board.update(db, row, completed_by='agent', completed_seq=turn.seq if turn else 0, result=result or row['result'])


def latest_turn_seq(authority, sid):
    if sid is None:
        return 0
    turn = authority_persistence(authority).admissions.latest_admission(session_id=sid, payload_marker='text')
    return turn.seq if turn else 0


def _machinery_payload(payload):
    return bool(payload.get('local_automation_v1') or payload.get('agent_message_v1')
                or marker(payload).get('wake') or (payload.get('native_text_v1') or {}).get('automation'))


def _machinery(admission):
    """A background notification, another agent's message or other automation wake, not something the user said."""
    return _machinery_payload(admission.payload)


def _silent(admission, result):
    """A completed turn that said nothing (housekeeping, or ``[SILENT]`` after a background
    notification). A failed, interrupted or unsettled turn always counts. A ``cancelled`` input never
    ran: it was withdrawn while queued, replaced, or folded into a later notification batch. A
    ``steered`` one ran inside the turn before it, whose reply answers both."""
    if admission.status == 'terminal' and admission.outcome in {'cancelled', 'steered'}:
        return True
    if admission.status != 'terminal' or admission.outcome != 'completed' or result.get('failed') or result.get('error'):
        return False
    response = result.get('final_response')
    return not (isinstance(response, str) and response.strip()) or is_intentional_silence_response(response)


# What the board reads of a settled turn, per store. The stored result also carries the turn's whole
# transcript, and every card is projected each second. Compaction and retirement keep these fields.
_REPLY_FIELDS = ('final_response', 'error', 'failed')
_REPLIES_HELD = 512
_replies = weakref.WeakKeyDictionary()


def _settled(store, admission):
    """The settled turn's ``_REPLY_FIELDS``, those it has; ``{}`` while nothing is stored."""
    held = _replies.setdefault(store, {})
    key = (admission.admission_id, admission.generation, admission.status, admission.outcome)
    if (reply := held.get(key)) is not None:
        return reply
    stored = store.admissions.settled_result(admission_id=admission.admission_id)
    if stored is None:
        return {}
    result = (stored.result or {}).get('result') or {}
    reply = {field: result[field] for field in _REPLY_FIELDS if field in result}
    if len(held) >= _REPLIES_HELD:
        held.clear()
    held[key] = reply
    return reply


def _substantive(store, sid, latest):
    """``(admission, result)`` of the newest settled turn that said something, else None.

    A silent turn leaves the card where its previous turn put it. The common case reads only the
    latest turn; the session's history is walked only when that turn was silent."""
    result = _settled(store, latest)
    if not _silent(latest, result):
        return latest, result
    for admission in reversed(store.admissions.list(session_id=sid, pending_only=False)):
        if admission.seq >= latest.seq or 'text' not in admission.payload:
            continue
        result = _settled(store, admission)
        if not _silent(admission, result):
            return admission, result
    return None


def reported_turn(store, sid, latest, *, asked=False):
    """The turn a notice about *latest* is about, so a wake that says nothing reports nothing again:
    the last one that said something or, with *asked*, the last one the user started."""
    if asked:
        return next((a for a in reversed(store.admissions.list(session_id=sid, pending_only=False))
                     if 'text' in a.payload and not _machinery(a)), latest)
    judged = _substantive(store, sid, latest) if latest.status == 'terminal' else None
    return judged[0] if judged else latest


def _declared(store, sid, row, latest):
    """Whether a declared completion still holds: no user turn was admitted after it."""
    if not row['completed_by']:
        return False
    covered = row['completed_seq'] or 0
    if latest is None or input_seq(latest) <= covered:
        return True
    if not _machinery(latest):
        return False
    return all(_machinery(a) for a in store.admissions.list(session_id=sid, pending_only=False)
               if input_seq(a) > covered and 'text' in a.payload)


_QUESTION_TAIL = 80  # transcript rows read to find what a finished turn ended on


def _text(content):
    if isinstance(content, str):
        return content
    if isinstance(content, list):
        return '\n'.join(str(part.get('text') or '') for part in content if isinstance(part, dict))
    return ''


def _calls(tool_calls):
    """``{call id: (tool name, raw arguments)}`` from a stored assistant row's ``tool_calls``."""
    if isinstance(tool_calls, str):
        try:
            tool_calls = json.loads(tool_calls)
        except ValueError:
            return {}
    found = {}
    for call in tool_calls if isinstance(tool_calls, list) else ():
        function = (call or {}).get('function') or {}
        arguments = function.get('arguments')
        found[call.get('id')] = (function.get('name') or '', arguments if isinstance(arguments, str)
                                 else json.dumps(arguments or {}))
    return found


# A prompt whose own words are gone. Nobody can answer these, so an agent has to word them.
_VAGUE = ('A question is waiting for you', 'Approval needed')


def _unanswered(name, arguments, content):
    """The question a timed-out or unanswered clarify or approval left with the user, else None."""
    text = _text(content)
    if name == 'clarify':
        try:
            reply = json.loads(text)
        except ValueError:
            return None
        if not isinstance(reply, dict):
            return None
        responses = [r for r in reply.get('responses') or () if isinstance(r, dict)]
        open_ = [r for r in responses if r.get('status') == 'unanswered']
        if open_ or reply.get('outcome') in {'timed_out', 'undelivered'}:
            return str((open_ or responses or [{}])[0].get('question') or _VAGUE[0])
        return None
    if 'timed out without user response' in text or 'approval was withdrawn before the user answered' in text:
        try:
            command = json.loads(arguments).get('command')
        except (ValueError, AttributeError):
            command = None
        return f'Approval needed: {command}' if command else _VAGUE[1]
    return None


def _waiting_ask(authority, sid, seq, reply=None):
    """What the last substantive turn ended waiting on, as ``ask_reading.closing_ask`` gives it: its final
    tool batch was a clarify or an approval the user never answered, or its reply asks for something.
    *reply* names that turn's answer when a later turn may already be writing to the transcript."""
    memo = getattr(authority, '_board_questions', None)
    if memo is None:
        memo = authority._board_questions = {}
    if (sid, seq) in memo:
        return memo[(sid, seq)]
    rows = authority_persistence(authority).messages.read_transcript(
        sid, TranscriptRead(limit=_QUESTION_TAIL, latest=True, include_lineage=True))
    turns, current = [], []
    for message in rows:
        if message.role == 'user' and current:
            turns.append(current)
            current = []
        current.append(message)
    turns.append(current)
    found = None
    for turn in reversed(turns):
        replies = [m for m in turn if m.role == 'assistant']
        final = _text(replies[-1].content) if replies else ''
        if not final.strip() or is_intentional_silence_response(final):
            continue  # a silent turn: the one before it is what the card shows
        if reply is not None and final.strip() != reply.strip():
            continue  # the turn running now
        batches = [index for index, m in enumerate(turn) if m.role == 'assistant' and m.tool_calls]
        if batches:
            calls = _calls(turn[batches[-1]].tool_calls)
            for message in turn[batches[-1] + 1:]:
                if message.role != 'tool':
                    continue
                name, arguments = calls.get(message.tool_call_id, (message.tool_name or '', '{}'))
                question = _unanswered(name or message.tool_name or '', arguments, message.content)
                if question:
                    question = ' '.join(question.split())
                    # An approval nobody answered reads as a statement, so it is a task rather than a question.
                    found = (('question' if question.endswith('?') else 'task', question, '', True)
                             if len(question) <= asks.TEXT_MAX and question not in _VAGUE else ('task', UNWORDED, '', False))
                    break
        found = found or closing_ask(final)
        break
    if len(memo) > 512:
        memo.clear()
    memo[(sid, seq)] = found
    return memo[(sid, seq)]


def _waiting_question(authority, sid, seq, reply=None):
    """The specific words of :func:`_waiting_ask`, whole, or None when the reply states none."""
    ask = _waiting_ask(authority, sid, seq, reply)
    return ask[1] if ask and ask[3] else None


_SILENCE_PREFIX = re.compile(r'^\s*\[(?:SILENT|静默|沉默|审核)\]\s*[:\-–—]?\s*', re.IGNORECASE)


DETAIL_MAX = 240


def card_detail(text):
    """The line a card shows under its title: the whole sentences of :func:`spoken` that fit."""
    return board.whole_line(spoken(text), DETAIL_MAX) or None


def spoken(text):
    """A reply without its silence markers. A reply that is
    only a marker, or nothing, gives ``None``; the autonomous lane's ``[SILENT] nothing new`` prefix
    and a marker closing a real reply are control tokens, not something to read."""
    from gateway.response_filters import strip_trailing_silence_marker
    if not isinstance(text, str) or is_intentional_silence_response(text):
        return None
    cleaned = _SILENCE_PREFIX.sub('', strip_trailing_silence_marker(text) or '').strip()
    return cleaned or None


# What a card says for a turn that ended without a reply, instead of the bare ledger word.
_UNFINISHED = {
    'unknown': 'Stopped mid-turn (the backend restarted). Check the chat, then retry or mark done.',
    'interrupted': 'Interrupted before it finished. Retry or mark done.',
}


def _held(store, row, sid, seq, found, why, *, old):
    """The projection of a turn that ended needing something: Needs You once its ask reached the person,
    In Progress while an agent holds it, None when it is settled. An *old* turn raises nothing new."""
    ask = asks.open_for(store, sid)
    if ask and not asks.climbs(ask):
        ask = None  # only that the work is not called complete (``_still_going``): a real ask takes its place
    # A turn that stated its ask through the tool is not read for a second one, even once that is settled.
    if ask is None and found and not old and not asks.raised_since(store, sid, seq):
        kind, text, said, worded = found
        ask = asks.create(store, session_id=sid, seq=seq, project_id=row['project_id'], kind=kind,
                          text=text, why=said or why, worded=worded, level=work.holder(store, sid))
    if ask is None or ask['state'] != 'open':
        return None
    if ask['level'] == 'person':
        return dict(status='needs_you', detail=ask['message'] or ask['text'])
    holder = 'its Project Manager' if ask['level'] == 'manager' else 'the main agent'
    if not (ask['message'] or ask['worded']):
        return dict(status='running', detail=f'{holder[0].upper()}{holder[1:]} is working out what this still needs.')
    return dict(status='running', detail=f"Asked {holder}: {ask['text']}"[:240])


def _broke(store, sid, admission, summary, reply):
    """What a turn that did not finish leaves to ask, as ``_held`` takes it. A stop someone asked for is
    not a blocker, but a question its *reply* still got out is wanted, or else what the thread was waiting
    on before it. A crash or a restart is one, for the manager to pick up: he hears of it only in an
    agent's words, as he cannot act on an error."""
    if admission.outcome != 'interrupted' or dropped(store, admission):
        return 'task', f'Get this thread going again: {summary}', '', False
    said = closing_ask(reply)
    if said and said[0] == 'question' and said[3]:
        return said
    lost = asks.cleared_by_input(store, sid)
    if lost and all(a.outcome in {'interrupted', 'cancelled'} for a in store.admissions.list(session_id=sid, pending_only=False)
                    if a.seq >= lost['cleared_for'] and 'text' in a.payload):
        asks.reopen(store, lost['id'], input_seq(admission))
    return None


_UNSAID = ('It ended a turn without calling its work complete. If its last words are the finished result, settle this '
           'ask: that marks its card done. If not, message it to go on and leave this ask open.')


def _instructed(store, sid, seq):
    """The turn that last told *sid* what to do, up to *seq*: a person's or its manager's words, not a wake."""
    return max((a.seq for a in store.admissions.list(session_id=sid, pending_only=False)
                if a.seq <= seq and 'text' in a.payload and a.outcome != 'cancelled' and not _machinery(a)), default=seq)


def _still_going(authority, row, link, seq, summary):
    """The projection of work a clean turn did not end, None when it did: background work will wake it, or
    a manager handed it out and its agent has not called it complete. The manager is told of that once per
    instruction, however many turns end so, and it goes no higher by itself: an idle card costs nothing."""
    sid = row['session_id']
    if will_wake(authority, sid):
        return dict(status='running', detail=None)
    if link or not row['id'].startswith(board.ASSIGNED_CARD):
        return None
    store = authority_persistence(authority)
    ask = asks.open_for(store, sid) or asks.create(
        store, session_id=sid, seq=_instructed(store, sid, seq), project_id=row['project_id'], kind='task',
        text=_UNSAID, why=f'Its last words: {summary or "none"}', worded=False, level='manager', climbs=False)
    if ask['state'] != 'open' and ask['reason'] != asks.REPLACED:
        return None  # its manager read the result and settled it
    if time.time() - ask['created_at'] >= asks.HOLD:
        return None  # nobody said there is more to do: the person sees what it ended on
    return dict(status='running', detail='Not marked complete. ' + (summary or ''))


def session_projection(authority, row, link=None):
    """Read current state without attaching a viewer or scheduling execution.

    Needs You takes a parked prompt, a missed approval, or an ask that climbed to the person
    (``gateway.asks``). A turn that ended on a question, or broke, asks the thread's Project Manager
    first and stays In Progress meanwhile, as does a session that is running or that background work
    will wake (``will_wake``). So does work a manager handed out whose agent has not called it complete:
    a progress report is a finished turn too. Any other finished turn is Done, unless its pull request
    says otherwise."""
    sid = row['session_id']
    store = authority_persistence(authority)
    if sid is None or row['status'] in {'triage', 'todo'}:
        return {}
    pending = store.admissions.list(session_id=sid)
    admission = next((a for a in pending if a.status in {'started', 'unknown'}), None)
    latest = store.admissions.latest_admission(session_id=sid, payload_marker='text')
    if admission is None:
        admission = latest
    if admission is None or (row['attempt'] and admission.seq <= row['prior_seq']):
        if row['attempt'] and row['status'] == 'needs_you':
            return dict(status='needs_you', detail=row['detail'])  # routing failed before admission
        return {}
    live = authority.sessions.get(sid)
    if live and admission.status == 'started':
        prompt = live.controls.first_waiting(admission.generation)
        if prompt:
            return dict(status='needs_you', detail=prompt.get('question') or prompt.get('description')
                        or prompt.get('command') or 'Approval required')
    declared = _declared(store, sid, row, latest)
    cleared = {} if declared or not row['completed_by'] else dict(completed_by=None, completed_seq=None)
    unmerged = bool(link) and project_pull_request.stored_state(link) not in {'MERGED', 'CLOSED'}
    finished = row['status'] == 'done' or (declared and not unmerged)
    if admission.status in {'started', 'queued'} or is_waiting(store, admission):
        # A turn a restart cut is in progress until its continuation ends. A background notification reopens neither finished work nor a question the user still owes.
        ask = asks.open_for(store, sid)
        if _machinery(admission) and (finished or (ask and ask['level'] == 'person')):
            return {}
        if ask and not _machinery(admission):
            asks.clear(store, session_id=sid, before_seq=input_seq(admission), reason=asks.NEW_INPUT)
        return dict(status='running', detail=None, **cleared)
    if lapsed := missed(authority, sid):
        # The agent went on without an answer it asked for: that is the person's to settle, whatever it said after.
        return dict(status='needs_you', detail=subject(lapsed, names=True), **cleared)
    judged = _substantive(store, sid, admission)
    if judged is None:
        # Nothing but silent turns: they leave the card where it was, and never In Progress for good.
        stopped = row['status'] == 'running' and not finished and not will_wake(authority, sid)
        return dict(status='done', **cleared) if stopped else cleared
    admission, result = judged
    if row['attempt'] and admission.seq <= row['prior_seq']:
        return cleared
    if not _machinery(admission) and asks.open_for(store, sid):
        # A quick turn may start and end between two reads of the board.
        asks.clear(store, session_id=sid, before_seq=input_seq(admission), reason=asks.NEW_INPUT)
    successful = admission.status == 'terminal' and admission.outcome == 'completed' and not result.get('failed')
    summary = card_detail(result.get('error') or result.get('final_response')) or _UNFINISHED.get(
        admission.outcome or admission.status, str(admission.outcome or admission.status)[:240])
    # A declaration covers the turn it was made on, however that turn ended: a person who marks a
    # failed, interrupted or restart-stopped turn done has read it. A later turn decides afresh.
    # A card found already Done raises nothing for the turn it rests on; a later turn, whoever started it, does.
    read = authority.__dict__.setdefault('_asks_read', {})  # the newest turn read for an ask, per chat
    old = row['status'] == 'done' and admission.seq <= read.setdefault(sid, admission.seq)
    read[sid] = admission.seq
    if declared and asks.open_for(store, sid):
        # An agent that asked in the turn it completed still waits; a person who marks a card done has read it.
        asks.clear(store, session_id=sid, before_seq=(row['completed_seq'] or 0) + (row['completed_by'] != 'agent'),
                   reason='the work was finished')
    if declared and admission.seq <= (row['completed_seq'] or 0) and not asks.open_for(store, sid):
        if successful and not finished and will_wake(authority, sid):
            return dict(status='running', detail=None)  # it lands its own pull request next
        return dict(status='done', detail=summary)
    if successful:
        held = _held(store, row, sid, admission.seq, _waiting_ask(authority, sid, admission.seq),
                     'The thread ended its turn waiting on this.', old=old)
    else:
        broke = _broke(store, sid, admission, summary, result.get('final_response') or '')
        held = _held(store, row, sid, admission.seq, broke, 'The thread stopped before it finished.', old=old)
    if held:
        return dict(held, **cleared)
    if successful and not finished and (going := _still_going(authority, row, link, admission.seq, summary)):
        return dict(going, **cleared)
    return dict(status='done', detail=summary, **cleared)  # an open pull request decides (``_project_pr``)


# A pull request the chat itself opened: the result of `gh pr create`, a POST to the pulls API, or a
# GitHub tool that creates one. A URL in prose, the user's words or any other tool's output never links.
_PR_URL = re.compile(r'https://github\.com/([A-Za-z0-9](?:[A-Za-z0-9-]{0,38}))/([A-Za-z0-9._-]{1,100})/pull/(\d{1,9})\b')
# ``gh`` global flags may sit before the subcommand: ``gh -R owner/repo pr create``.
_GH_PR_CREATE = re.compile(r'\bgh(?:\s+(?:-R|--repo)(?:\s+|=)\S+)*\s+pr\s+create\b')
_GH_API_PULLS = re.compile(r'\bgh\s+api\b.*?\brepos/[^/\s"\']+/[^/\s"\']+/pulls(?![/\w])', re.DOTALL)
_GH_API_WRITE = re.compile(r'(?:\s-X\s*|--method[\s=]+)POST\b|\s(?:-f|-F|--field|--raw-field|--input)\s', re.IGNORECASE)
_CREATE_TOOL = re.compile(r'create_?pull_?request|pull_?request_?create|create_pr\b', re.IGNORECASE)
_SCAN_PAGE = 500


def _creates_pull_request(name, arguments):
    try:
        command = json.loads(arguments)
    except ValueError:
        command = None
    text = json.dumps(command) if command is not None else arguments
    if isinstance(command, dict):
        text = ' '.join(str(v) for v in command.values() if isinstance(v, str)) or text
    if _CREATE_TOOL.search(name or ''):
        return True
    return bool(_GH_PR_CREATE.search(text) or (_GH_API_PULLS.search(text) and _GH_API_WRITE.search(text)))


def _opened_match(content):
    """The pull request URL match a creating call's result names, else None. The created
    pull request is the first URL (``gh pr create`` prints it; an API reply opens with its
    ``html_url`` before a body that may cite others)."""
    text = _text(content)
    try:
        result = json.loads(text)
    except ValueError:
        result = None
    if isinstance(result, dict):
        if isinstance(result.get('exit_code'), int) and result['exit_code'] != 0:
            return None  # e.g. "a pull request for branch ... already exists"
        if isinstance(result.get('html_url'), str):
            text = result['html_url']
    return _PR_URL.search(text)


def _opened_number(content, repo):
    """The pull request number a creating call's result names in *repo*, else None."""
    match = _opened_match(content)
    if match is None or f'{match[1]}/{match[2]}'.lower() != repo.lower():
        return None
    return int(match[3])


def opened_pull_requests(store, sid):
    """URLs of the pull requests the chat's own calls opened, oldest first. The same strict
    rule as card linking: a URL in prose or in any other tool's output does not count."""
    opened = []
    for segment in store.lineage.chain(sid) or (sid,):
        after, calls = MessageId(0), {}
        while True:
            page = store.messages.read_transcript(segment, TranscriptRead(
                view=TranscriptView.ALL, limit=_SCAN_PAGE, after_id=after))
            for message in page:
                if message.role == 'assistant' and message.tool_calls:
                    calls.update(_calls(message.tool_calls))
                elif message.role == 'tool' and message.tool_call_id:
                    name, arguments = calls.get(message.tool_call_id, (message.tool_name or '', '{}'))
                    if _creates_pull_request(name, arguments) and (match := _opened_match(message.content)):
                        if match[0] not in opened:
                            opened.append(match[0])
            if len(page) < _SCAN_PAGE:
                break
            after = page[-1].id
    return opened


def _scan_opened_pull_requests(authority, row, config):
    """Link a pull request the card's own chat opened in the project repository, as ``link_pr``
    would. Reads only transcript rows past the card's ``scan_mark``, so a refresh reads what is new
    and a card from before this feature is back-filled once."""
    sid, repo = row['session_id'], config['repo']
    if sid is None or not repo or row['status'] in {'todo', 'triage'}:
        return row
    store = authority_persistence(authority)
    mark = MessageId(row['scan_mark'] or 0)
    top, opened = mark, None
    for segment in store.lineage.chain(sid) or (sid,):
        after, calls = mark, {}
        while True:
            page = store.messages.read_transcript(segment, TranscriptRead(
                view=TranscriptView.ALL, limit=_SCAN_PAGE, after_id=after))
            for message in page:
                top = max(top, message.id)
                if message.role == 'assistant' and message.tool_calls:
                    calls.update(_calls(message.tool_calls))
                elif message.role == 'tool' and message.tool_call_id:
                    if message.tool_call_id not in calls:  # its call was read on an earlier refresh
                        for found, _ in store.messages.transcript_tool_calls_before([segment], message.id):
                            calls.update({k: v for k, v in _calls(found).items() if k not in calls})
                    name, arguments = calls.get(message.tool_call_id, (message.tool_name or '', '{}'))
                    if _creates_pull_request(name, arguments):
                        opened = _opened_number(message.content, repo) or opened
            if len(page) < _SCAN_PAGE:
                break
            after = page[-1].id
    if top == mark:
        return row
    with database(authority) as db:
        if opened is not None and not (row['pr'] and not project_pull_request.terminal_link(row['pr'])):
            try:
                board.link_pull_request(db, row['project_id'], sid, opened, accept_merged=True)
            except AuthorityRefusal as exc:
                if exc.reason == 'github_unavailable':
                    return row  # not verified yet: the next refresh reads these rows again
                logger.info('Not linking pull request #%s to card %s: %s', opened, row['id'], exc.reason)
            except (ValueError, PrPreviewError) as exc:
                # Closed, merged, on another base or already linked: link_pr refuses it as well.
                logger.info('Not linking pull request #%s to card %s: %s', opened, row['id'], exc)
        with write_txn(db):
            # Bookkeeping only: the card's revision is what a person's action compares.
            db.execute('UPDATE project_cards SET scan_mark=? WHERE project_id=? AND id=? AND session_id=?',
                       (top, row['project_id'], row['id'], sid))
        return db.execute('SELECT * FROM project_cards WHERE project_id=? AND id=?',
                          (row['project_id'], row['id'])).fetchone() or row


def _project_pr(link, config, observation, changes, declared=False):
    stored = project_pull_request.stored_state(link)
    if stored == 'VERIFYING':
        # The PUT was accepted. A stale OPEN sample must never offer another write.
        fresh = project_pull_request.verified_merge(link, observation)
        state = project_pull_request.stored_state(fresh)
    else:
        fresh, state = observation or (link, stored)
    # A closed pull request is an outcome; one GitHub cannot show right now is still open as far as we know.
    status = {'MERGED': 'done', 'CLOSED': 'done'}.get(state, 'pr_open')
    if state == 'UNAVAILABLE':
        detail = 'GitHub status unavailable'
        # A transient error cannot erase a known close. A new input still retires its link.
        fresh = dict(link, mergeable=False, detail=link['detail'] if stored == 'CLOSED' else detail)
    elif config['repo'].lower() != fresh['repo'].lower():
        detail = 'Project repository changed'
        fresh = dict(fresh, mergeable=False, detail=detail if state == 'OPEN' else fresh['detail'])
    elif state == 'OPEN' and config['base_branch'] and fresh['base'] != config['base_branch']:
        detail = fresh['detail']
        if 'base changed to ' not in detail:
            detail += f", base changed to {fresh['base']}"
        fresh = dict(fresh, mergeable=False, detail=detail)
    else:
        detail = fresh['detail']
    # The active control or failed admission is what the person needs to respond to. Declared
    # completion outlasts a closed or unreadable pull request, never an open or merged one.
    if changes.get('status') not in {'needs_you', 'running'} and not (declared and state not in {'OPEN', 'MERGED'}):
        changes.update(status=status, detail=detail)
    changes['pr'] = json.dumps(fresh)


def refresh(authority, row, config, observation=None):
    if row['session_id'] and authority_persistence(authority).sessions.list_row(row['session_id']) is None:
        with database(authority) as db, write_txn(db):
            current = db.execute('SELECT * FROM project_cards WHERE project_id=? AND id=?',
                                 (row['project_id'], row['id'])).fetchone()
            if current is None or current['session_id'] != row['session_id']:
                return board.card(current) if current else None
            row = current
            if row['status'] == 'todo':
                return board.card(board.update(db, row, session_id=None, pr=None, model=None, attempt=None,
                                               prior_seq=0, create_key=uuid.uuid4().hex))
            db.execute('DELETE FROM project_cards WHERE project_id=? AND id=?', (row['project_id'], row['id']))
            return None
    if row['status'] == 'todo':
        return board.card(row)
    before = row['pr']
    row = _scan_opened_pull_requests(authority, row, config)
    if row['pr'] != before:
        observation = None  # it observed the previous link
    link = json.loads(row['pr']) if row['pr'] else None
    changes = session_projection(authority, row, link)
    if link and row['status'] != 'triage':
        declared = bool(row['completed_by']) and 'completed_by' not in changes
        _project_pr(link, config, observation, changes, declared)
    with database(authority) as db:
        if all(row[key] == value for key, value in changes.items()):
            # Nothing to write, so no write lock: every open board polls every card. The row is still
            # read again, as a person may have changed it since the poll began.
            return board.card(board.get(db, row['project_id'], row['id']))
        try:
            with write_txn(db):
                return board.card(board.update(db, row, **changes))
        except AuthorityRefusal as exc:
            if exc.reason != 'revision_conflict':
                raise
            return board.card(board.get(db, row['project_id'], row['id']))
