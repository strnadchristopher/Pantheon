"""Journey: a forced backend update cuts real threads, and the next gateway continues each one once.

Real gateway processes on one home, the real terminal tool and a loopback model. The test plays the update
worker: it leaves the force mark, cuts the gateway, and starts the next process.

* ``tool`` is a person's turn in the middle of a command, cut by the gateway's own forced restart. It is cut
  again on every later process, more often than the ordinary crash-loop cap allows, and still continues.
* ``wake`` is a turn that a finished background process started. An ordinary restart drops it.
* ``killed`` is in the middle of a command when the process is SIGKILLed. An ordinary restart parks it for a
  person to review; here it continues, and its note names the command.
* Without the mark, the last two keep the ordinary rule.
"""
import asyncio
import json
import os
import sqlite3
import threading
from contextlib import closing
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

import pytest

from gateway import force_update
from gateway.control_socket import pause_gateway_for_update
from hermes_cli import force_update_record as record
from tests.gateway.fixtures.local_recovery_probe import child_env, daemon, rpc, websocket
from tests.waiting import async_wait_until

FORCED_NOTE = 'Continue it now from everything above this note'


class Model(BaseHTTPRequestHandler):
    """``RUN <name>`` and its continuations run a long command while the server allows it; ``BACKGROUND`` starts
    a job whose completion wakes the chat, and that wake runs a long command too."""

    def log_message(self, *args):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
        messages = body.get('messages', [])
        last = messages[-1] if messages else {}
        text = str(next((m.get('content', '') for m in reversed(messages) if m['role'] == 'user'), ''))
        after_tool = last.get('role') == 'tool'
        self.server.requests.append({'text': text, 'after_tool': after_tool,
                                     'result': str(last.get('content')) if after_tool else ''})
        message = {'role': 'assistant', 'content': 'DONE'}
        call = None
        if not after_tool and text == 'BACKGROUND':
            call = {'command': 'echo WAKE_MARK', 'background': True, 'notify': True}
        elif not after_tool and self.server.long and ('RUN ' in text or 'WAKE_MARK' in text):
            call = {'command': self.server.command}
        if call:
            message = {'role': 'assistant', 'content': None, 'tool_calls': [{
                'index': 0, 'id': f'call_{len(self.server.requests)}', 'type': 'function',
                'function': {'name': 'terminal', 'arguments': json.dumps(call)}}]}
        frame = {'id': 'local', 'model': 'resume-model',
                 'choices': [{'index': 0, 'delta': message, 'finish_reason': 'tool_calls' if call else 'stop'}],
                 'usage': {'prompt_tokens': 1, 'completion_tokens': 1, 'total_tokens': 2}}
        if body.get('stream'):
            payload, kind = ('data: ' + json.dumps(frame) + '\n\ndata: [DONE]\n\n').encode(), 'text/event-stream'
        else:
            frame['choices'][0]['message'] = frame['choices'][0].pop('delta')
            payload, kind = json.dumps(frame).encode(), 'application/json'
        try:
            self.send_response(200)
            self.send_header('Content-Type', kind)
            self.send_header('Content-Length', str(len(payload)))
            self.end_headers()
            self.wfile.write(payload)
        except (BrokenPipeError, ConnectionResetError):
            pass


class Host:
    """One home, its loopback model, and the reads every step needs."""

    def __init__(self, tmp_path):
        self.root = Path(__file__).resolve().parents[2]
        self.home, user = tmp_path / 'state', tmp_path / 'user'
        self.home.mkdir(mode=0o700)
        user.mkdir()
        self.ran = self.home / 'ran.log'
        self.peer = ThreadingHTTPServer(('127.0.0.1', 0), Model)
        self.peer.requests, self.peer.long = [], True
        self.peer.command = f"echo started >> {self.ran}; python3 -c 'import time; time.sleep(120)'; echo finished >> {self.ran}"
        threading.Thread(target=self.peer.serve_forever, daemon=True).start()
        self.url = f'http://127.0.0.1:{self.peer.server_port}/v1'
        (self.home / 'config.yaml').write_text(json.dumps({
            'gateway': {'multiplex_profiles': False},
            'model': {'provider': 'custom', 'default': 'resume-model', 'base_url': self.url},
            'auxiliary': {'title_generation': {'enabled': False}},
            'terminal': {'cwd': str(self.home), 'timeout': 300},
            'approvals': {'mode': 'off'}, 'platform_toolsets': {'cli': ['terminal']}}))
        self.env = child_env()
        self.env.update(HOME=str(user), USERPROFILE=str(user), HERMES_HOME=str(self.home), PYTHONPATH=str(self.root),
                        OPENAI_API_KEY='loopback-only', OPENAI_BASE_URL=self.url, PYTHONUNBUFFERED='1',
                        HERMES_GATEWAY_EXTERNAL_SUPERVISOR='1')

    def close(self):
        self.peer.shutdown()
        self.peer.server_close()

    def run(self, step):
        """Start one gateway process and run ``step(ws, process)`` against it."""
        async def attached(desc, process):
            async with websocket(self.home, desc) as ws:
                return await step(ws, process)
        with daemon(self.root, self.home, self.env, barrier=False) as (process, desc):
            return asyncio.run(attached(desc, process))

    def rows(self):
        with closing(sqlite3.connect(f'file:{self.home / "state.db"}?mode=ro', uri=True)) as db:
            db.row_factory = sqlite3.Row
            return [dict(row) for row in db.execute(
                'SELECT admission_id, request_id, principal_id, target_session_id AS sid, status, outcome '
                'FROM session_admissions ORDER BY seq')]

    def continuations(self, admission_id):
        return [row for row in self.rows() if row['request_id'].startswith('restart-resume:' + admission_id)]

    def started(self):
        return self.ran.read_text().count('started') if self.ran.exists() else 0

    async def until(self, predicate, what):
        try:
            await async_wait_until(predicate, timeout=60, interval=.05, what=what)
        except AssertionError as exc:
            asked = [(r['text'][:80], r['after_tool'], r['result'][:200]) for r in self.peer.requests]
            log = (self.home / 'restart.log').read_text()[-3000:]
            raise AssertionError(f'{exc}; the model was asked {asked}; the ledger is {self.rows()}; log: {log}') from exc

    async def chat(self, ws, name, text):
        created = await rpc(ws, 'session.create', source='cli', request_id='journey-' + name, cwd=str(self.home),
                            model='resume-model', provider='custom', base_url=self.url, toolsets=['terminal'])
        sid = created['result']['session_id']
        reply = await rpc(ws, 'prompt.submit', session_id=sid, input_id=name, text=text)
        assert 'result' in reply, reply
        return sid

    async def force_stop(self, process):
        answer = await asyncio.to_thread(pause_gateway_for_update, self.home, timeout=10, force=True)
        assert answer and answer['pausing'], answer
        await asyncio.to_thread(process.wait, 90)


@pytest.fixture
def host(tmp_path):
    host = Host(tmp_path)
    try:
        yield host
    finally:
        host.close()


@pytest.mark.platforms('linux')
def test_every_cut_thread_continues_exactly_once_per_stop(host):
    async def first(ws, process):
        await host.chat(ws, 'tool', 'RUN tool ' + 'x' * 2000)
        await host.until(lambda: host.started() == 1, 'the tool chat runs its command')
        await host.chat(ws, 'wake', 'BACKGROUND')
        await host.until(lambda: host.started() == 2, 'the finished job woke its chat, which runs a command')
        force_update.begin('run-1', 600, home=host.home)
        recorded = record.running_threads(host.home)
        await host.force_stop(process)
        return recorded

    recorded = host.run(first)
    assert len(recorded) == 2
    assert all('terminal' in thread['doing'] and 'time.sleep(120)' in thread['doing'] for thread in recorded)
    wake = next(row for row in host.rows() if row['principal_id'].startswith('automation:'))
    assert wake['admission_id'] in {thread['admission_id'] for thread in recorded}

    # Stopped again and again: a rollback, a second press. The ordinary cap is two continuations.
    for stops in (2, 3, 4):
        async def again(ws, process, expected=2 * stops):
            await host.until(lambda: host.started() == expected, f'both threads continue (stop {stops})')
            await host.force_stop(process)
        host.run(again)
    host.peer.long = False

    async def last(ws, process):
        await host.until(lambda: all(row['status'] == 'terminal' for row in host.rows()), 'the threads finish')
    host.run(last)
    force_update.end('run-1', home=host.home)

    results = record.outcomes(recorded)
    assert [(thread['state'], thread['continuations']) for thread in results] == [('continued', 4)] * 2, results
    # Four stops of two threads: eight continuations in all, one per cut turn and never two for the same one.
    resumed = [row['request_id'] for row in host.rows() if row['request_id'].startswith('restart-resume:')]
    assert len(resumed) == len(set(resumed)) == 8, resumed
    assert 'finished' not in host.ran.read_text()

    notes = [r['text'] for r in host.peer.requests if FORCED_NOTE in r['text'] and not r['after_tool']]
    assert len(notes) == 8
    for note in notes:
        assert 'check the real state first' in note and 'Its last action was: terminal' in note, note
        assert 'echo started' in note, note
        assert len(note) < 1600, 'the whole request was sent again'


@pytest.mark.platforms('linux')
@pytest.mark.parametrize('forced', [True, False])
def test_a_command_with_no_known_result_continues_only_under_a_forced_update(host, forced):
    async def first(ws, process):
        await host.chat(ws, 'killed', 'RUN killed')
        await host.until(lambda: host.started() == 1, 'the command runs')
        await host.until(lambda: record.running_threads(host.home)[0]['doing'], 'the call is on disk')
        if forced:
            force_update.begin('run-1', 600, home=host.home)
        process.kill()
        await asyncio.to_thread(process.wait, 30)

    host.run(first)
    host.peer.long = False
    killed = next(row for row in host.rows() if row['request_id'] == 'killed')

    async def second(ws, process):
        if forced:
            await host.until(lambda: any(row['outcome'] == 'completed' for row in host.continuations(killed['admission_id'])),
                             'the killed thread continues')
    host.run(second)
    row = next(row for row in host.rows() if row['request_id'] == 'killed')
    if forced:
        assert row['outcome'] == 'interrupted' and len(host.continuations(killed['admission_id'])) == 1
        note = next(r['text'] for r in host.peer.requests if FORCED_NOTE in r['text'])
        assert 'Its last action was: terminal' in note and 'time.sleep(120)' in note
    else:
        assert row['outcome'] == 'interrupted' and not host.continuations(killed['admission_id'])


def test_an_expired_or_foreign_mark_changes_nothing(tmp_path):
    assert force_update.running(home=tmp_path) is None
    force_update.begin('old', -1, home=tmp_path)
    assert force_update.running(home=tmp_path) is None
    force_update.begin('new', 60, home=tmp_path)
    force_update.end('old', home=tmp_path)
    assert force_update.running(home=tmp_path) == 'new'
    force_update.end('new', home=tmp_path)
    assert not os.path.exists(tmp_path / force_update.FILE)
