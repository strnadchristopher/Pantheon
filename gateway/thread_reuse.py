"""Whether an agent may hand more work to a project thread, or the work belongs in a new one.

Every model call rereads the whole conversation, so a thread kept for topic after topic costs more with each one.
This limits agents only. The person's own messages and board actions never ask."""
from gateway import asks
from gateway.project_board_archive import _work_waits
from gateway.session_ancillary import physical_target
from gateway.session_contract import SessionRef
from gateway.session_pending_work import will_wake
from gateway.session_persistence import authority_persistence
from hermes_cli import project_pull_request

#: Model calls after which an idle thread takes no more work. Measured over the 327 project threads of Jan 1, 2027:
#: the median thread ends by 59 calls, and the 31% that pass 100 used 71% of all prompt tokens.
CALL_LIMIT = 100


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


def earlier(card):
    """The pointer a new thread gets instead of the old conversation."""
    return (f'This follows an earlier thread, @session:{card["session_id"]}. Read it only for context you are missing, '
            'and do not continue its other work.')


def moved(card):
    """What the calling agent is told when its work went to a new thread."""
    return {'new_thread': True, 'earlier_session_ref': f'@session:{card["session_id"]}',
            'note': 'The earlier thread is finished or very long, so this started a new thread that links to it. Give '
                    'the user the new link, and send the new thread any context it still needs.'}
