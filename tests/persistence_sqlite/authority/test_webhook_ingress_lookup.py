"""A webhook reply finds its destination without reading unrelated admissions: the lookup runs on the gateway loop."""
import json
import sqlite3

from persistence.sqlite._holder import StoreHolder
from persistence.sqlite.authority._admission_owner import webhook_ingress_payloads
from persistence.sqlite.conversation._store.sessions import create_session


def _payload(chat_id, platform='webhook', **extra):
    return {'native_text_v1': {'source': {'platform': platform, 'chat_id': chat_id}, **extra}}


def _admit(holder, rows):
    holder._conn.executemany(
        "INSERT INTO session_admissions (admission_id,request_id,principal_id,target_session_id,lineage_json,"
        "payload_json,payload_digest,intent,status) VALUES (?,?,'p','s','[]',?,'d','queue','terminal')",
        [(key, key, json.dumps(payload)) for key, payload in rows])
    holder._conn.commit()


def test_an_upgraded_store_answers_a_webhook_lookup_without_walking_other_admissions(tmp_path):
    path = tmp_path / 'state.db'
    wanted = _payload('webhook:a', webhook_route='r')
    with StoreHolder(path) as holder:
        create_session(holder, 's', source='webhook')
        _admit(holder, [('wanted', wanted), ('automation', _payload('webhook:a', automation={'kind': 'watch'})),
                        ('other-platform', _payload('webhook:a', platform='telegram'))])
        _admit(holder, [(f'n{i}', _payload(f'webhook:{i}')) for i in range(3000)])
    raw = sqlite3.connect(path)
    raw.execute('DROP INDEX IF EXISTS idx_session_admissions_webhook_chat')  # a store from before the index
    raw.commit()
    raw.close()

    with StoreHolder(path) as holder:
        steps = []
        with holder._read_ctx() as conn:
            conn.set_progress_handler(lambda: steps.append(1), 100)
            try:
                found = webhook_ingress_payloads(holder, 'webhook:a')
            finally:
                conn.set_progress_handler(None, 0)

    assert found == [wanted]
    assert len(steps) < 10, f'{len(steps) * 100} SQLite instructions for one of 3003 admissions'
