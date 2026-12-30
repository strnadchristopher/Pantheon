"""A worker prune of a long transcript lands instead of failing the card (#150588).

A prune hands the whole kept transcript to the owner in one ``compression.archive`` receipt. The owner
refused any list over 1,000 rows (``invalid_params``), so a long Kanban card failed every prune, on
every retry. Rows are now bounded by the receipt's byte cap only.
"""
import json

from persistence.workers.vocabulary import RECEIPT_PAYLOAD_MAX_BYTES
from tests.persistence_sqlite.workers._runtime_worker import worker as worker  # noqa: PLC0414 -- the self-alias is load-bearing: it suppresses F811 for the pytest fixture parameter shadowing this import


def _long_flushed(store, rows=1200, size=600):
    from agent.transcript_repair import sync_flushed_message_markers
    live = [{'role': 'user' if n % 2 == 0 else 'assistant', 'content': f'{n}:' + 'x' * size} for n in range(rows)]
    for start in range(0, len(live), 300):  # the turn's own flushes: ordinary small appends
        batch = [dict(m) for m in live[start:start + 300]]
        store.append_messages_batch('owned', batch)
        sync_flushed_message_markers(live[start:start + 300], batch)
    return live


def test_prune_of_a_transcript_over_1000_rows_lands(worker):
    _, store = worker
    live = _long_flushed(store)
    sent, apply = [], store._apply

    def record(operation, payload=None, *args, **kwargs):
        if operation == 'compression.archive':
            sent.append((len(payload['messages']), len(json.dumps(payload))))
        return apply(operation, payload, *args, **kwargs)
    store._apply = record
    pruned = [dict(m, content=m['content'][:8] + ' [pruned]') if n % 2 else dict(m) for n, m in enumerate(live)]
    store.archive_and_compact('owned', pruned, held_for_cas=live)
    # One receipt carries every row (over the old 1,000-row cap), still inside the byte cap.
    assert sent and sent[0][0] == 1200 and sent[0][1] < RECEIPT_PAYLOAD_MAX_BYTES
    kept = store.get_messages_as_conversation('owned')
    assert len(kept) == 1200 and kept[1]['content'].endswith('[pruned]') and kept[2]['content'] == live[2]['content']
    assert store.failure is None
    store.append_messages_batch('owned', [{'role': 'user', 'content': 'a later message'}])
    assert store.get_messages_as_conversation('owned')[-1]['content'] == 'a later message'


def test_one_append_of_over_1000_rows_lands(worker):
    _, store = worker
    assert store.append_messages_batch('owned', [{'role': 'user', 'content': f'r{n}'} for n in range(1001)]) == 1001
    assert store.failure is None
    assert len(store.get_messages_as_conversation('owned')) == 1001
