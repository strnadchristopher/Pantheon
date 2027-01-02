"""Conclave: the main agent's exchanges with other agents, read as a second view of its one Home session.

The main agent has one session, one memory and one FIFO. ``audience`` says which of its two transcripts a row
belongs to: ``main`` (the person and the main agent) or ``conclave`` (Project Managers, thread agents, their
reports, and the main agent's replies to them). It is decided by what a stored row already says about itself,
so no row is rewritten or moved, and a row from before Conclave existed is placed the same way.

A turn has the audience of the row that opened it. When it is not clear who a row is for it stays in ``main``:
an answer the person never sees is worse than a line too many.
"""
import re

from gateway.agent_identity import main_agent_name, stored_manager_name
from gateway.response_filters import INTERNAL_NOTIFICATION_DISPLAY_KIND
from gateway.session_display import AGENT_MESSAGE, HIDDEN
from persistence.core.errors import AuthorityRefusal

CAPABILITY = 'conclave-v1'
MAIN, CONCLAVE = 'main', 'conclave'
INPUT = 'audience_v1'
_AGENT_INPUT = 'agent_message_v1'
# The gateway's own notices about agents' messages (one it holds, one it could not deliver), which wake the main
# agent. The producer names their admission; the header opens their stored row, and clients place old rows by it.
NOTICE_PRODUCER = 'agent-messages'
NOTICE_HEADER = '[Agent messages. This is from the gateway, not the user.'
# A compaction restates an unfinished request without its display fields: only its opening still names an agent,
# as stored (``session_agent_message.submission_text``) or as the model read it (``_NOTE`` there), or the notice above.
_AGENT_WORDS = re.compile(r'From [^\n]+, another project agent:\n\n'
                          r'|\[Message from [^\n]+ \(@session:[^\s)]+\)\. It is not from the user:'
                          '|' + re.escape(NOTICE_HEADER))


def admit_audience(params):
    """Wire ``audience`` -> the committed ``audience_v1``. Its own key, so a restart's continuation and a
    usage hold, which drop the turn's text and display, still know which view the turn belongs to."""
    audience = params.get('audience')
    if audience not in (None, MAIN, CONCLAVE):
        raise AuthorityRefusal('invalid_params', field='audience')
    return {INPUT: CONCLAVE} if audience == CONCLAVE else {}


def agent_notice(payload):
    """Whether the gateway's own notice about agents' messages opened this turn."""
    from gateway.session_completion_notes import _producer
    descriptor = payload.get('local_automation_v1') or (payload.get('native_text_v1') or {}).get('automation') or {}
    return _producer(descriptor.get('identity')) == NOTICE_PRODUCER


def audience_of(payload):
    """The view an admitted input and its turn belong to."""
    return (CONCLAVE if payload.get(INPUT) == CONCLAVE or payload.get(_AGENT_INPUT) or agent_notice(payload)
            else MAIN)


def turn_display(payload):
    """The committed display of a turn, with the audience its stored row cannot tell by its kind."""
    shown = payload.get('display_v1') or {}
    if audience_of(payload) == MAIN or shown.get('kind') == AGENT_MESSAGE:
        return shown or None
    return {**shown, 'audience': CONCLAVE}


class _Headers:
    """Who wrote a row, as its header links them. Titles are read once per page."""

    def __init__(self, store):
        self.store, self.titles, self.main = store, {}, None

    def _title(self, session_id):
        if session_id not in self.titles:
            row = self.store.sessions.get(session_id)
            self.titles[session_id] = row.title if row is not None else None
        return self.titles[session_id]

    def agent(self, sender):
        role = sender.get('role') or 'thread'
        title = (sender.get('subagent_task') if role == 'subagent'
                 else self._title(sender['session_id']) if role == 'thread' else None)
        found = {'role': role, 'agent_name': sender.get('agent_name') or '', 'project': sender.get('project'),
                 'thread_title': title, 'session_id': sender['session_id']}
        return {key: value for key, value in found.items() if value is not None}

    def main_agent(self):
        if self.main is None:
            from gateway.session_home import HOME_SESSION_KEY
            self.main = {'role': 'main', 'agent_name': main_agent_name(self.store),
                         'session_id': self.store.state_meta.get(HOME_SESSION_KEY) or ''}
        return self.main

    def note(self, note):
        """A project's line in Home: from the thread it is about, else from the project's manager."""
        if session := note.get('session'):
            return {key: value for key, value in {
                'role': 'thread', 'agent_name': note.get('agent_name') or '', 'project': note.get('name'),
                'thread_title': note.get('title') or self._title(session), 'session_id': session}.items()
                if value is not None}
        return {'role': 'manager', 'agent_name': stored_manager_name(self.store, note.get('project')) or '',
                'project': note.get('name') or '', 'session_id': note['manager_session']}


def _metadata(row):
    metadata = row.get('display_metadata')
    return metadata if isinstance(metadata, dict) else {}


def opens(row):
    """The audience of the turn stored *row* opens, None when it opens none."""
    if row.get('role') != 'user':
        return None
    from session_rules.turns import is_compaction_summary_message, project_compaction_message_for_display
    shown = project_compaction_message_for_display(row)
    if shown is None:
        return None  # a bare handoff or continuation marker: the turn goes on
    if is_compaction_summary_message(row) and _AGENT_WORDS.match(str(shown.get('content') or '')):
        return CONCLAVE
    metadata, kind = _metadata(row), row.get('display_kind')
    if metadata.get('audience') in (MAIN, CONCLAVE):
        return metadata['audience']
    if metadata.get(AGENT_MESSAGE):
        return CONCLAVE
    if kind == INTERNAL_NOTIFICATION_DISPLAY_KIND and str(row.get('content') or '').startswith(NOTICE_HEADER):
        return CONCLAVE
    if kind == HIDDEN and not (metadata.get('submission_id') or metadata.get('home_completion')):
        return None  # scaffolding inside a turn (a liveness check)
    return MAIN


def _placed(row, turn, headers):
    metadata = _metadata(row)
    if row.get('role') != 'user' and metadata.get('audience') == MAIN:
        return {'audience': MAIN}  # written for the person during an agent's turn
    if row.get('role') == 'tool':
        from agent.message_metadata import AGENT_MESSAGES_SENT
        if sent := [item for item in metadata.get(AGENT_MESSAGES_SENT) or ()
                    if isinstance(item, dict) and item.get('session_id')]:
            return {'audience': CONCLAVE, 'header': headers.main_agent(),
                    'recipients': [headers.agent(item) for item in sent]}
    note = metadata.get('home_project')
    if metadata.get('completion_note'):
        # Written between turns. A question for the person is his; the other project lines are reports.
        if isinstance(note, dict) and note.get('kind') != 'needs_you' and note.get('manager_session'):
            return {'audience': CONCLAVE, 'header': headers.note(note)}
        return {'audience': MAIN}
    if turn == MAIN:
        return {'audience': MAIN}
    if row.get('role') == 'user':
        sender = metadata.get(AGENT_MESSAGE)
        return {'audience': CONCLAVE,
                **({'header': headers.agent(sender)} if isinstance(sender, dict) and sender.get('session_id') else {})}
    return {'audience': CONCLAVE, 'header': headers.main_agent()}


def annotate(store, rows, turn=MAIN):
    """Copies of Home's stored *rows* (display order) with ``audience``, ``header`` and ``recipients``. *turn*:
    the audience of the turn the first row continues."""
    headers, placed = _Headers(store), []
    for row in rows:
        turn = opens(row) or turn
        placed.append({**row, **_placed(row, turn, headers)})
    return placed


def home_audience(store, session_id, payload):
    """The view an admitted input shows in; every other session has only its main one."""
    from gateway.session_home import is_home
    return CONCLAVE if audience_of(payload) == CONCLAVE and is_home(store, session_id) else MAIN


def start_fields(store, session_id, payload):
    """``message.start``'s ``audience`` and ``header``; empty for a main-chat turn and for any other session."""
    if home_audience(store, session_id, payload) == MAIN:
        return {}
    sender = (payload.get('display_v1') or {}).get('sender') or payload.get(_AGENT_INPUT)
    return {'audience': CONCLAVE,
            **({'header': _Headers(store).agent(sender)} if sender else {})}
