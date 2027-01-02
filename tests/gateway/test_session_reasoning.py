"""``session.transcript`` with ``reasoning: 'omit'`` and ``session.reasoning``: reasoning read when it is opened."""
import json

import pytest

from tests.gateway.test_session_mutation_model_busy import _owner
from tests.gateway.test_session_stored_reads import _append, _call


@pytest.mark.asyncio
async def test_a_page_leaves_reasoning_out_and_one_row_reads_it_back(tmp_path, monkeypatch):
    from gateway.session_controls import AuthorityConnection
    from gateway.session_local_recovery import transcript_target

    async def handle(event):
        return 'ok'
    store, db, authority, owner, ref = _owner(tmp_path, monkeypatch, handle)
    try:
        target = transcript_target(authority, ref)
        signature = 'S' * 5000
        _append(db, target, 'user', 'question')
        _append(db, target, 'assistant', 'plain', reasoning='Look first', reasoning_content='Look first',
                reasoning_details=[{'type': 'reasoning.text', 'text': 'Look first', 'signature': signature}])
        _append(db, target, 'assistant', 'nested', reasoning_details=[{'type': 'native_assistant', 'messages': [
            {'content': [{'type': 'thinking', 'thinking': 'Check carefully', 'signature': signature},
                         {'type': 'text', 'text': 'nested'}]}]}])
        _append(db, target, 'assistant', 'sealed', reasoning_details=[{'type': 'reasoning.encrypted', 'data': signature}])
        # A replay envelope with nothing to read: its text is the answer, its thinking is signature only.
        _append(db, target, 'assistant', 'replay', reasoning_details=[{'type': 'native_assistant', 'messages': [
            {'content': [{'type': 'thinking', 'thinking': '', 'signature': signature},
                         {'type': 'text', 'text': 'replay'}]}]}])
        _append(db, target, 'assistant', 'silent')

        async def rows(**extra):
            return (await _call(owner, 'session.transcript', session_id=ref.session_id, **extra))['result']['rows']
        page = {row['text']: row for row in await rows(reasoning='omit')}
        assert signature not in json.dumps(page) and 'Look first' not in json.dumps(page)
        assert [text for text, row in page.items() if row.get('has_reasoning')] == ['plain', 'nested']
        # Without the option a row has its readable thinking once, and nothing that is only for the provider.
        full = {row['text']: row for row in await rows()}
        assert signature not in json.dumps(full) and json.dumps(full).count('Look first') == 1
        assert full['nested']['reasoning'] == 'Check carefully' and 'reasoning' not in full['sealed']
        assert full['plain']['reasoning'] == 'Look first' and 'has_reasoning' not in full['plain']

        async def read(row_id, connection=owner):
            return await _call(connection, 'session.reasoning', session_id=ref.session_id, row_id=row_id)
        for text, expected in (('plain', 'Look first'), ('nested', 'Check carefully'), ('sealed', ''), ('replay', ''), ('silent', '')):
            row_id = page[text]['row_id']
            assert (await read(row_id))['result'] == {'row_id': row_id, 'reasoning': expected}
        assert ref.session_id not in owner.subscriptions

        assert (await read(10 ** 9))['error']['data']['reason'] == 'not_found'
        assert (await read(True))['error']['data']['reason'] == 'invalid_params'
        other = AuthorityConnection(authority, object(), {'user_id': 'someone-else'})
        assert (await read(page['plain']['row_id'], other))['error']['data']['reason'] == 'permission_denied'
        await other.close()
        refused = await _call(owner, 'session.transcript', session_id=ref.session_id, reasoning='full')
        assert refused['error']['data']['reason'] == 'invalid_params', refused
    finally:
        await owner.close()
        store.close_all_db_handles()


@pytest.mark.asyncio
async def test_another_conversations_row_is_not_found(tmp_path, monkeypatch):
    from gateway.session_local_recovery import transcript_target
    from tests.fixtures.storage_seed import seed_session

    async def handle(event):
        return 'ok'
    store, db, authority, owner, ref = _owner(tmp_path, monkeypatch, handle)
    try:
        _append(db, transcript_target(authority, ref), 'user', 'mine')
        seed_session(db, 'someone-elses', source='cli')
        _append(db, 'someone-elses', 'assistant', 'theirs', reasoning='Private')
        row_id = int(db.messages.latest_row_id('someone-elses', role='assistant'))
        reply = await _call(owner, 'session.reasoning', session_id=ref.session_id, row_id=row_id)
        assert reply['error']['data']['reason'] == 'not_found', reply
    finally:
        await owner.close()
        store.close_all_db_handles()


def test_public_commentary_never_reads_as_reasoning():
    from gateway.session_reasoning import reasoning_text
    assert reasoning_text({'display_reasoning': '', 'reasoning': 'Public commentary'}) == ''
