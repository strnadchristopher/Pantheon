"""The owner-scoped Oracle overview shared by clients and turn guidance."""
import asyncio
import time

from gateway import project_board_sessions as sessions
from gateway.owner_identity import host_owner_subject, same_owner
from gateway.session_authorities import require_serving
from gateway.session_persistence import authority_persistence
from gateway.session_project_manager import managers, short_line
from hermes_cli import project_board as board
from persistence.core.errors import AuthorityRefusal

CAPABILITY = 'home-overview-v1'
_MAX_PROJECTS = 50
_MAX_THREADS = 50
_MAX_NEEDS = 3
_COUNTS = ('needs_you', 'running', 'pr_open', 'todo')
# A card in Triage is starting its thread: it counts as running.
_COUNTED = {'needs_you': 'needs_you', 'triage': 'running', 'running': 'running', 'pr_open': 'pr_open', 'todo': 'todo'}


def _needs(authority, db, pid, principal):
    needs = []
    rows = db.execute("""SELECT * FROM project_cards WHERE project_id=? AND status='needs_you'
                         AND dismissed_at IS NULL ORDER BY COALESCE(moved_at,created_at,0) DESC,rowid DESC""", (pid,))
    for row in rows:
        if not same_owner(row['owner'], principal):
            continue
        card = sessions.named_card(authority, board.card(row))
        needs.append({'card': short_line(card['id'], 160), 'session': card['session_id'],
                      'title': short_line(card['title'], 80),
                      'detail': short_line(card['detail'], 160) or 'Waiting for you.',
                      **({'waiting_on': card['waiting_on']} if card.get('waiting_on') else {})})
        if len(needs) == _MAX_NEEDS:
            break
    return needs


def _projects(authority, db, bindings, principal, limit):
    projects = {row['id']: dict(id=row['id'], name=short_line(row['name'], 200),
                               manager_session=bindings.get(row['id']), counts=dict.fromkeys(_COUNTS, 0))
                for row in db.execute('SELECT id,name FROM projects WHERE archived=0')}
    recent = dict(db.execute('SELECT id,created_at FROM projects WHERE archived=0'))
    rows = db.execute('''SELECT c.project_id,c.owner,c.status,count(*) AS count,
                                max(coalesce(c.moved_at,c.created_at,0)) AS recent
                         FROM project_cards c JOIN projects p ON p.id=c.project_id
                         WHERE c.dismissed_at IS NULL AND p.archived=0 GROUP BY c.project_id,c.owner,c.status''')
    for row in rows:
        if same_owner(row['owner'], principal):
            pid, status = row['project_id'], row['status']
            recent[pid] = max(recent[pid], row['recent'])
            if status in _COUNTED:
                projects[pid]['counts'][_COUNTED[status]] += row['count']
    for pid in projects.keys() & bindings.keys():
        recent[pid] = max(recent[pid], authority_persistence(authority).sessions.last_active(bindings[pid]) or 0)

    def priority(project):
        counts = project['counts']
        lane = 0 if counts['needs_you'] else 1 if counts['running'] else 2
        return lane, -recent[project['id']], project['id']

    selected = sorted(projects.values(), key=priority)[:limit]
    for project in selected:
        project['needs'] = _needs(authority, db, project['id'], principal) if project['counts']['needs_you'] else []
    return selected


def snapshot(authority, principal, *, project_limit=_MAX_PROJECTS, thread_limit=_MAX_THREADS):
    from gateway.session_home_dispatch import loose_roster
    store = authority_persistence(authority)
    projects, linked = [], set()
    if (store.scope.profile_dir / 'projects.db').is_file():
        bindings = {pid: sid for sid, pid in managers(store).items()}
        with sessions.database(authority) as db:
            projects = _projects(authority, db, bindings, principal, project_limit)
            linked = {row[0] for row in db.execute('SELECT session_id FROM project_cards WHERE session_id IS NOT NULL')}
    return {'projects': projects, 'threads': loose_roster(authority, principal, linked, limit=thread_limit)}


async def overview_rpc(connection, ref, params):
    authority, actor = connection.authority, connection.actor
    require_serving(authority)
    if actor.profile_id != authority.profile_id:
        raise AuthorityRefusal('profile_mismatch')
    if 'session:read' not in actor.capabilities or not same_owner(host_owner_subject(), actor.subject):
        raise AuthorityRefusal('permission_denied')
    return await asyncio.to_thread(snapshot, authority, actor.subject)


async def publish_change(authority, sid, principal):
    if sid not in authority.sessions:
        return
    last_at, previous = getattr(authority, '_home_overview_view', (float('-inf'), None))
    current = time.monotonic()
    if current - last_at < 1:
        return
    view = await asyncio.to_thread(snapshot, authority, principal)
    live = authority.sessions.get(sid)
    if live is not None and view != previous:
        authority._home_overview_view = (time.monotonic(), view)
        live.event_stream.publish(sid, {'overview_changed': True}, event_type='session.updated')
