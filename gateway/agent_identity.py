"""Who owns a project thread, and who manages the project: the stored names, read for the wire and the model.

A thread agent hears its own name in the per-turn project note (``project_board_sessions.project_guidance``)
and a manager in its turn guidance. Both ride the new user message, so the cached prefix is untouched."""
import logging
from pathlib import Path

from gateway.session_persistence import authority_persistence
from hermes_cli import agent_names, projects_db
from hermes_cli.profiles import read_profile_meta
from hermes_constants import profile_name_for_home

logger = logging.getLogger(__name__)
MAIN_AGENT = 'Main Agent'


def main_agent_name(store):
    """What the person calls their main agent (``oracle`` in stored and wire identifiers): the profile's display
    name, else a named profile's own name, else ``MAIN_AGENT``. The desktop's ``home_name`` follows the same rule."""
    home = Path(store.scope.profile_dir)
    if name := ' '.join(read_profile_meta(home)['display_name'].split()):
        return name
    name = profile_name_for_home(home)
    return name if name and name.lower() != 'default' else MAIN_AGENT


def _path(authority):
    return Path(authority_persistence(authority).scope.profile_dir) / 'projects.db'


def agents_for(authority, session_ids):
    """``{session id: agent name}`` for the threads among *session_ids* that have an agent."""
    ids = [sid for sid in session_ids if sid]
    path = _path(authority)
    if not ids or not path.is_file():
        return {}
    try:
        with projects_db.connect_closing(path) as db:
            return agent_names.thread_names(db, ids)
    except Exception:  # health: allow BLE001 -- a listing never fails over a name
        logger.debug('agent names read failed', exc_info=True)
        return {}


def agent_name(authority, session_id):
    """The thread's agent. A continuation keeps the name of the session it continues; a branch has none."""
    if not session_id:
        return None
    if name := agents_for(authority, [session_id]).get(session_id):
        return name
    try:
        root = str(authority_persistence(authority).lineage.resume_lineage_ids(session_id)[0])
    except Exception:  # health: allow BLE001 -- a store without lineage has only the id itself
        return None
    return agents_for(authority, [root]).get(root) if root != session_id else None


def manager_name(authority, project_id):
    return stored_manager_name(authority_persistence(authority), project_id)


def stored_manager_name(store, project_id):
    path = Path(store.scope.profile_dir) / 'projects.db'
    if not project_id or not path.is_file():
        return None
    with projects_db.connect_closing(path) as db:
        return agent_names.manager_name(db, project_id)


def assign_agent(authority, session_id):
    """Give a new project thread its agent, before its first turn runs."""
    with projects_db.connect_closing(_path(authority)) as db:
        return agent_names.name_thread(db, session_id)


MESSAGING_NOTE = (
    'You can message any agent in any project: desktop_project agents lists them, message writes to one. Do it '
    'unprompted to ask the owner of related work, flag a conflict or hand over a finding. Never ask the user to pass '
    'a message on. Set kind: question, blocker, result (they asked for it) and handoff (work for them) each start a '
    'turn for the recipient; fyi, for anything else worth knowing, waits for their next turn. Send no thanks.')


def agent_note(name):
    return f'You are {name}, the agent who owns this thread. {MESSAGING_NOTE}' if name else ''
