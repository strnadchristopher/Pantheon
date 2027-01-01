"""Whether an agent may hand more work to a project thread, or the work belongs in a new one.

Every model call rereads the whole conversation, so a thread kept for topic after topic costs more with each one.
This limits agents only. The person's own messages and board actions never ask."""
import json

from gateway import agent_outbox, asks
from gateway.project_board_archive import _work_waits
from gateway.session_ancillary import physical_target
from gateway.session_contract import SessionRef
from gateway.session_coordinator_tools import assignment_digest
from gateway.session_pending_work import will_wake
from gateway.session_persistence import authority_persistence
from gateway.session_restart_resume import original_id
from hermes_cli import project_pull_request

#: Model calls after which an idle thread takes no more work. Measured over the 327 project threads of Jan 1, 2027:
#: the median thread ends by 59 calls, and the 31% that pass 100 used 71% of all prompt tokens.
CALL_LIMIT = 100

#: Where each handoff went, by its request ID. Saved before the old thread's lock is released, so a repeated call, also
#: after a restart, goes where the first one did whatever became of the old thread since.
KEY = 'thread_reuse:v1:destinations'
OLD, NEW = 'old', 'new'
_KEPT = 500  # a handoff is only repeated within its own turn
#: What a message may be and still reach a finished or very long thread. Anything else is new work.
NOT_WORK = ('fyi', 'answer', 'blocker', 'report')


def digest(store, row, target, text):
    """What names one handoff: the same words for *target* from the same turn, also once a restart continued it."""
    return assignment_digest(original_id(store, row), target, text)


def taken(authority, decided):
    """The answer of a running turn that took this handoff. A restart may have lost the words, so they go again."""
    result = decided.get('result')
    return result if result and result['authority_epoch'] == authority.epoch else None


def destination(store, request_id):
    """``{'to': OLD or NEW}`` for a handoff already decided, with ``result`` once a running turn took it; else None."""
    return json.loads(store.state_meta.get(KEY) or '{}').get(request_id)


def decide(store, request_id, to, result=None):
    """Save where *request_id* goes. The first decision stands; *result* is what a repeated call answers."""
    def edit(held):
        entry = held.setdefault(request_id, {'to': to})
        if result is not None:
            entry['result'] = result
        for key in list(held)[:-_KEPT]:
            del held[key]
        return entry
    return agent_outbox._change(store, edit, KEY)


def model_calls(authority, sid):
    """Calls made in the conversation *sid* replays now, through its compactions. ``/new`` starts it over."""
    store = authority_persistence(authority)
    target = physical_target(authority, SessionRef(authority.profile_id, sid))
    records = (store.sessions.get(part) for part in store.lineage.lineage(target) or (target,))
    return sum(record.api_call_count for record in records if record)


def spent(authority, card):
    """Whether *card*'s thread takes no more work: it is finished, or idle and past the limit. Never while its own work
    goes on: a turn or background job under way, a question waiting, or an open pull request taking review fixes."""
    sid, store = card['session_id'], authority_persistence(authority)
    ask = asks.open_for(store, sid)
    # Every thread that stops without calling its work complete holds an ask that does not climb: nobody is asked.
    if (card['status'] == 'needs_you' or _work_waits(store.admissions.list(session_id=sid)) or ask and asks.climbs(ask)
            or card['pr'] and not project_pull_request.terminal_link(card['pr'])):
        return False
    return card['status'] == 'done' or not will_wake(authority, sid) and model_calls(authority, sid) > CALL_LIMIT


def loose(sid, finished):
    """A Home assignment outside projects, which has no card, as ``spent`` reads one."""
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
