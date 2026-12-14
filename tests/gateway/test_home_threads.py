"""Cold Home replay, durable display, and same-session recall against an isolated store."""

import json
from types import SimpleNamespace

import pytest

from agent.activity_ledger import ActivityEvent, ActivityKind, ActivityLedger
from agent.model_metadata import estimate_messages_tokens_rough
from agent.turn_context import substitute_api_content
from gateway.run import _build_gateway_agent_history
from gateway.session_home_threads import BOUNDARY, BOUNDARY_TEXT, prepare_home_history
from persistence.conversation.messages import TranscriptRead, TranscriptView
from persistence_assembly import open_persistence, profile_scope
from tests.fixtures.storage_read import conversation, transcript_rows
from tests.fixtures.storage_seed import seed_messages, seed_session
from tools.session_search_tool import session_search


@pytest.mark.asyncio
async def test_cold_home_replays_a_bounded_digest_and_recalls_archived_topic(tmp_path, monkeypatch):
    now = 1_800_000_000
    monkeypatch.setattr('gateway.session_home_threads.time', SimpleNamespace(time=lambda: now))
    with open_persistence(profile_scope(home=tmp_path)) as store:
        sid = seed_session(store, 'shared-home', 'gui')
        store.sessions.bind_home(sid)
        store.sessions.patch_model_config(sid, {'codex_thread_id': 'old-provider-thread'})
        topic = 'The zephyr migration finished with a successful rollback.'
        seed_messages(store, sid, {'role': 'assistant', 'content': topic, 'timestamp': now - 400})
        ActivityLedger(sid, tmp_path).append(ActivityEvent(ActivityKind.MODEL_FINISHED, 'local', now - 299))

        for index in range(16):
            store.messages.append_completion_note(
                sid, f'admission-{index}', f'Packaging {index} needs review. ' + 'build output ' * 20_000,
                'text', {'completion_note': [f'["cron","route","home:{index}"]'],
                         'home_routine': {'job': 'packaging', 'session': f'run-{index}'}}, role='assistant')

        events, evicted = [], []
        live = SimpleNamespace(route='local-home', event_stream=SimpleNamespace(
            publish=lambda *args, **kwargs: events.append((args, kwargs))))

        async def load(session_id):
            return conversation(store, session_id)

        runner = SimpleNamespace(
            session_authority=SimpleNamespace(persistence=store, sessions={sid: live}),
            async_session_store=SimpleNamespace(load_transcript=load),
            _evict_cached_agent=evicted.append,
        )
        entry = SimpleNamespace(session_id=sid, session_key=live.route)
        history = conversation(store, sid)
        assert await prepare_home_history(runner, entry, history, {}) is history
        assert not events
        now += 2
        later = await prepare_home_history(runner, entry, history, {})
        assert [row['display_kind'] for row in later] == [BOUNDARY]
        assert evicted == [live.route]
        assert events[0][0] == (sid, {'transcript_changed': True})
        assert store.sessions.get_model_config_value(sid, 'codex_thread_id') is None

        replay, _ = _build_gateway_agent_history(later)
        for row in replay:
            substitute_api_content(row)
        replay.append({'role': 'user', 'content': 'What happened to the migration?'})
        assert estimate_messages_tokens_rough(replay) < 2_000
        assert topic in replay[0]['content']
        assert 'job=packaging session=run-15' in replay[0]['content']
        assert 'session_search(session_id="shared-home", query="topic")' in replay[0]['content']

        display = transcript_rows(store, sid, TranscriptRead(view=TranscriptView.DISPLAY))
        assert len(display) == 18
        assert display[0]['content'] == topic
        assert display[-1]['content'] == BOUNDARY_TEXT
        assert display[-1]['display_kind'] == BOUNDARY
        recalled = json.loads(session_search(query='zephyr migration', session_id=sid,
                                            current_session_id=sid, persistence=store))
        assert topic in json.dumps(recalled['results'])
        assert await prepare_home_history(runner, entry, later, {}) is later
