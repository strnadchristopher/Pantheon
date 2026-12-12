"""A resume reuses the history it read while the store's display fingerprint holds, and never serves rows a
fresh read would not: a warm resume reads no rows, and every kind of write between two resumes (append,
rewind, in-place rewrite, a column no revision trigger covers, a compaction) is in the next reply.

Real store, authority, local session and ``AuthorityConnection.resume`` (helpers shared with
``test_resume_display_history``).
"""
import json

import pytest

from persistence.conversation.messages import NewMessage
from tests.fixtures.storage_holder import raw_holder
from tests.fixtures.storage_read import transcript_rows
from tests.fixtures.storage_seed import seed_messages
from tests.gateway.test_resume_display_history import SUMMARY, _append, _local_session, _resume

pytestmark = pytest.mark.usefixtures("authority_cwd_in_tmp")


def _shown(reply):
    return [(row['role'], row['content'], row['row_id'], row.get('timestamp'), bool(row.get('archived')))
            for row in reply['messages']]


def _count_reads(monkeypatch):
    from gateway import session_local_recovery as recovery
    reads = []
    real = recovery._live_rows

    def counted(store, target):
        reads.append(target)
        return real(store, target)
    monkeypatch.setattr(recovery, '_live_rows', counted)
    return reads


@pytest.mark.asyncio
async def test_a_warm_resume_reads_no_rows_and_answers_the_same(tmp_path, monkeypatch):
    authority, actor, ref, physical = await _local_session(tmp_path, monkeypatch)
    _append(authority.persistence, physical, 'Q1', 'A1', 'Q2', 'A2')
    reads = _count_reads(monkeypatch)
    first = await _resume(authority, actor, ref, display_projection=True)
    assert reads == [physical]  # one live read: the fence reuses it, nothing moved
    second = await _resume(authority, actor, ref, display_projection=True)
    assert reads == [physical]
    assert second['messages'] == first['messages'] and second['display_messages'] == first['display_messages']


@pytest.mark.asyncio
async def test_every_write_between_two_resumes_is_in_the_next_reply(tmp_path, monkeypatch):
    authority, actor, ref, physical = await _local_session(tmp_path, monkeypatch)
    db = authority.persistence
    _append(db, physical, 'Q1', 'A1', 'Q2', 'A2')

    async def fresh_equal():
        """The reply equals one computed with the cache cleared (a cold read)."""
        from gateway import session_local_recovery as recovery
        warm = await _resume(authority, actor, ref, display_projection=True)
        recovery._prepared.clear()
        cold = await _resume(authority, actor, ref, display_projection=True)
        assert _shown(warm) == _shown(cold) and warm['display_messages'] == cold['display_messages']
        return warm

    await _resume(authority, actor, ref)
    _append(db, physical, 'Q3')  # an append
    assert [r[1] for r in _shown(await fresh_equal())][-1] == 'Q3'
    ids = [m['id'] for m in transcript_rows(db, physical)]
    db.messages.set_user_message_content(physical, ids[0], 'Q1 rewritten')  # an in-place rewrite
    assert _shown(await fresh_equal())[0][1] == 'Q1 rewritten'
    db.messages.deactivate_message(physical, ids[-1])  # a rewind
    assert 'Q3' not in [r[1] for r in _shown(await fresh_equal())]
    # A column no transcript_revision trigger covers, written in place.
    raw_holder(db)._execute_write(lambda conn: conn.execute('UPDATE messages SET timestamp = 12345 WHERE id = ?',
                                                            (ids[1],)))
    assert _shown(await fresh_equal())[1][3] == 12345
    db.messages.compact(physical, [NewMessage.from_live({'role': 'user', 'content': SUMMARY})])  # a compaction
    shown = _shown(await fresh_equal())
    assert shown[-1][1] == SUMMARY and all(archived for *_, archived in shown[:-1])


@pytest.mark.asyncio
async def test_a_write_after_the_prepare_is_read_again_by_the_locked_read(tmp_path, monkeypatch):
    """The off-loop prepare's rows are reused under the attach only while the fingerprint holds."""
    from gateway import session_local_recovery as recovery
    authority, actor, ref, physical = await _local_session(tmp_path, monkeypatch)
    db = authority.persistence
    _append(db, physical, 'Q1', 'A1')
    real = recovery.prepare_history

    async def prepare_then_write(authority_, ref_):
        prepared = await real(authority_, ref_)
        ids = [m['id'] for m in transcript_rows(db, physical)]
        db.messages.set_user_message_content(physical, ids[0], 'Q1 raced')
        seed_messages(db, physical, {'role': 'user', 'content': 'RACED'})
        return prepared
    monkeypatch.setattr(recovery, 'prepare_history', prepare_then_write)
    contents = [r[1] for r in _shown(await _resume(authority, actor, ref))]
    assert contents == ['Q1 raced', 'A1', 'RACED']


def test_the_fingerprint_moves_on_writes_no_revision_trigger_sees(tmp_path):
    from persistence_assembly import open_persistence, profile_scope
    store = open_persistence(profile_scope(home=tmp_path / 'home'), eager=True)
    try:
        from persistence.conversation.sessions import NewSession
        store.sessions.create(NewSession(session_id='s', source='cli'))
        ids = seed_messages(store, 's', {'role': 'user', 'content': 'a'}, {'role': 'assistant', 'content': 'b'})
        seen = {store.messages.display_fingerprint('s')}
        assert store.messages.display_fingerprint('s') in seen  # stable while nothing moves
        for column, value in [('timestamp', 99.0), ('display_order', 7), ('display_identity', 'x'),
                              ('message_uid', 'uid-x'), ('compacted', 1), ('active', 0)]:
            raw_holder(store)._execute_write(
                lambda conn, c=column, v=value: conn.execute(f'UPDATE messages SET {c} = ? WHERE id = ?', (v, ids[0])))
            current = store.messages.display_fingerprint('s')
            assert current not in seen, column
            seen.add(current)
    finally:
        store.close()


def test_lazy_archive_sizing_matches_measuring_every_row():
    from gateway import session_local_recovery as recovery

    def eager(live_rows, display):  # the sizing before the lazy budget
        live = {row['_row_id'] for row in live_rows}
        kept, used, truncated = [], sum(len(json.dumps(row, default=str)) for row in live_rows), False
        for row in reversed(display):
            if row['_row_id'] not in live:
                used += len(json.dumps(row, default=str))
                truncated = truncated or used > recovery.RESUME_HISTORY_BYTES
                if truncated:
                    continue
            kept.append(row)
        return kept[::-1], truncated

    big = 'x' * (600 * 1024)
    live = [{'_row_id': i, 'content': big if i % 3 == 0 else 'live'} for i in range(10, 16)]
    for archived in (0, 1, 4, 12):
        display = [{'_row_id': i, 'content': big} for i in range(archived)] + live
        assert recovery._fit_archive(live, display) == eager(live, display), archived


@pytest.mark.asyncio
async def test_a_sidebar_read_ahead_leaves_the_resume_nothing_to_read(tmp_path, monkeypatch):
    from gateway import session_local_recovery as recovery
    authority, actor, ref, physical = await _local_session(tmp_path, monkeypatch)
    _append(authority.persistence, physical, 'Q1', 'A1', 'Q2', 'A2')
    recovery._prepared.clear()
    recovery.warm_recent(authority, [(ref.session_id, None), ('not-a-chat', None)])
    reads = _count_reads(monkeypatch)
    reply = await _resume(authority, actor, ref, display_projection=True)
    assert reads == [] and [r[1] for r in _shown(reply)] == ['Q1', 'A1', 'Q2', 'A2']
    _append(authority.persistence, physical, 'Q3')  # moved since the read-ahead: read again
    assert [r[1] for r in _shown(await _resume(authority, actor, ref))][-1] == 'Q3'
    assert reads == [physical]


def test_a_resume_during_a_read_ahead_waits_for_it_instead_of_reading_twice(tmp_path, monkeypatch):
    import threading
    from gateway import session_local_recovery as recovery
    from persistence_assembly import open_persistence, profile_scope
    from persistence.conversation.sessions import NewSession
    store = open_persistence(profile_scope(home=tmp_path / 'home'), eager=True)
    try:
        store.sessions.create(NewSession(session_id='s', source='cli'))
        seed_messages(store, 's', {'role': 'user', 'content': 'a'}, {'role': 'assistant', 'content': 'b'})
        recovery._prepared.clear()
        started, release, reads = threading.Event(), threading.Event(), []
        real = recovery._read_prepared

        def slow(*args):
            reads.append(args[1])
            started.set()
            release.wait(5)
            return real(*args)
        monkeypatch.setattr(recovery, '_read_prepared', slow)
        results = []
        first = threading.Thread(target=lambda: results.append(recovery.prepared_rows(store, 's')))
        first.start()
        assert started.wait(5)
        second = threading.Thread(target=lambda: results.append(recovery.prepared_rows(store, 's')))
        second.start()
        release.set()
        first.join(5)
        second.join(5)
        assert reads == ['s'] and len(results) == 2 and results[0] is results[1]
    finally:
        store.close()
