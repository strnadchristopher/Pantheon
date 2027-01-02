"""Which project threads belong to one request, and when the whole request is done.

A request is one turn of the Project Manager: every thread it starts there shares the turn's admission id
(``project_cards.request``). A card nobody grouped (started by hand on the board) is a request of its own.
"""

#: Still being worked on. An open pull request is waiting to land, not working.
_WORKING = {'triage', 'running', 'needs_you'}


def key(row):
    """What a card is told with: everything that serves its goal, as the work list shows it (``gateway/work.py``)."""
    return 'goal:' + row['goal'] if row['goal'] else row['request'] or 'card:' + row['id']


def for_send(db, row, turn):
    """The request a follow-up to *row*'s thread belongs to: the one still open, else the new *turn*."""
    if row['request'] and any(card['status'] != 'done' for card in _members(db, row['project_id'], row['request'])):
        return row['request']
    return turn


def _members(db, pid, request):
    return db.execute("SELECT id,status FROM project_cards WHERE project_id=? AND request=? AND status!='todo' "
                      'AND dismissed_at IS NULL',
                      (pid, request)).fetchall()


def others_working(db, pid, cid):
    """Whether another thread of card *cid*'s request has not finished yet."""
    row = db.execute('SELECT request FROM project_cards WHERE project_id=? AND id=?', (pid, cid)).fetchone()
    return bool(row and row['request']) and any(
        card['id'] != cid and card['status'] in _WORKING for card in _members(db, pid, row['request']))


def finished(cards):
    """The groups of *cards* (one project's, each with ``request``) whose every card is done."""
    groups = {}
    for card in cards:
        if card['status'] != 'todo':
            groups.setdefault(card['request'], []).append(card)
    return [group for group in groups.values() if all(card['status'] == 'done' for card in group)]
