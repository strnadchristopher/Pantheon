"""The compaction handoffs of a page are found by index seeks: neither read walks a long conversation's bodies."""
from contextlib import closing

from persistence.sqlite._holder import StoreHolder
from persistence.sqlite.conversation._store import stored_reads
from persistence.sqlite.conversation._store.sessions import create_session


def _plans(holder, read):
    statements = []
    with holder._read_ctx() as conn:
        conn.set_trace_callback(statements.append)
        read()
        conn.set_trace_callback(None)
        return [str(row[-1]) for sql in statements if '[CONTEXT COMPACTION' in sql
                for row in conn.execute('EXPLAIN QUERY PLAN ' + sql)]


def test_handoff_reads_seek_archived_and_holding_rows_by_timestamp(tmp_path):
    with closing(StoreHolder(tmp_path / 'state.db')) as holder:
        create_session(holder, 's', 'cli')
        with holder._lock:
            holder._conn.execute("INSERT INTO messages (id, session_id, role, content, timestamp, message_uid, active)"
                                 " VALUES (1, 's', 'user', 'hi', 5.0, 'u', 1)")
            holder._conn.commit()
        copies = _plans(holder, lambda: stored_reads.transcript_handoff_rows(holder, [1], ['s']))
        assert any('idx_messages_session_active (session_id=? AND active=? AND timestamp=?' in step for step in copies), copies
        shown = _plans(holder, lambda: stored_reads.transcript_handoffs_shown_before(holder, 's', 9, [('u', 'hi', 5.0)]))
        for table in 'gw':
            assert any(step.startswith(f'SEARCH {table} USING INDEX idx_messages_session (session_id=? AND timestamp=?')
                       for step in shown), shown
