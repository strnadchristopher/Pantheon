"""A messaging user whose session FIFO is paused is told once, and can /reset out of it.

An owner crash mid-turn leaves the started admission ``unknown``. A new Telegram message
continues the same session after recording the interruption. Other pauses release the
messaging waiter with an explanation.
"""
import asyncio
from contextlib import closing
from http.server import ThreadingHTTPServer
import json
from pathlib import Path
import queue
import sqlite3
import threading
import time

import importlib.machinery

import pytest

from tests.gateway.fixtures.local_recovery_probe import Model, child_env, daemon
from tests.gateway.test_native_telegram_startup_recovery import BotAPI, wait_for

PAUSE_MARKER = 'This conversation is paused'


@pytest.mark.asyncio
async def test_paused_fifo_releases_the_messaging_waiter_with_one_notice_per_episode(tmp_path, monkeypatch):
    """No daemon: the authority alone. A refused head pauses the FIFO; every messaging waiter
    parked on that session returns (never hangs), the first gets the notice, the rest None,
    and once the FIFO moves again the next pause is a fresh episode with its own notice."""
    from gateway.platforms.event import MessageEvent
    from gateway.session_authority import SessionAuthority
    from gateway.session_contract import SessionActor, Submission
    from gateway.session_controls import AuthorityConnection
    from gateway.session_ingress import admit_message
    from tests.gateway.test_authority_unknown_resolution import Peer, _restarted_owner_with_unknown_head

    executed = []
    store, authority, ref, unknown, _follower = await _restarted_owner_with_unknown_head(tmp_path, monkeypatch, executed)
    try:
        actor = SessionActor('human', 'p', frozenset({'session:submit'}), 'fixture')

        async def admit_native(event):
            return await authority.submit(actor, Submission(event.text, ref, {'text': event.text}, 'queue'))
        monkeypatch.setattr(authority, 'admit_native', admit_native)
        authority._schedule = lambda ref: SessionAuthority._schedule(authority, ref)
        source = authority.sessions['s'].source
        first = asyncio.create_task(admit_message(authority, MessageEvent(text='one', source=source)))
        second = asyncio.create_task(admit_message(authority, MessageEvent(text='two', source=source)))
        replies = await asyncio.wait_for(asyncio.gather(first, second), 5)
        assert sum(r is not None and PAUSE_MARKER in r for r in replies) == 1, replies
        assert executed == []
        # A restart drain is transient: the saved row runs on the next owner, so the notice must
        # not tell the user to /reset (that would discard the very message that is about to run).
        from gateway.session_ingress import pause_notice
        authority.sessions['s'].pause_notified = False
        draining = pause_notice(authority, ref, 'runtime_draining')
        assert 'restarting' in draining and '/reset' not in draining, draining
        authority.sessions['s'].pause_notified = False
        # The operator resumes the FIFO; the saved followers run, no new notice was owed.
        viewer = AuthorityConnection(authority, Peer(), {'user_id': 'human'})
        await viewer.dispatch({'id': 1, 'method': 'prompt.resolve_unknown', 'params': {
            'session_id': 's', 'admission_id': unknown['admission_id'], 'execution_generation': unknown['generation']}})
        await asyncio.wait_for(authority.sessions['s'].task, 5)
        assert executed == ['FOLLOWER', 'one', 'two']
        assert not authority.sessions['s'].pause_notified
        assert authority.sessions['s'].pause_notified_at is None  # the next pause re-notifies at once
        await viewer.close()
    finally:
        store.close_all_db_handles()


@pytest.mark.asyncio
async def test_a_lost_turn_pause_is_named_again_on_a_later_message_but_never_replayed(tmp_path, monkeypatch):
    """#147820/#164405: after the one notice, a chat paused on a lost turn went silent for
    hours. A message arriving once the re-notify interval has passed is told again (with the
    /discard way out); one inside the interval stays silent, and nothing runs on its own."""
    from gateway.platforms.event import MessageEvent
    from gateway.session_authority import SessionAuthority
    from gateway.session_contract import SessionActor, Submission
    from gateway.session_ingress import admit_message, pause_notice
    from tests.gateway.test_authority_unknown_resolution import _restarted_owner_with_unknown_head

    executed = []
    store, authority, ref, _unknown, _follower = await _restarted_owner_with_unknown_head(tmp_path, monkeypatch, executed)
    try:
        actor = SessionActor('human', 'p', frozenset({'session:submit'}), 'fixture')

        async def admit_native(event):
            return await authority.submit(actor, Submission(event.text, ref, {'text': event.text}, 'queue'))
        monkeypatch.setattr(authority, 'admit_native', admit_native)
        authority._schedule = lambda ref: SessionAuthority._schedule(authority, ref)
        live = authority.sessions['s']
        source = live.source

        async def send(text):
            return await asyncio.wait_for(admit_message(authority, MessageEvent(text=text, source=source)), 5)

        assert PAUSE_MARKER in (await send('one') or '')
        assert await send('two') is None  # inside the interval: silent, not spammed
        live.pause_notified_at = time.monotonic() - 3 * 3600  # hours of silence later
        again = await send('three')
        assert again is not None and PAUSE_MARKER in again and '/discard' in again, again
        assert await send('four') is None
        assert executed == []  # the lost turn and its followers never ran on their own
        # A transient pause lifts by itself: still told once per episode, never repeated.
        live.pause_notified_at = time.monotonic() - 3 * 3600
        assert pause_notice(authority, ref, 'runtime_draining') is None
    finally:
        store.close_all_db_handles()


@pytest.mark.skipif(importlib.machinery.PathFinder.find_spec("telegram") is None, reason="python-telegram-bot not installed (on-demand extra)")
@pytest.mark.platforms("linux")
def test_fresh_telegram_message_releases_the_fifo_after_an_owner_crash(tmp_path):
    root = Path(__file__).resolve().parents[2]
    home, user = tmp_path / 'state', tmp_path / 'user'
    home.mkdir(mode=0o700)
    user.mkdir()
    model = ThreadingHTTPServer(('127.0.0.1', 0), Model)
    model.requests = []
    model.blocked, model.release = threading.Event(), threading.Event()
    bot = ThreadingHTTPServer(('127.0.0.1', 0), BotAPI)
    bot.calls, bot.sent, bot.updates = [], [], queue.Queue()
    for peer in (model, bot):
        threading.Thread(target=peer.serve_forever, daemon=True).start()
    base = f'http://127.0.0.1:{model.server_port}/v1'
    cfg = {'model': {'provider': 'custom', 'default': 'local-wire-stub', 'base_url': base},
           'gateway': {'multiplex_profiles': False},
           'platforms': {'telegram': {'enabled': True, 'extra': {
               'base_url': f'http://127.0.0.1:{bot.server_port}/bot', 'dm_policy': 'allowlist'}}},
           'auxiliary': {'title_generation': {'enabled': False}},
           'platform_toolsets': {'telegram': []}, 'terminal': {'cwd': str(home)}}
    (home / 'config.yaml').write_text(json.dumps(cfg), encoding='utf-8')
    env = child_env()
    env.update(HOME=str(user), USERPROFILE=str(user), HERMES_HOME=str(home), PYTHONPATH=str(root),
               OPENAI_API_KEY='loopback-only', OPENAI_BASE_URL=base, PYTHONUNBUFFERED='1',
               TELEGRAM_BOT_TOKEN='987654321:owned-loopback-fixture', TELEGRAM_ALLOWED_USERS='202')

    def rows():
        with closing(sqlite3.connect(f'file:{home / "state.db"}?mode=ro', uri=True)) as db:
            return {json.loads(payload)['text']: {'session': sid, 'status': status, 'outcome': outcome}
                    for sid, status, outcome, payload in db.execute(
                        'SELECT target_session_id,status,outcome,payload_json FROM session_admissions')}

    def sent_texts():
        # Telegram MarkdownV2 escapes underscores; compare on the unescaped text.
        return [m.get('text', '').replace('\\', '') for m in bot.sent]

    def notices():
        return [t for t in sent_texts() if PAUSE_MARKER in t]

    def diagnostic():
        return repr(rows()) + '\n' + repr(sent_texts()) + '\n' + '\n'.join(
            p.read_text(encoding='utf-8') for p in (home / 'logs').glob('*.log'))

    update_id = 0

    def push(text):
        nonlocal update_id
        update_id += 1
        bot.updates.put({'update_id': update_id, 'message': {
            'message_id': update_id, 'date': int(time.time()),
            'chat': {'id': 202, 'type': 'private', 'first_name': 'Owned'},
            'from': {'id': 202, 'is_bot': False, 'first_name': 'Owned'}, 'text': text}})

    def send(text, status):
        push(text)
        wait_for(lambda: rows().get(text, {}).get('status') == status, diagnostic)

    try:
        with daemon(root, home, env, barrier=False) as (proc, _desc):
            send('WARM_HISTORY', 'terminal')
            send('BLOCK_STARTED', 'started')
            assert model.blocked.wait(20), diagnostic()
            send('SAVED_FOLLOWER', 'queued')
            proc.kill()
            assert proc.wait(timeout=10) == -9
        # Rule 3a: a lost chat message no longer pauses its chat (#164405); a lost Desktop/TUI/API
        # turn on the same conversation still does. Seed that genuine pause: the lost turn becomes
        # a non-native (API) turn before the next owner boots.
        with closing(sqlite3.connect(home / 'state.db')) as db:
            db.execute("UPDATE session_admissions SET payload_json=json_remove(payload_json, '$.native_text_v1') "
                       "WHERE json_extract(payload_json, '$.text')='BLOCK_STARTED'")
            db.commit()
        model.release.set()
        with daemon(root, home, env, barrier=False):
            wait_for(lambda: rows()['BLOCK_STARTED']['status'] == 'unknown', diagnostic)
            assert rows()['SAVED_FOLLOWER']['status'] == 'queued'
            send('AFTER_CRASH', 'terminal')
            wait_for(lambda: any('RECOVERY_ACK_AFTER_CRASH' in t for t in sent_texts()), diagnostic)
            after = rows()
            assert after['AFTER_CRASH']['session'] == after['BLOCK_STARTED']['session']
            assert after['BLOCK_STARTED']['outcome'] == 'interrupted'
            assert after['SAVED_FOLLOWER']['outcome'] == after['AFTER_CRASH']['outcome'] == 'completed'
            assert not notices(), notices()
        texts = [next(m['content'] for m in reversed(r['messages']) if m['role'] == 'user') for r in model.requests]
        assert texts == ['WARM_HISTORY', 'BLOCK_STARTED', 'SAVED_FOLLOWER', 'AFTER_CRASH'], texts
        print(json.dumps({'model_inputs': texts, 'final_rows': rows()}))
    finally:
        model.release.set()
        for peer in (model, bot):
            peer.shutdown()
            peer.server_close()
