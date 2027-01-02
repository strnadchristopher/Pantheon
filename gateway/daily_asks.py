"""``results.days`` with ``work: true``: each day as what was asked, what shipped and what is still open.

A day lists the asks that finished that day (every thread of a goal under it) and the asks made that day that
are not finished yet, so nothing asked for can quietly go missing. ``gateway/work.py`` owns what an ask is."""
from datetime import datetime
import time

from gateway import work
from gateway.owner_identity import same_owner
from gateway.session_persistence import authority_persistence
from hermes_cli import project_board as board


class Book:
    """Every ask of *owner*: the board's cards and the main agent's handoffs and assignments."""

    def __init__(self, authority, owner):
        from gateway import project_board_sessions as sessions
        self.store, self.now = authority_persistence(authority), time.time()
        self.asks = work.Asks()
        with sessions.database(authority) as db:
            cards = [row for row in db.execute("SELECT * FROM project_cards WHERE status!='todo' AND session_id IS NOT NULL")
                     if same_owner(row['owner'], owner)]
            self.asks.load(db, owner, same_owner, cards, self.now, since=0)
            self.names = dict(db.execute('SELECT id,name FROM projects').fetchall())
        self.made = {}
        for sid, card in self.asks.cards.items():
            ask = self.asks.asked(sid)
            held = self.made.setdefault(self.identity(sid), {
                'title': card['goal'] or card['title'], 'asked': None, 'at': card['created_at'] or card['moved_at'] or 0,
                'session_id': sid, 'project_id': card['project_id'], 'open': False})
            held['asked'] = held['asked'] or (ask['asked'] if ask else None)
            held['at'] = min(held['at'], ask['created_at'] if ask else held['at'])
            if card['status'] != 'done' and not card['dismissed_at']:
                held.update(open=True, session_id=sid)
        for sid, item in self.asks.loose.items():
            if sid in self.asks.cards:
                continue  # a thread the main agent started in a project: its card says it
            self.made[sid] = {'title': item['title'], 'asked': item['asked'], 'at': item['created_at'], 'session_id': sid,
                              'project_id': None, 'open': self._running(sid)}
        for item, _, _ in work.unstarted(self.store, self.asks, self.now):
            self.made['ask:' + item['id']] = {
                'title': item['title'], 'asked': item['asked'], 'at': item['created_at'],
                'session_id': item['session_id'], 'project_id': item['project_id'], 'open': True}

    def _running(self, sid):
        latest = self.store.admissions.latest_admission(session_id=sid, payload_marker='text')
        return latest is not None and latest.status != 'terminal'

    def identity(self, sid):
        card = self.asks.cards.get(sid)
        return f"goal:{card['project_id']}:{card['goal']}" if card and card['goal'] else sid

    def days(self, zone):
        """``{local day: [identity of each ask made that day]}``."""
        found = {}
        for identity, held in self.made.items():
            found.setdefault(datetime.fromtimestamp(held['at'], zone).date(), []).append(identity)
        return found

    def shipped(self, results):
        """One project's finished threads as the asks they belong to, newest first."""
        groups = {}
        for result in results:
            groups.setdefault(self.identity(result['session_id']), []).append(result)
        return [self._ask(identity, members) for identity, members in groups.items()]

    def _ask(self, identity, members):
        held = self.made.get(identity)
        told = [found for result in members if (found := self.asks.result(result['session_id']))]
        return {'id': identity, 'title': (held['title'] if held else members[0]['title'])[:120],
                'asked': held['asked'] if held else None, 'asked_at': float(held['at']) if held else None,
                'kind': next((found['kind'] for found in told if found.get('kind')), None),
                'line': next((found['summary'] for found in told if found.get('summary')), None) or members[0]['outcome'],
                'how': '\n'.join(dict.fromkeys(found['how'] for found in told if found.get('how'))),
                'state': 'review' if any(self.asks.unseen(result['session_id']) for result in members) else 'done',
                'results': members}

    def still_open(self, identities):
        """The asks among *identities* that are not finished, oldest first."""
        rows = sorted((self.made[identity] for identity in identities if self.made[identity]['open']),
                      key=lambda held: held['at'])
        return [{'title': board.whole_line(held['title'], 120), 'asked': held['asked'], 'asked_at': float(held['at']),
                 'session_id': held['session_id'], 'project_id': held['project_id'],
                 'project_name': self.names.get(held['project_id'])} for held in rows]
