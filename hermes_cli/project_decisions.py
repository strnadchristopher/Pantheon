"""A project's decision ledger: what was decided and why, kept beside the project in its profile.

Rows live in the profile's ``projects.db`` (``project_decisions``) and are removed with their
project. A correction is a compare-and-swap on ``revision``; a dismissal keeps the row (it can be
restored) and leaves the default listing.
"""
import time

from hermes_cli.sqlite_util import write_txn
from persistence.core.errors import AuthorityRefusal

DECISION_LIMIT = 500
RATIONALE_LIMIT = 2000
_ACTIONS = {'dismiss', 'restore'}


def now():
    return int(time.time())


def decision(row):
    values = dict(row)
    values.pop('owner', None)
    return values


def _project(db, pid):
    if db.execute('SELECT 1 FROM projects WHERE id=?', (pid,)).fetchone() is None:
        raise AuthorityRefusal('not_found')


def _owned(row, actor):
    from gateway.owner_identity import same_owner
    return 'session:operator' in actor.capabilities or same_owner(row['owner'], actor.subject)


def get(db, pid, did):
    row = db.execute('SELECT * FROM project_decisions WHERE project_id=? AND id=?', (pid, did)).fetchone()
    if row is None:
        raise AuthorityRefusal('not_found')
    return row


def listing(db, actor, pid, include_dismissed=False):
    """The project's decisions, most recently changed first; dismissed ones only on request."""
    _project(db, pid)
    rows = db.execute('SELECT * FROM project_decisions WHERE project_id=? ORDER BY updated_at DESC, rowid DESC',
                      (pid,))
    return [decision(row) for row in rows
            if _owned(row, actor) and (include_dismissed or row['dismissed_at'] is None)]


def _text(value, field, limit, required):
    text = value.strip()
    if (required and not text) or len(text) > limit:
        raise AuthorityRefusal('invalid_params', field=field)
    return text


def _swap(db, row, **changes):
    changes['updated_at'] = now()
    assignments = ', '.join(f'{key}=?' for key in changes)
    updated = db.execute(f'UPDATE project_decisions SET {assignments}, revision=revision+1 '
                         'WHERE project_id=? AND id=? AND revision=?',
                         (*changes.values(), row['project_id'], row['id'], row['revision']))
    if updated.rowcount != 1:
        raise AuthorityRefusal('revision_conflict')
    return get(db, row['project_id'], row['id'])


def save(db, actor, pid, did, revision, text, rationale):
    """Record a decision (``revision`` None) or correct an active one at ``revision``."""
    if not did.strip():
        raise AuthorityRefusal('invalid_params', field='id')
    text = _text(text, 'decision', DECISION_LIMIT, True)
    rationale = _text(rationale, 'rationale', RATIONALE_LIMIT, False)
    with write_txn(db):
        _project(db, pid)
        if revision is None:
            stamp = now()
            inserted = db.execute(
                'INSERT OR IGNORE INTO project_decisions(project_id,id,owner,decision,rationale,created_at,updated_at) '
                'VALUES(?,?,?,?,?,?,?)', (pid, did, actor.subject, text, rationale, stamp, stamp))
            if not inserted.rowcount:
                raise AuthorityRefusal('revision_conflict')
            return decision(get(db, pid, did))
        row = get(db, pid, did)
        if not _owned(row, actor):
            raise AuthorityRefusal('permission_denied')
        if row['revision'] != revision:
            raise AuthorityRefusal('revision_conflict')
        if row['dismissed_at'] is not None:
            raise AuthorityRefusal('invalid_params', detail='Restore the decision before correcting it')
        return decision(_swap(db, row, decision=text, rationale=rationale))


def act(db, actor, pid, did, revision, action):
    if action not in _ACTIONS:
        raise AuthorityRefusal('invalid_params', field='action')
    with write_txn(db):
        _project(db, pid)
        row = get(db, pid, did)
        if not _owned(row, actor):
            raise AuthorityRefusal('permission_denied')
        if row['revision'] != revision:
            raise AuthorityRefusal('revision_conflict')
        dismissed = row['dismissed_at'] is not None
        if dismissed == (action == 'dismiss'):
            # Already in the requested state: a retried action is not a second change.
            return decision(row)
        return decision(_swap(db, row, dismissed_at=now() if action == 'dismiss' else None))
