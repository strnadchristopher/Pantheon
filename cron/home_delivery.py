"""Select actual agent attention output for the profile's shared Home."""
import logging
import sqlite3

from cron import routine_outcomes, routine_store
from persistence.core.errors import STORE_FAILURES

logger = logging.getLogger('cron.scheduler')


def attention_text(home, job, text, *, failure=None):
    if job.get('no_agent') or not job.get('execution_id') or not text.strip():
        return None
    outcome = routine_outcomes.classify(failure is None, failure if failure is not None else text)
    if outcome.status == 'quiet':
        return None
    try:
        with routine_store.ledger(home) as conn:
            prefs = routine_store.preferences(conn, job['id'])
            notify = prefs.get('notify') or job.get('routine_notify') or 'changes'
            if notify == 'off' or (failure is None and notify == 'failures'):
                return None
            if not routine_store.is_notable(conn, job['id'], outcome):
                return None
    except (OSError, sqlite3.Error):
        logger.warning("Could not resolve Home attention for cron job %s", job['id'], exc_info=True)
        return None
    # The classifier decides whether to notify; the message is the agent's full
    # result, rather than the lossy summary shown in the routine inventory.
    return text


def deliver_home_attention(execution_id, text):
    from cron import scheduler
    from gateway.session_home import deliver_attention
    home = scheduler._get_hermes_home()
    try:
        reference = routine_store.execution_reference(home, execution_id)
    except (OSError, sqlite3.Error, *STORE_FAILURES):
        logger.warning("Could not read the routine reference for Home execution %s", execution_id, exc_info=True)
        reference = {}
    deliver_attention(home, {'execution_id': execution_id, **reference}, text)


def deliver_local_result(session_id, text, *, diagnostic=False):
    from gateway.session_cron import deliver_to_local_chat
    from gateway.session_home import is_home_session
    from hermes_constants import get_hermes_home
    home = get_hermes_home()
    try:
        shared_home = is_home_session(home, session_id)
    except (OSError, sqlite3.Error, *STORE_FAILURES) as exc:
        return f'local chat {session_id}: could not resolve its delivery route: {exc}'
    if shared_home:
        # Attention already has its assistant admission. Quiet or muted results
        # never fall through to the legacy user-role cron note in Home.
        return None
    return deliver_to_local_chat(home, session_id, text, diagnostic=diagnostic)
