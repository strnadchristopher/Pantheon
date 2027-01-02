"""Cold Home replay, durable display, and same-session recall against an isolated store."""

import json
from datetime import datetime
from types import SimpleNamespace
from zoneinfo import ZoneInfo

import pytest

from agent.activity_ledger import ActivityEvent, ActivityKind, ActivityLedger
from agent.model_metadata import estimate_messages_tokens_rough
from agent.turn_context import substitute_api_content
from gateway.run import _build_gateway_agent_history
from gateway.session_home_threads import prepare_home_history
from gateway.session_local_recovery import local_history
from gateway.session_stored_reads import read_page
from gateway.session_transcript import TranscriptReadError
from persistence.conversation.messages import TranscriptRead, TranscriptView
from persistence_assembly import open_persistence, profile_scope
from session_rules.turns import HOME_HISTORY_DIGEST
from tests.fixtures.storage_read import conversation, transcript_rows
from tests.fixtures.storage_seed import seed_messages, seed_session
from tools.session_search_tool import session_search


def test_home_task_and_routine_survive_two_digests():
    from gateway.session_home_threads import _digest

    rows = [{'role': 'assistant', 'content': f'{kind} complete', 'display_metadata': {
        'completion_note': ['["cron","note"]'], f'home_{kind}': {'session': f'{kind}-id'},
    }} for kind in ('task', 'routine')]
    first = _digest('shared-home', rows)
    second = _digest('shared-home', [{'display_kind': HOME_HISTORY_DIGEST, 'api_content': first}])
    for digest in (first, second):
        for kind in ('task', 'routine'):
            assert f'{kind} session={kind}-id: "{kind} complete"' in digest


def test_the_last_messages_survive_a_digest_in_full():
    """Noah's question came in a turn no person started, and the chat was cut down just before the answer to it."""
    from gateway.session_home_threads import _digest, _home_replay

    question = ('MiniCPM does not fit. ' + 'It stopped cleanly. ' * 20 + 'Try the voice decoder on the processor?\n' + 'It may be slow. ' * 20).strip()
    rows = [
        {'role': 'user', 'content': 'Older words. ' * 400}, {'role': 'assistant', 'content': 'Older answer. ' * 400},
        {'role': 'user', 'content': 'run it'}, {'role': 'assistant', 'content': 'It is running.'},
        {'role': 'user', 'display_kind': 'hidden', 'content': 'Internal update.', 'display_metadata': {'home_completion': True}},
        {'role': 'assistant', 'content': question},
        {'role': 'user', 'display_kind': 'internal_notification', 'content': 'Job ended.'},
        {'role': 'assistant', 'content': '[SILENT] Noted.'},
    ]
    assert question in [row['content'] for row in _home_replay(rows)]
    first = _digest('shared-home', list(_home_replay(rows)))
    second = _digest('shared-home', [{'display_kind': HOME_HISTORY_DIGEST, 'api_content': first},
                                     {'role': 'user', 'content': 'sure'}, {'role': 'assistant', 'content': 'Started.'}])
    for digest in (first, second):
        assert digest.count(json.dumps(question)) == 1
        assert digest.index('run it') < digest.index('It is running.') < digest.index(json.dumps(question)) < digest.index('Earlier:')
        assert 'SILENT' not in digest and len(digest.encode()) < 4096 + 6000 + 1000
    assert second.index(json.dumps(question)) < second.index('sure') < second.index('Started.') < second.index('Earlier:')


# Idle-gap tests pin the daily rollover off so the host clock cannot cross 4am mid-assertion.
_IDLE_ONLY = {'sessions': {'home_thread_daily_hour': -1, 'coordinator_history_tokens': 0}}


def _home(store):
    sid = seed_session(store, 'shared-home', 'gui')
    store.sessions.bind_home(sid)
    events, evicted = [], []
    live = SimpleNamespace(route='local-home', event_stream=SimpleNamespace(
        publish=lambda *args, **kwargs: events.append((args, kwargs))))

    async def load(session_id):
        return conversation(store, session_id)

    authority = SimpleNamespace(persistence=store, sessions={sid: live})
    runner = SimpleNamespace(session_authority=authority, async_session_store=SimpleNamespace(load_transcript=load),
                             _evict_cached_agent=evicted.append)
    entry = SimpleNamespace(session_id=sid, session_key=live.route)
    return runner, entry, events, evicted


@pytest.mark.asyncio
async def test_cold_home_replays_a_bounded_digest_and_recalls_archived_topic(tmp_path, monkeypatch):
    now = 1_800_000_000
    monkeypatch.setattr('gateway.session_home_threads.time', SimpleNamespace(time=lambda: now))
    with open_persistence(profile_scope(home=tmp_path)) as store:
        runner, entry, events, evicted = _home(store)
        sid = entry.session_id
        store.sessions.patch_model_config(sid, {'codex_thread_id': 'old-provider-thread', '_usage_anchor': 100})
        topic = 'The zephyr migration finished with a successful rollback.'
        # The bulk sits in a user-originated turn: a notification turn replays only its outcome line.
        rows = (
            {'role': 'user', 'content': 'Task: finish the Zephyr migration.'},
            {'role': 'assistant', 'content': 'TOOL COMMENTARY', 'tool_calls': [
                {'id': 'build', 'type': 'function', 'function': {'name': 'terminal', 'arguments': '{}'}}]},
            {'role': 'tool', 'content': 'PRIVATE BUILD OUTPUT ' * 4000, 'tool_call_id': 'build'},
            {'role': 'assistant', 'content': 'Decision: use the shadow table.\nNext step: verify replicas.'},
            {'role': 'user', 'content': 'Can you review the rollout?'},
            {'role': 'assistant', 'content': 'The review is ready.'},
            {'role': 'user', 'content': 'Do we still have the rollback?'},
            {'role': 'assistant', 'content': topic},
            {'role': 'user', 'display_kind': 'hidden', 'content': 'Internal widget instructions.'},
            {'role': 'user', 'display_kind': 'internal_notification', 'content': 'Internal process tick.'},
            {'role': 'assistant', 'content': 'Internal process acknowledgement.'},
        )
        seed_messages(store, sid, *({**row, 'timestamp': now - 4000} for row in rows))
        # A durable model start after the last reply controls the clock, including a failed call.
        ActivityLedger(sid, tmp_path).append(ActivityEvent(ActivityKind.MODEL_STARTED, 'local', now - 3599))

        for index in range(3):
            store.messages.append_completion_note(
                sid, f'admission-{index}', f'Packaging {index} needs review.',
                'text', {'completion_note': [f'["cron","route","home:{index}"]'],
                         'home_routine': {'job': 'packaging', 'session': f'run-{index}'}}, role='assistant')

        history = conversation(store, sid)
        warm = await prepare_home_history(runner, entry, history, _IDLE_ONLY)
        assert all(row.get('display_kind') != HOME_HISTORY_DIGEST for row in warm)
        assert conversation(store, sid) == history
        assert events == evicted == []
        assert store.sessions.get_model_config_value(sid, 'codex_thread_id') == 'old-provider-thread'
        now += 1

        assert store.coordination.try_acquire_compression_lock(session_id=sid, holder='ordinary-compaction')
        with pytest.raises(TranscriptReadError):
            await prepare_home_history(runner, entry, history, _IDLE_ONLY)
        assert conversation(store, sid) == history
        assert store.sessions.get_model_config_value(sid, '_usage_anchor') == 100
        store.coordination.release_compression_lock(session_id=sid, holder='ordinary-compaction')

        later = await prepare_home_history(runner, entry, history, _IDLE_ONLY)
        assert [row['display_kind'] for row in later] == [HOME_HISTORY_DIGEST]
        assert evicted == [entry.session_key]
        assert events[0][0] == (sid, {'transcript_changed': True})
        assert store.sessions.get_model_config_value(sid, 'codex_thread_id') is None
        assert store.sessions.get_model_config_value(sid, '_usage_anchor') is None

        replay, _ = _build_gateway_agent_history(later)
        for row in replay:
            substitute_api_content(row)
        replay.append({'role': 'user', 'content': 'What happened to the migration?'})
        assert estimate_messages_tokens_rough(replay) < 2_000
        digest = replay[0]['content']
        assert len(digest.encode('utf-8')) <= 4096
        assert replay[0]['role'] == 'assistant'
        for excerpt in (topic, 'finish the Zephyr migration', 'use the shadow table', 'verify replicas',
                        'Do we still have the rollback?', 'The review is ready.', 'job=packaging session=run-2',
                        'session_search(session_id="shared-home", query="topic")'):
            assert excerpt in digest
        for noise in ('Internal widget', 'Internal process tick', 'TOOL COMMENTARY', 'PRIVATE BUILD OUTPUT'):
            assert noise not in digest

        shown = transcript_rows(store, sid, TranscriptRead(view=TranscriptView.DISPLAY))
        assert [row['content'] for row in shown] == [row['content'] for row in history]
        assert not later[0]['content']
        recalled = json.loads(session_search(query='zephyr migration', session_id=sid,
                                            current_session_id=sid, persistence=store))
        assert topic in json.dumps(recalled['results'])
        assert await prepare_home_history(runner, entry, later, {}) is later

        # The next cold compaction keeps the previous decision even after newer replies fill recent slots.
        now += 7200
        seed_messages(store, sid, {'role': 'user', 'content': 'A follow-up about the rollout.'},
                      {'role': 'assistant', 'content': 'New status. ' + 'Details ' * 9000})
        rebuilt = await prepare_home_history(runner, entry, conversation(store, sid), {})
        assert len(rebuilt) == 1
        assert 'use the shadow table' in rebuilt[0]['api_content']
        assert 'A follow-up about the rollout.' in rebuilt[0]['api_content']


@pytest.mark.asyncio
@pytest.mark.parametrize(('gap', 'substantial', 'compacted'), [(60, False, False), (60, True, True), (0, True, False)])
async def test_home_idle_override_only_compacts_substantial_enabled_history(tmp_path, monkeypatch, gap, substantial, compacted):
    now = 1_800_000_000
    monkeypatch.setattr('gateway.session_home_threads.time', SimpleNamespace(time=lambda: now))
    with open_persistence(profile_scope(home=tmp_path)) as store:
        runner, entry, events, evicted = _home(store)
        sid = entry.session_id
        seed_messages(store, sid, {'role': 'user', 'content': 'Plan my next rehearsal.', 'timestamp': now - 61},
                      {'role': 'assistant', 'content': 'Try the violin part first. ' * (3000 if substantial else 1),
                       'timestamp': now - 60})
        store.sessions.patch_model_config(sid, {'codex_thread_id': 'keep-thread'})
        history = conversation(store, sid)
        settings = {'sessions': {'home_thread_idle_seconds': gap, 'home_thread_daily_hour': -1,
                                 'coordinator_history_tokens': 0}}
        result = await prepare_home_history(runner, entry, history, settings)
        if compacted:
            assert result[0]['display_kind'] == HOME_HISTORY_DIGEST
        else:
            # A small or disabled conversation still replays in full days later.
            now += 3 * 86_400
            assert await prepare_home_history(runner, entry, history, settings) is result is history
            assert conversation(store, sid) == history
            assert store.sessions.get_model_config_value(sid, 'codex_thread_id') == 'keep-thread'
            assert events == evicted == []


@pytest.mark.asyncio
async def test_home_resumed_after_a_day_idle_replays_a_digest_not_yesterdays_thread(tmp_path, monkeypatch):
    """An Oracle resumed after 30 idle hours replayed its whole ~7,700-token thread: the cache had expired, so
    every token was resent at full price, and the stale checks read as current work."""
    now = 1_800_000_000
    monkeypatch.setattr('gateway.session_home_threads.time', SimpleNamespace(time=lambda: now))
    with open_persistence(profile_scope(home=tmp_path)) as store:
        runner, entry, _, evicted = _home(store)
        sid = entry.session_id
        yesterday = now - 30 * 3600
        seed_messages(store, sid, *({**row, 'timestamp': yesterday} for row in (
            {'role': 'user', 'content': 'Check that LT2 restarted cleanly.'},
            {'role': 'assistant', 'content': 'LT2 is back. ' + 'Restart log line. ' * 400},
            {'role': 'user', 'content': 'Review the Hermes v1.0.7 release notes.'},
            {'role': 'assistant', 'content': 'Release reviewed. ' + 'Release note detail. ' * 400})))
        history = conversation(store, sid)
        assert 3_000 < estimate_messages_tokens_rough(history) < 16_000
        resumed = await prepare_home_history(runner, entry, history, _IDLE_ONLY)
        assert [row.get('display_kind') for row in resumed] == [HOME_HISTORY_DIGEST]
        assert evicted == [entry.session_key] and 'LT2' in resumed[0]['api_content']
        replay, _ = _build_gateway_agent_history(resumed)
        assert estimate_messages_tokens_rough(replay) * 2 < estimate_messages_tokens_rough(history)


def test_home_history_views_skip_active_and_archived_legacy_markers(tmp_path):
    with open_persistence(profile_scope(home=tmp_path)) as store:
        runner, entry, _, _ = _home(store)
        sid = entry.session_id
        legacy = {'role': 'assistant', 'content': 'New thread started', 'display_kind': HOME_HISTORY_DIGEST,
                  'api_content': 'Private digest that must stay model-only.'}
        seed_messages(store, sid, {'role': 'user', 'content': 'Before the old boundary'}, legacy)
        store.messages.compact(sid, [])
        seed_messages(store, sid, {'role': 'assistant', 'content': 'After the old boundary'}, legacy)
        assert store.messages.display_count(sid) == 2
        stored = transcript_rows(store, sid, TranscriptRead(view=TranscriptView.DISPLAY, latest=True, limit=1))
        assert [row['content'] for row in stored] == ['After the old boundary']
        history = local_history(runner.session_authority, None, target=sid)
        assert [(row['content'], row.get('archived', False)) for row in history] == [
            ('Before the old boundary', True), ('After the old boundary', False)]
        assert 'Private digest' in conversation(store, sid)[-1]['api_content']
        for order in ('oldest', 'latest'):
            shown, _, _ = read_page(store, sid, order, None, 2, profile_home=tmp_path)
            assert [row['text'] for row in shown] == ['Before the old boundary', 'After the old boundary']


_CHICAGO = ZoneInfo('America/Chicago')


def _chicago(day, hour, minute=0):
    return datetime(2026, 12, day, hour, minute, tzinfo=_CHICAGO).timestamp()


@pytest.mark.asyncio
@pytest.mark.parametrize(('began', 'now', 'hour', 'substantial', 'compacted'), [
    # Worked through the night: the first turn after 4am starts fresh although Home never went idle.
    ((16, 22), (17, 4, 5), 4, True, True),
    ((16, 3), (17, 3, 59), 4, True, True),     # began before yesterday's 4am
    ((17, 4, 1), (17, 9), 4, True, False),     # already began today
    ((16, 22), (17, 3, 59), 4, True, False),   # rollover hour not reached yet
    ((16, 22), (17, 4, 5), -1, True, False),   # disabled
    ((16, 22), (17, 4, 5), 4, False, False),   # brief conversations keep their context
])
async def test_busy_home_rolls_over_daily_like_a_bot_chat(tmp_path, monkeypatch, began, now, hour, substantial, compacted):
    now = _chicago(*now)
    monkeypatch.setattr('gateway.session_home_threads.time', SimpleNamespace(time=lambda: now))
    monkeypatch.setattr('hermes_time.get_timezone', lambda: _CHICAGO)
    with open_persistence(profile_scope(home=tmp_path)) as store:
        runner, entry, events, evicted = _home(store)
        sid = entry.session_id
        seed_messages(store, sid, {'role': 'user', 'content': 'Task: ship the rollover.', 'timestamp': _chicago(*began)},
                      {'role': 'assistant', 'content': 'Working on it. ' * (6000 if substantial else 1),
                       'timestamp': now - 60})
        # A model call a minute ago: never idle, so only the daily boundary can compact.
        ActivityLedger(sid, tmp_path).append(ActivityEvent(ActivityKind.MODEL_STARTED, 'local', now - 60))
        history = conversation(store, sid)
        config = {'sessions': {'home_thread_daily_hour': hour, 'coordinator_history_tokens': 0}}
        result = await prepare_home_history(runner, entry, history, config)
        if not compacted:
            assert result is history and events == evicted == []
            return
        assert [row['display_kind'] for row in result] == [HOME_HISTORY_DIGEST]
        assert 'ship the rollover' in result[0]['api_content']
        assert evicted == [entry.session_key]
        # The fresh digest marks the new day's start; the next busy turn keeps it.
        assert await prepare_home_history(runner, entry, result, config) is result


@pytest.mark.asyncio
async def test_oracle_rolls_over_busy_history_with_hundreds_of_project_and_task_notes(tmp_path):
    with open_persistence(profile_scope(home=tmp_path)) as store:
        runner, entry, events, evicted = _home(store)
        sid = entry.session_id
        for start in range(0, 400, 50):
            rows = [row for i in range(start, start + 50) for row in (
                {'role': 'user', 'content': f'Question {i}. ' + 'Context ' * 30},
                {'role': 'assistant', 'content': f'Decision: choose fixture {i}. ' + 'Details ' * 30},
            )]
            seed_messages(store, sid, *rows)
        for i in range(300):
            store.messages.append_completion_note(
                sid, f'task-{i}', 'Task recap. ' + 'original task contents ' * 100, 'text',
                {'completion_note': [f'["cron","route","{i}"]'], 'home_task': {'session': 'loose'}}, role='assistant')
            store.messages.append_completion_note(
                sid, f'project-{i}', 'original manager contents ' * 100, 'text',
                {'completion_note': [f'["home-project-note","route","{i}"]'], 'home_project': {
                    'project': 'sample', 'manager_session': 'manager', 'name': 'Sample', 'kind': 'reply',
                    'line': f'Manager update {i}.',
                }}, role='assistant')

        history = conversation(store, sid)
        displayed = transcript_rows(store, sid, TranscriptRead(view=TranscriptView.DISPLAY))
        config = {'sessions': {'home_thread_idle_seconds': 0, 'home_thread_daily_hour': -1}}
        replay = await prepare_home_history(runner, entry, history, config)
        assert [row['display_kind'] for row in replay] == [HOME_HISTORY_DIGEST]
        model_messages, _ = _build_gateway_agent_history(replay)
        assert estimate_messages_tokens_rough(model_messages) <= 24000
        assert 'choose fixture 399' in replay[0]['api_content']
        assert 'project session=manager: "Sample: Manager update 299."' in replay[0]['api_content']
        assert 'original manager contents' not in replay[0]['api_content']
        assert evicted == [entry.session_key] and events[0][0] == (sid, {'transcript_changed': True})
        shown = transcript_rows(store, sid, TranscriptRead(view=TranscriptView.DISPLAY))
        assert [row['content'] for row in shown] == [row['content'] for row in displayed]
        assert len(shown) == 1400


@pytest.mark.asyncio
async def test_oracle_replays_machinery_as_short_lines_without_payloads(tmp_path):
    with open_persistence(profile_scope(home=tmp_path)) as store:
        runner, entry, _, _ = _home(store)
        sid = entry.session_id
        payload = 'FULL PAYLOAD ' * 1500
        seed_messages(store, sid,
                      {'role': 'user', 'display_kind': 'hidden', 'content': payload,
                       'api_content': payload, 'display_metadata': {'home_completion': True}},
                      {'role': 'assistant', 'content': 'Update delivered.\n' + 'x' * 800,
                       'reasoning_content': payload, 'api_content': payload})
        for kind, facts, text in (
            ('task', {'session': 'loose'}, 'Task needs review.'),
            ('routine', {'job': 'rehearsal'}, 'Routine needs review.'),
            ('project', {'project': 'sample', 'manager_session': 'manager', 'name': 'Sample',
                         'kind': 'needs_you', 'line': 'Choose the test fixture.'}, 'Full manager output.'),
        ):
            store.messages.append_completion_note(
                sid, kind, text + '\nx' * 500, 'text',
                {'completion_note': [f'["cron","route","{kind}"]'], f'home_{kind}': facts}, role='assistant')
        history = conversation(store, sid)
        replay = await prepare_home_history(runner, entry, history, _IDLE_ONLY)
        messages, _ = _build_gateway_agent_history(replay, inject_timestamps=True)
        for row in messages:
            substitute_api_content(row)
            assert len(row['content']) <= 400 and '\n' not in row['content'] or row['content'].endswith('x' * 800)
            assert 'FULL PAYLOAD' not in json.dumps(row)
        assert len(messages) == 5
        assert 'Sample: Choose the test fixture.' in messages[-1]['content']
        assert conversation(store, sid) == history
