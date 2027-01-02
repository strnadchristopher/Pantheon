"""Whether an agent may hand more work to a project thread, or the work belongs in a new one.

Every model call rereads the whole conversation, so a thread kept for topic after topic costs more with each one.
This limits agents only. The person's own messages and board actions never ask."""
import json
from typing import Literal

from gateway import agent_outbox, asks
from gateway.project_board_archive import _work_waits
from gateway.session_ancillary import physical_target
from gateway.session_contract import SessionRef
from gateway.session_coordinator_tools import assignment_digest
from gateway.session_pending_work import will_wake
from gateway.session_persistence import authority_persistence
from gateway.session_restart_resume import original_id
from hermes_cli import project_pull_request
from session_rules.titles import TITLE_RULE

#: Model calls after which an idle thread takes no more work. Measured over the 327 project threads of Jan 1, 2027:
#: the median thread ends by 59 calls, and the 31% that pass 100 used 71% of all prompt tokens.
CALL_LIMIT = 100

#: Where each handoff went, by its request ID. Saved before the old thread's lock is released, so a repeated call, also
#: after a restart, goes where the first one did whatever became of the old thread since.
KEY = 'thread_reuse:v1:destinations'
OLD, NEW = 'old', 'new'
_KEPT = 500  # a handoff is only repeated within its own turn
#: Kinds (``session_agent_message``) that reach any thread. A ``correction`` needs work that is not finished; a
#: ``handoff`` is new work, and so is a message whose sender named no kind.
NEVER_WORK = frozenset({'question', 'blocker', 'result', 'fyi'})
#: The kinds a coordinator's tool takes.
Kind = Literal['result', 'correction', 'question', 'handoff']
KIND_HELP = ('result: an answer it waits for. correction: a change to work it has not finished. question: you ask about '
             'its work. handoff: new work.')
#: Beside the kind: what a thread started for this message is called. Without one it keeps the old thread's title.
TITLE_HELP = 'For a handoff: the title of the new thread, unless it takes over the same work. ' + TITLE_RULE


def digest(store, row, target, text):
    """What names one handoff: the same words for *target* from the same turn, also once a restart continued it."""
    return assignment_digest(original_id(store, row['admission_id'], row['payload']), target, text)


def destination(store, request_id):
    """``OLD`` or ``NEW`` for a handoff already decided, else None."""
    return json.loads(store.state_meta.get(KEY) or '{}').get(request_id)


def decide(store, request_id, to):
    """Save where *request_id* goes and return it. The first decision stands."""
    def edit(held):
        decided = held.setdefault(request_id, to)
        for key in list(held)[:-_KEPT]:
            del held[key]
        return decided
    return agent_outbox.change(store, edit, KEY)


def model_calls(authority, sid):
    """Calls made in the conversation *sid* replays now, through its compactions. ``/new`` starts it over."""
    store = authority_persistence(authority)
    target = physical_target(authority, SessionRef(authority.profile_id, sid))
    records = (store.sessions.get(part) for part in store.lineage.lineage(target) or (target,))
    return sum(record.api_call_count for record in records if record)


def verdict(authority, card, kind):
    """Where words of *kind* ('' when the sender named none) for *card*'s thread belong: ``OLD``, ``NEW``, or None when
    only the sender can tell. A thread that is finished or past the limit takes no new work, also while it is busy, a
    question waits or its pull request is open: those keep only the words about them coming. Words with no kind for a
    busy thread are about what it is doing."""
    sid, store = card['session_id'], authority_persistence(authority)
    handoff = kind == 'handoff'
    if kind in NEVER_WORK or not handoff and _work_waits(store.admissions.list(session_id=sid)):
        return OLD
    if card['status'] != 'done' and (kind == 'correction' or not handoff and will_wake(authority, sid)
                                     or model_calls(authority, sid) <= CALL_LIMIT):
        return OLD
    # Every thread that stops without calling its work complete holds an ask that does not climb: nobody is asked.
    ask = asks.open_for(store, sid)
    unfinished = (card['status'] == 'needs_you' or ask and asks.climbs(ask)
                  or card['pr'] and not project_pull_request.terminal_link(card['pr']))
    if unfinished and not handoff:
        return OLD if kind == 'correction' else None
    return NEW


def settle(authority, card, kind):
    """``verdict`` for a coordinator's tool, which is told to name the kind when it matters."""
    to = verdict(authority, card, kind)
    if to is None:
        raise ValueError(f'Not sent. That thread is very long and has unfinished work. Send it again with kind. {KIND_HELP} '
                         'A handoff starts a new thread.')
    return to


def loose(sid, finished):
    """A Home assignment outside projects, which has no card, as ``verdict`` reads one."""
    return {'session_id': sid, 'status': 'done' if finished else 'running', 'pr': None}


def earlier(card):
    """The pointer a new thread gets instead of the old conversation."""
    return (f'This follows an earlier thread, @session:{card["session_id"]}. Read it only for context you are missing, '
            'and do not continue its other work.')


def moved(card):
    """What the calling agent is told when its work went to a new thread."""
    return {'new_thread': True, 'earlier_session_ref': f'@session:{card["session_id"]}',
            'note': 'The earlier thread is finished or very long, so this started a new thread that links to it. Give '
                    'the user the new link, and send the new thread any context it still needs.'}
