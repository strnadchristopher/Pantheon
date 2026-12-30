"""The picker's "has a user message" rule never reads the whole messages table."""
import time

from persistence.sqlite._holder import StoreHolder
from persistence.sqlite.conversation._store import sessions as store

_PICKER = dict(order_by_last_active=True, compact_rows=True, require_user_message=True, limit=50)


def _seed(conn):
    now = time.time()
    add = "INSERT INTO sessions(id, source, started_at, parent_session_id, end_reason, ended_at) VALUES(?, 'gui', ?, ?, ?, ?)"
    conn.execute(add, ("root", now, None, "compression", now + 1))
    conn.execute(add, ("tip", now + 1, "root", None, None))
    conn.execute(add, ("empty", now, None, "compression", now + 1))
    conn.execute("INSERT INTO messages(session_id, role, content, timestamp) VALUES('tip', 'user', 'hello', ?)", (now + 2,))


def test_a_compressed_chat_is_listed_by_its_lineage_without_indexing_every_message(tmp_path):
    holder = StoreHolder(tmp_path / "state.db")
    try:
        holder._execute_write(_seed)
        ran = []
        real = holder._read_all

        def spy(sql, params=()):
            ran.append((sql, params))
            return real(sql, params)

        holder._read_all = spy
        listed = {row.get("_lineage_root_id") or row["id"] for row in store.list_sessions_rich(holder, **_PICKER)}
        plans = [row[3] for sql, params in ran if "_lin" in sql for row in real("EXPLAIN QUERY PLAN " + sql, params)]
    finally:
        holder.close()
    assert listed == {"root"}
    assert plans
    assert not [step for step in plans if step.startswith("SEARCH m ") and "AUTOMATIC" in step]
    assert not [step for step in plans if step == "SCAN m"]
