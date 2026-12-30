"""``session.list`` decorates its rows with ``project`` and ``unread`` from one batched read; each row's facts
are exactly what the per-row read (``_row_facts``: the session record and its rich-row summary) gives."""
import time
from types import SimpleNamespace

from gateway import session_assist
from persistence.conversation.messages import NewMessage
from persistence.conversation.sessions import NewSession
from tests.fixtures.storage_holder import raw_holder


def test_batched_facts_equal_the_per_row_reads(tmp_path):
    from persistence_assembly import open_persistence, profile_scope
    store = open_persistence(profile_scope(home=tmp_path / 'home'), eager=True)
    try:
        now = time.time()
        cases = {
            'never-read': None,  # no watermark: read
            'marked-unread': 0.0,  # 0: unread
            'read-before-activity': now - 3600,
            'read-after-activity': now + 3600,
            'project-and-unread': 0.0,
            'empty': now - 3600,  # no messages: started_at is its activity
        }
        for sid, read_at in cases.items():
            store.sessions.create(NewSession(session_id=sid, source='cli'))
            if sid != 'empty':
                store.messages.append(sid, NewMessage.from_live({'role': 'user', 'content': sid, 'timestamp': now}))
            raw_holder(store)._execute_write(lambda conn, s=sid, r=read_at: conn.execute(
                'UPDATE sessions SET last_read_at = ?, project_id = ? WHERE id = ?',
                (r, 'proj-1' if s == 'project-and-unread' else None, s)))
        ids = [*cases, 'missing']
        per_row = {sid: session_assist._row_facts(store, sid) for sid in ids}
        assert store.sessions.project_and_unread_batch(ids) == {sid: f for sid, f in per_row.items() if sid != 'missing'}
        assert per_row['missing'] == (None, False)
        assert per_row['project-and-unread'] == ('proj-1', True)
        assert [per_row[s][1] for s in ('never-read', 'marked-unread', 'read-before-activity', 'read-after-activity')] \
            == [False, True, True, False]
    finally:
        store.close()


def test_decorate_rows_uses_the_resolved_compression_tip(tmp_path, monkeypatch):
    rows = [{'session_id': 'root', 'resolved_id': 'tip'}, {'session_id': 'plain'}]
    seen = []

    class Sessions:
        def project_and_unread_batch(self, ids):
            seen.append(list(ids))
            return {'tip': ('p', True), 'plain': (None, False)}

        def get(self, sid):
            return SimpleNamespace(chat_id='root' if sid == 'tip' else sid)

    # The root is a Project Manager; its marker follows the listing to the compression tip.
    meta = SimpleNamespace(list_prefix=lambda prefix: [SimpleNamespace(key=prefix + 'proj-1', value='root')])
    monkeypatch.setattr(session_assist, 'authority_persistence',
                        lambda authority: SimpleNamespace(sessions=Sessions(), state_meta=meta))
    monkeypatch.setattr(session_assist, '_home', lambda authority: tmp_path)
    monkeypatch.setattr('gateway.agent_identity.authority_persistence',
                        lambda authority: SimpleNamespace(scope=SimpleNamespace(profile_dir=tmp_path)))
    out = session_assist.decorate_rows(object(), [dict(r) for r in rows])
    assert seen == [['tip', 'plain']]
    assert [(r['unread'], r.get('project'), r.get('project_manager')) for r in out] == [
        (True, None, 'proj-1'), (False, None, None)]
