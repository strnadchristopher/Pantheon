"""Project membership and board projections of canonical admissions and pending controls."""
from dataclasses import replace
import json
import uuid
from pathlib import Path

from gateway.session_persistence import authority_persistence
from hermes_cli import project_board as board, projects_db
from hermes_cli.sqlite_util import write_txn
from persistence.core.errors import AuthorityRefusal


def creation_policy(policy, eligible):
    # Owner-written in the creation receipt. Replaying a pre-board receipt never sets this flag.
    if eligible and policy.source in {'cli', 'tui', 'gui', 'acp', 'desktop'}:
        return replace(policy, config_json=json.dumps({**json.loads(policy.config_json), '_project_board_chat': True}))
    return policy


def database(authority):
    return projects_db.connect_closing(Path(authority_persistence(authority).scope.profile_dir) / 'projects.db')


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
                board.update(db, row, status='needs_you', detail='Routing stopped before admission. Retry to continue.')


def paused(authority, sid, *, routing=False, pending=None):
    path = Path(authority_persistence(authority).scope.profile_dir) / 'projects.db'
    if not path.is_file():
        return False
    with projects_db.connect_closing(path) as db:
        row = db.execute("SELECT status, attempt FROM project_cards WHERE session_id=? AND status IN ('todo','triage')",
                         (sid,)).fetchone()
        if row is None:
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
            db.execute("""INSERT INTO project_cards(project_id,id,owner,session_id,body,title,status)
                          VALUES(?,?,?,?,?,?,'needs_you')""", (pid, sid, live.source.user_id, sid, text, board.title(text)))
        else:
            changes = {'body': text, 'title': board.title(text)} if text and not row['body'] and row['status'] != 'todo' else {}
            board.update(db, row, project_id=pid, **changes)


def project_guidance(authority, sid):
    """Repo policy belongs on the current user turn, including regular chats and queued replies."""
    from gateway.session_assist import session_project
    home = Path(authority_persistence(authority).scope.profile_dir)
    if not (home / 'projects.db').exists():
        return ''
    project = session_project(authority, sid)
    if not project:
        return ''
    with database(authority) as db:
        return board.guidance(board.settings(db, project['id']))


def session_projection(authority, row):
    """Read current state without attaching a viewer or scheduling execution."""
    sid = row['session_id']
    store = authority_persistence(authority)
    if sid is None or row['status'] in {'triage', 'todo'}:
        return {}
    pending = store.admissions.list(session_id=sid)
    admission = next((a for a in pending if a.status in {'started', 'unknown'}), None)
    if admission is None:
        admission = store.admissions.latest_admission(session_id=sid, payload_marker='text')
    if admission is None:
        return {}
    if row['attempt'] and admission.seq <= row['prior_seq']:
        return {}  # a failed triage has no newer admission
    live = authority.sessions.get(sid)
    if live and admission.status == 'started':
        prompt = live.controls.first_waiting(admission.generation)
        if prompt:
            return dict(status='needs_you', detail=(prompt.get('question') or prompt.get('description')
                        or prompt.get('command') or 'Approval required')[:240])
    if admission.status in {'started', 'queued'}:
        return dict(status='running', detail=None)
    stored = store.admissions.settled_result(admission_id=admission.admission_id)
    result = ((stored.result or {}).get('result') or {}) if stored else {}
    successful = admission.status == 'terminal' and admission.outcome == 'completed' and not result.get('failed')
    summary = result.get('error') or result.get('final_response') or admission.outcome or admission.status
    return dict(status='done' if successful else 'needs_you', detail=str(summary)[:240])


def refresh(authority, row, config):
    from hermes_cli import project_pull_request
    if row['session_id'] and authority_persistence(authority).sessions.get(row['session_id']) is None:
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
    changes = session_projection(authority, row)
    link = json.loads(row['pr']) if row['pr'] else None
    if link and link['detail'].lower().startswith('merged') and changes.get('status') == 'done':
        changes['detail'] = link['detail']
    elif link and row['status'] != 'triage' and changes.get('status') != 'running':
        try:
            fresh, state = project_pull_request.inspect(link['repo'], link['number'], config['base_branch'])
            if config['repo'].lower() != fresh['repo'].lower():
                fresh.update(mergeable=False, detail='Project repository changed')
            status = {'MERGED': 'done', 'CLOSED': 'needs_you', 'OPEN': 'pr_open'}[state]
            if changes.get('status') != 'needs_you' or state != 'OPEN':
                changes.update(status=status, detail=fresh['detail'])
            changes['pr'] = json.dumps(fresh)
        except (AuthorityRefusal, OSError, ValueError):
            link.update(mergeable=False, detail='GitHub status unavailable')
            changes.update(pr=json.dumps(link), detail=link['detail'], status='needs_you')
    with database(authority) as db, write_txn(db):
        try:
            return board.card(board.update(db, row, **changes))
        except AuthorityRefusal as exc:
            if exc.reason != 'revision_conflict':
                raise
            return board.card(board.get(db, row['project_id'], row['id']))
