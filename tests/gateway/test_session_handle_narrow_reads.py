"""Loop-side session reads cost what they return, not what the row stores."""
import json
import tracemalloc

import pytest

from cron import jobs
from gateway.project_board_sessions import named_card
from gateway.session_contract import SessionRef
from persistence.core.errors import AuthorityRefusal
from persistence.sqlite.conversation._store.sessions import update_system_prompt
from tests.fakes.cron_owner import admit_fire, cron_owner
from tests.fixtures.storage_holder import raw_holder

_STORED = 2_000_000  # bytes of stored prompt and tool pin


@pytest.mark.asyncio
async def test_handle_and_card_title_do_not_load_the_stored_prompt_or_tool_pin(tmp_path, monkeypatch):
    owner = cron_owner(tmp_path, monkeypatch)
    # A board card's thread has its agent on record; the lineage walk for an unnamed one is not under test.
    monkeypatch.setattr('gateway.project_board_sessions.agent_name', lambda *_: 'Ada')
    job = jobs.create_job(prompt='report', schedule='every 1h', deliver='local')['id']
    sid, _fire = await admit_fire(owner, job)
    db = raw_holder(owner.persistence)
    pin = {'version': 'v', 'tools': [{'name': 'x', 'description': 'd' * (_STORED // 2)}]}
    update_system_prompt(db, sid, 'p' * (_STORED // 2), tool_pin=pin)
    owner.persistence.sessions.set_title(sid, 'Nightly report')
    ref = SessionRef(owner.profile_id, sid)
    record = owner.persistence.sessions.get(sid)
    assert len(record.system_prompt) + len(json.dumps(record.tool_pin)) > _STORED

    tracemalloc.start()
    try:
        handle = owner._handle(ref)
        card = named_card(owner, {'session_id': sid, 'status': 'done', 'title': 'saved'})
        _current, peak = tracemalloc.get_traced_memory()
    finally:
        tracemalloc.stop()

    assert (handle.revision, handle.execution_generation) == (record.runtime_revision, record.runtime_generation)
    assert card['title'] == 'Nightly report'
    assert peak < _STORED // 4, f'{peak} bytes allocated'
    with pytest.raises(AuthorityRefusal, match='not_found'):
        owner._handle(SessionRef(owner.profile_id, 'local-missing'))
