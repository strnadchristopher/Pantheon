"""Profile-local board metadata. Conversation history and execution belong to the session authority."""
import json
import re
import time
import unicodedata
from pathlib import Path

from hermes_cli import project_pull_request
from hermes_cli.github_pr_preview import PrPreviewError, validate_pr_ref
from hermes_cli.sqlite_util import write_txn
from persistence.core.errors import AuthorityRefusal


# The project's quick check is text for the agent: guidance names it, and the agent runs it through
# its terminal tool under the normal approval policy. The gateway never executes it; a stored
# command the gateway ran would be a new way to run code.
QUICK_CHECK_MAX = 200
# Control characters, invisible format characters (bidi overrides included) and line breaks.
_NOT_ONE_LINE = {'Cc', 'Cf', 'Cs', 'Co', 'Cn', 'Zl', 'Zp'}


def valid_quick_check(value):
    """One line of at most ``QUICK_CHECK_MAX`` characters with nothing hidden in it."""
    return (len(value) <= QUICK_CHECK_MAX and value == value.strip()
            and not any(unicodedata.category(ch) in _NOT_ONE_LINE for ch in value))


def detected_quick_check(root):
    """The repository's own quick check (``scripts/quick-check``) in the project folder, if any."""
    try:
        return 'scripts/quick-check' if root and (Path(root) / 'scripts' / 'quick-check').is_file() else ''
    except OSError:
        return ''


def settings(db, pid=None):
    global_row = db.execute("SELECT value FROM project_meta WHERE key='open_prs'").fetchone()
    values = dict(repo='', base_branch='', pr_mode='inherit', quick_check='')
    if pid is not None:
        row = db.execute("SELECT repo, base_branch, pr_mode, quick_check FROM projects WHERE id=?",
                         (pid,)).fetchone()
        if row is None:
            raise AuthorityRefusal('not_found')
        values.update({key: row[key] or default for key, default in values.items()})
    return dict(open_prs=global_row is None or global_row[0] == 'on', **values)


def configure(db, pid, changes):
    with write_txn(db):
        settings(db, pid)
        for key, value in changes.items():
            if pid is None and key == 'open_prs' and type(value) is bool:
                db.execute("INSERT OR REPLACE INTO project_meta VALUES ('open_prs', ?)", ('on' if value else 'off',))
                continue
            if pid is None or key not in {'base_branch', 'repo', 'pr_mode', 'quick_check'} or not isinstance(value, str):
                raise AuthorityRefusal('invalid_params', field=key)
            if key == 'repo' and value:
                try:
                    owner, repo = value.split('/')
                    if validate_pr_ref(owner, repo, 1)[:2] != (owner, repo):
                        raise ValueError()
                except (ValueError, PrPreviewError) as exc:
                    raise AuthorityRefusal('invalid_params', field=key) from exc
            if key == 'base_branch' and value and (value.startswith(('-', '/', '.')) or value.endswith(('/', '.'))
                    or re.search(r'[\s\x00-\x1f~^:?*\[\\]|\.\.|//|@\{|(?:^|/)\.|\.lock(?:/|$)', value)):
                raise AuthorityRefusal('invalid_params', field=key)
            if key == 'pr_mode' and value not in {'inherit', 'on', 'off'}:
                raise AuthorityRefusal('invalid_params', field=key)
            if key == 'quick_check' and not valid_quick_check(value):
                raise AuthorityRefusal('invalid_params', field=key)
            db.execute(f'UPDATE projects SET {key}=? WHERE id=?', (value, pid))
        return settings(db, pid)


BOARD_GUIDANCE = ('This chat is a project board task. When your turn ends its card waits in Needs You unless you call '
                  'desktop_project complete, which moves it to Done. Before every final reply, decide which one is true. '
                  'Call complete when the work is finished and verified (for a code change: its quick check passed) and '
                  'the user has nothing left to decide, answer, approve or review. A closing instruction counts: when '
                  'the user has seen the result and asks only to file, save, send, clean up or drop it, do that and '
                  'call complete in the same turn. A short confirmation, or an optional extra you could offer, is not a '
                  'reason to wait. Leave the card in Needs You when you ask a question, are blocked, or deliver '
                  'something the user has not seen yet: a first result or new version, a research report, review '
                  'findings or a proposal. A new message from the user reopens a completed card. A pull '
                  'request you open moves the card to PR Open, and to Done once merged. One opened other than by '
                  'gh pr create, the GitHub pulls API or a GitHub tool needs desktop_project link_pr with its number.')


def guidance(config, on_board=False, detected_check=''):
    """Repo policy for any project chat, plus how a board task's card is settled.

    ``detected_check`` is the repository's own quick check (``detected_quick_check``); the project's
    ``quick_check`` setting wins over it. Either is named as text: the agent runs it, never the gateway."""
    parts = []
    if config['repo']:
        repo, branch = config['repo'], config['base_branch'] or "the repository's default branch"
        enabled = config['pr_mode'] == 'on' or (config['pr_mode'] == 'inherit' and config['open_prs'])
        default = ('open a pull request (one you open in this repository is linked to this chat automatically)'
                   if enabled else 'edit directly in the workspace')
        parts.append(f'For code changes in {repo} (base: {branch}), the project default is to {default}. '
                     'Explicit user instructions take precedence. Direct edits do not authorize a push or deployment.')
        if enabled:
            command = config.get('quick_check') or detected_check
            check = (f'run the quick check (`{command}`)' if command
                     else 'run the narrowest check that covers the files you changed')
            parts.append(f'Make the change, {check}, open the pull request, and run heavier verification '
                         '(full test suites, builds, UI journeys) only when the user asks.')
    if on_board:
        parts.append(BOARD_GUIDANCE)
    return ' '.join(parts)


PROJECT_NOTES_LIMIT = 4000
#: How the id of a card starts when a Project Manager handed the work out (``project_thread``).
ASSIGNED_CARD = 'thread-'
#: The longest goal a card stores: a heading in a narrow sidebar.
GOAL_MAX = 60


def project_notes(db, pid, text=None):
    if text is not None:
        if len(text) > PROJECT_NOTES_LIMIT or '\x00' in text:
            raise AuthorityRefusal('invalid_params', field='text')
        with write_txn(db):
            db.execute('UPDATE projects SET manager_notes=? WHERE id=? AND archived=0', (text, pid))
    row = db.execute('SELECT manager_notes FROM projects WHERE id=? AND archived=0', (pid,)).fetchone()
    if row is None:
        raise AuthorityRefusal('not_found', field='project_id')
    return (row['manager_notes'] or '')[:PROJECT_NOTES_LIMIT]


def title(body):
    return (body.strip().splitlines() or ['Untitled'])[0].lstrip('#').strip()[:120] or 'Untitled'


def goal(text):
    """The goal as it is stored: one line, or ``None`` for work that stands alone."""
    return ' '.join(text.split()) or None


def rename_goal(db, row, name):
    """Give every card that shares *row*'s goal the new *name* in one write, so its group never splits."""
    with write_txn(db):
        row = get(db, row['project_id'], row['id'])
        if not row['goal'] or not name:
            raise AuthorityRefusal('invalid_params', field='goal')
        for held in db.execute('SELECT * FROM project_cards WHERE project_id=? AND goal=?',
                               (row['project_id'], row['goal'])).fetchall():
            update(db, held, goal=name)
        return get(db, row['project_id'], row['id'])


def needs_title(body):
    """A To Do written as a request rather than a name: a heading or a short single line already names it."""
    lines = [line.strip() for line in body.strip().splitlines() if line.strip()]
    if not lines or lines[0].startswith('#'):
        return False
    return len(lines) > 1 or len(lines[0].split()) > 7 or len(lines[0]) > 60


def project_name(db, pid):
    row = db.execute('SELECT name FROM projects WHERE id=?', (pid,)).fetchone()
    return row['name'] if row is not None else None


def name_todo(db, pid, cid, body, name):
    """Give a still-unchanged To Do its generated title. A title is derived, so the revision clients
    fence their edits on stays put and an edit typed meanwhile is not refused."""
    with write_txn(db):
        return db.execute("UPDATE project_cards SET title=? WHERE project_id=? AND id=? AND status='todo' AND body=?",
                          (name[:120], pid, cid, body)).rowcount == 1


_TAG = re.compile(r'::[a-z][\w-]*(?:\{[^}]*\}?)?|MEDIA:\S*')
_ENDS = ('.', '!', '?')


def whole_line(text, limit=None):
    """*text* on one line, without the tags only a chat can draw, never ending mid-word. Text past *limit*
    keeps the whole sentences that fit, or ends on an ellipsis when those say little. An ask for the person
    is given no limit: he reads all of it."""
    line = ' '.join(_TAG.sub(' ', text or '').split())
    if limit is None or len(line) <= limit:
        return line
    kept = ''
    for sentence in re.split(r'(?<=[.!?])\s+', line):
        longer = f'{kept} {sentence}'.strip()
        if len(longer) > limit or not sentence.endswith(_ENDS):
            break
        kept = longer
    return kept if len(kept) > limit // 3 else line[:limit - 1].rsplit(' ', 1)[0].rstrip(' ,:;-') + '…'


def card(row):
    values = dict(row)
    for key in ('owner', 'attempt', 'prior_seq', 'create_key', 'completed_by', 'completed_seq', 'scan_mark',
                'chat_archived', 'request'):
        values.pop(key, None)
    values['pr'] = json.loads(values['pr']) if values['pr'] else None
    if values['status'] == 'needs_you' and values['detail']:
        values['detail'] = whole_line(values['detail'])
    # The stored file name stays on the gateway.
    values['attachments'] = [{key: item[key] for key in ('id', 'name', 'kind', 'size')} for item in attachments(row)]
    return values


def attachments(row):
    """The files a task carries to its chat when it starts: ``[{id, name, kind, size, file}]``."""
    raw = row['attachments'] if 'attachments' in row.keys() else None
    return json.loads(raw) if raw else []


def get(db, pid, cid):
    row = db.execute('SELECT * FROM project_cards WHERE project_id=? AND id=?', (pid, cid)).fetchone()
    if row is None:
        raise AuthorityRefusal('not_found')
    return row


def now():
    return int(time.time())


def update(db, row, **changes):
    """Compare and swap a card, including an observer's update against an intervening user action."""
    changes = {k: v for k, v in changes.items() if row[k] != v}
    if 'status' in changes:
        changes['moved_at'] = now()
        # Work that leaves Done (reopened, continued) comes back to the board.
        changes['dismissed_at'] = None
    if changes:
        assignments = ', '.join(f'{key}=?' for key in changes)
        updated = db.execute(f'UPDATE project_cards SET {assignments}, revision=revision+1 '
                             'WHERE project_id=? AND id=? AND revision=?',
                             (*changes.values(), row['project_id'], row['id'], row['revision']))
        if updated.rowcount != 1:
            raise AuthorityRefusal('revision_conflict')
    return get(db, changes.get('project_id', row['project_id']), row['id'])


def require_revision(row, revision):
    if row['revision'] != revision:
        raise AuthorityRefusal('revision_conflict')


def save(db, actor, pid, cid, revision, body, *, name=None, goal=None):
    from gateway.owner_identity import same_owner
    if not cid.strip() or not body.strip() and revision is None:
        raise AuthorityRefusal('invalid_params')
    with write_txn(db):
        settings(db, pid)
        if revision is None:
            inserted = db.execute(
                "INSERT OR IGNORE INTO project_cards(project_id,id,owner,title,body,status,created_at,moved_at,goal) "
                "VALUES(?,?,?,?,?,'todo',?,?,?)",
                (pid, cid, actor.subject, name or title(body), body, now(), now(), goal))
            if not inserted.rowcount:
                raise AuthorityRefusal('revision_conflict')
        row = get(db, pid, cid)
        if not same_owner(row['owner'], actor.subject) and 'session:operator' not in actor.capabilities:
            raise AuthorityRefusal('permission_denied')
        if revision is not None:
            require_revision(row, revision)
            if row['status'] != 'todo':
                raise AuthorityRefusal('invalid_params', detail='Only To Do items can be edited')
            if row['body'] != body:
                row = update(db, row, body=body, title=title(body))
        return card(row)


def delete(db, actor, pid, cid):
    """Remove a To Do card. Its linked chat, if any, stays a regular project chat.
    Returns the deleted row (its files are the caller's to remove), or ``None`` when it was gone."""
    from gateway.owner_identity import same_owner
    with write_txn(db):
        settings(db, pid)
        row = db.execute('SELECT * FROM project_cards WHERE project_id=? AND id=?', (pid, cid)).fetchone()
        if row is None:
            return None
        if not same_owner(row['owner'], actor.subject) and 'session:operator' not in actor.capabilities:
            raise AuthorityRefusal('permission_denied')
        if row['status'] != 'todo':
            raise AuthorityRefusal('invalid_params', detail='Only To Do items can be deleted')
        db.execute('DELETE FROM project_cards WHERE project_id=? AND id=?', (pid, cid))
        return row


def link_pull_request(db, pid, sid, number, *, accept_merged=False):
    """Link pull request *number* to the session's card. ``accept_merged`` is for a pull request
    the chat itself opened: one merged before the board next looked still settles the card."""
    config = settings(db, pid)
    if not config['repo']:
        raise ValueError('Configure the project repository first')
    link, state = project_pull_request.inspect(config['repo'], number, config['base_branch'])
    allowed = {'OPEN', 'MERGED'} if accept_merged else {'OPEN'}
    if state not in allowed or (config['base_branch'] and link['base'] != config['base_branch']):
        raise ValueError('The pull request must be open against the project base branch')

    def current_link():
        # This is an agent path: never read a user's draft or its title.
        row = db.execute("SELECT pr FROM project_cards WHERE session_id=? AND project_id=? AND status!='todo'",
                         (sid, pid)).fetchone()
        if row is None:
            raise ValueError('Project chat was moved or stopped')
        return row['pr']

    previous = current_link()
    if previous:
        old = json.loads(previous)
        if (old['repo'], old['number']) != (link['repo'], number):
            # A regular follow-up may beat the first board poll after an external close or merge.
            _, old_state = project_pull_request.inspect(old['repo'], old['number'], config['base_branch'])
            if old_state not in {'CLOSED', 'MERGED'}:
                raise ValueError('The chat already has a linked pull request')
    with write_txn(db):
        if settings(db, pid) != config:
            raise ValueError('Project settings changed while checking the pull request')
        value = json.dumps(link)
        current = current_link()
        if current and current not in (previous, value):
            raise ValueError('The linked pull request changed while checking it')
        if value != current:
            db.execute('UPDATE project_cards SET pr=?, revision=revision+1 WHERE session_id=?', (value, sid))
    return link
