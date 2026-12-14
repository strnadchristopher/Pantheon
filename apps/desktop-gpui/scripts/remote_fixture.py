"""Owned remote-auth fixture: real gateway/OIDC/tickets, model and TCP fault proxy.

Run with a fresh directory. JSON control on stdin, status-only JSON on stdout.
Never points at an installed Hermes home or uses host credentials.
"""
import asyncio
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import socket
import sys
import threading
import time
from urllib.parse import urlsplit

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT))

import httpx
import jwt
from cryptography.hazmat.primitives.asymmetric import rsa

from agent.memory_provider import spawn_context_thread
from tests.gateway.fixtures.hosted_auth_probe import OIDC
from tests.gateway.fixtures.local_recovery_probe import child_env, daemon


class AutomaticOIDC(OIDC):
    def do_GET(self):
        if self.path.startswith('/authorize?'):
            self.path += '&subject=alice'
        super().do_GET()


class StreamingModel(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
        self.server.calls += 1
        if body.get('stream') and any(m.get('role') == 'user' and 'Stream a long synthetic reply' in str(m.get('content', '')) for m in body.get('messages', [])):
            self.server.turn_calls += 1
        text = 'Remote streaming reply. ' * 100
        message = {'role': 'assistant', 'content': text}
        self.send_response(200)
        self.send_header('Content-Type', 'text/event-stream' if body.get('stream') else 'application/json')
        self.end_headers()
        try:
            if body.get('stream'):
                for index in range(100):
                    delta = {'role': 'assistant', 'content': 'Remote streaming reply. '}
                    frame = {'id': 'remote-fixture', 'choices': [{'index': 0, 'delta': delta, 'finish_reason': None}]}
                    self.wfile.write(('data: ' + json.dumps(frame) + '\n\n').encode())
                    self.wfile.flush()
                    time.sleep(.035)
                final = {'id': 'remote-fixture', 'choices': [{'index': 0, 'delta': {}, 'finish_reason': 'stop'}],
                         'usage': {'prompt_tokens': 10, 'completion_tokens': 400, 'total_tokens': 410}}
                self.wfile.write(('data: ' + json.dumps(final) + '\n\ndata: [DONE]\n\n').encode())
            else:
                self.wfile.write(json.dumps({'id': 'remote-fixture', 'choices': [{'index': 0, 'message': message, 'finish_reason': 'stop'}],
                                            'usage': {'prompt_tokens': 10, 'completion_tokens': 400, 'total_tokens': 410}}).encode())
        except (BrokenPipeError, ConnectionResetError):
            pass


class FaultProxy:
    def __init__(self, host):
        self.loop = asyncio.new_event_loop()
        self.host = host
        self.target = None
        self.enabled = True
        self.writers = set()
        self.ready = threading.Event()
        self.thread = spawn_context_thread(self.run, name='remote-fixture-proxy')
        self.thread.start()
        assert self.ready.wait(10)

    def run(self):
        asyncio.set_event_loop(self.loop)
        self.server = self.loop.run_until_complete(asyncio.start_server(self.accept, self.host, 0))
        self.port = self.server.sockets[0].getsockname()[1]
        self.ready.set()
        self.loop.run_forever()

    async def accept(self, reader, writer):
        if not self.enabled or not self.target:
            writer.close()
            return
        remote_reader, remote_writer = await asyncio.open_connection(*self.target)
        self.writers.update((writer, remote_writer))
        async def copy(source, destination):
            while data := await source.read(65536):
                destination.write(data)
                await destination.drain()
        tasks = [asyncio.create_task(copy(reader, remote_writer)), asyncio.create_task(copy(remote_reader, writer))]
        try:
            await asyncio.wait(tasks, return_when=asyncio.FIRST_COMPLETED)
        finally:
            for task in tasks:
                task.cancel()
            await asyncio.gather(*tasks, return_exceptions=True)
            for stream in (writer, remote_writer):
                self.writers.discard(stream)
                stream.close()

    def drop(self):
        async def close():
            self.enabled = False
            for writer in list(self.writers):
                writer.transport.abort()
        asyncio.run_coroutine_threadsafe(close(), self.loop).result(5)

    def restore(self):
        self.loop.call_soon_threadsafe(setattr, self, 'enabled', True)

    def close(self):
        self.drop()
        self.loop.call_soon_threadsafe(self.server.close)
        self.loop.call_soon_threadsafe(self.loop.stop)
        self.thread.join(5)


def seed_history(home):
    """Rows shaped like a long-lived Electron-era home: unowned, login-stamped and owner-stamped
    desktop chats, a CLI chat, and newer cron runs that must not crowd the chats out."""
    from gateway.owner_identity import host_owner_subject
    from hermes_state import SessionDB
    db = SessionDB(home / 'state.db')
    rows = [('desktop', None, 'Seeded unowned desktop chat'), ('desktop', 'basic:alice', 'Seeded login desktop chat'),
            ('desktop', host_owner_subject(), 'Seeded owner desktop chat'), ('cli', None, 'Seeded cli chat'),
            ('gui', host_owner_subject(), 'Seeded gui chat')]
    for index, (source, owner, title) in enumerate(rows):
        sid = f'seed-chat-{index}'
        db.create_session(sid, source, user_id=owner)
        db.append_message(sid, 'user', title)
        db.append_message(sid, 'assistant', 'ok')
        db.set_session_title(sid, title)
    for index in range(100):
        sid = f'seed-cron-{index}'
        db.create_session(sid, 'cron', user_id='cron-owner')
        db.append_message(sid, 'user', 'cron prompt')
        db.append_message(sid, 'assistant', 'ok')
        db.set_session_title(sid, f'Seeded cron run {index}')
    db.close()


def emit(value):
    print(json.dumps(value), flush=True)


def local_genui_check(home):
    """Exercise the installed pipe HTTP reader with real one-use native grants."""
    from hermes_cli.gateway_runtime import discover_gateway_endpoint
    from agent.runtime_scope import bind_state, scope_for_profile
    sys.path.insert(0, str(Path(__file__).parent))
    from gateway_bridge import read_workflow
    with bind_state(scope_for_profile(home), secrets={}, terminal=False):
        endpoint = discover_gateway_endpoint(home).endpoint
        def call(path, verb="GET", body=None):
            return read_workflow({'id': 11, 'native_plugin': {'plugin': 'hermes-genui',
                'scope': {'profile': str(home)}, 'route': {'kind': 'rest', 'verb': verb, 'path': path, 'body': body}}}, endpoint)
        board = call('/blocks/7f3a09bc')
        written = call('/blocks/7f3a09bc/state', 'PUT', {'state': {'local-check': [1]}})
        state = call('/blocks/7f3a09bc/state')
        today = call('/dashboard')
        python_call = {'id': 12, 'native_plugin': {'plugin': 'native-ui-example', 'scope': {'profile': str(home)},
            'route': {'kind': 'python', 'body': {'version': 1, 'operation': 'load', 'action': None,
                'view': {'surface': 'page', 'resource': '', 'session': None, 'data': None, 'local': {}, 'saved': {}}}}}}
        python_reply = read_workflow(python_call, endpoint)
        return {'local_python': python_reply.get('result', {}).get('tree', {}).get('key') == 'observatory', 'errors': [v.get('error', {}).get('message') for v in [board, written, state, today]], 'local_genui': board.get('result', {}).get('blocks', [{}])[0].get('text') == 'Remote observatory'
                and written.get('result', {}).get('ok') is True
                and state.get('result', {}).get('state', {}).get('local-check') == [1]
                and isinstance(today.get('result', {}).get('blocks'), list)}


def main():
    private = Path(sys.argv[1]).resolve()
    private.mkdir(parents=True, exist_ok=True)
    home, user = private / 'hermes', private / 'user'
    home.mkdir(mode=0o700)
    user.mkdir()
    # A real interface address exercises the remote path; no hosts-file edits,
    # no external DNS dependency and no weakening of gateway authentication.
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as route:
        route.connect(('192.0.2.1', 9))  # route lookup only; sends no packet
        host = route.getsockname()[0]
    if host.startswith('127.'):
        raise RuntimeError('fixture requires an isolated reachable interface address')
    proxy = FaultProxy(host)
    base = f'http://{host}:{proxy.port}'
    oidc = ThreadingHTTPServer(('127.0.0.1', 0), AutomaticOIDC)
    oidc.issuer = f'http://127.0.0.1:{oidc.server_port}'
    oidc.key = rsa.generate_private_key(public_exponent=65537, key_size=2048)
    oidc.jwk = json.loads(jwt.algorithms.RSAAlgorithm.to_jwk(oidc.key.public_key()))
    oidc.jwk.update(kid='room-key', use='sig', alg='RS256')
    oidc.codes, oidc.logins = {}, []
    model = ThreadingHTTPServer(('127.0.0.1', 0), StreamingModel)
    model.calls = model.turn_calls = 0
    for server in (oidc, model):
        spawn_context_thread(server.serve_forever, name='remote-fixture-http').start()
    model_base = f'http://127.0.0.1:{model.server_port}/v1'
    config = {'dashboard': {'public_url': base, 'oauth': {'self_hosted': {'issuer': oidc.issuer, 'client_id': 'room-fixture'}}},
              'model': {'provider': 'custom', 'default': 'remote-fixture', 'base_url': model_base},
              'auxiliary': {'title_generation': {'enabled': False}}, 'platform_toolsets': {'gui': []},
              'terminal': {'cwd': str(home)}, 'plugins': {'enabled': ['hermes-genui', 'native-ui-example', 'native-session-appearance']}}
    (home / 'config.yaml').write_text(json.dumps(config), encoding='utf-8')
    env = child_env() | dict(HOME=str(user), USERPROFILE=str(user), HERMES_HOME=str(home),
                            PYTHONPATH=str(ROOT), OPENAI_API_KEY='owned-fixture-only',
                            OPENAI_BASE_URL=model_base, PYTHONUNBUFFERED='1')
    def browser(url):
        try:
            with httpx.Client(follow_redirects=True, trust_env=False, timeout=20) as client:
                response = client.get(url)
                assert response.status_code == 200
        except (httpx.HTTPError, AssertionError) as error:
            # Never print the callback URL, response or bearer/cookie material.
            (private / 'browser-error.txt').write_text(type(error).__name__, encoding='utf-8')
    seed_history(home)
    from hermes_cli import projects_db
    with projects_db.connect_closing(home / 'projects.db') as projects:
        projects_db.create_project(projects, name='Legacy folder', folders=[str(home / 'legacy')])
    # Public synthetic GenUI content, served by the real bundled plugin API.
    boards = home / 'plugin-data/hermes-genui/blocks'
    boards.mkdir(parents=True)
    (boards / '7f3a09bc.json').write_text(json.dumps({'version': 2, 'blocks': [
        {'type': 'heading', 'text': 'Remote observatory'},
        {'type': 'checklist', 'items': ['Verify the native route', 'Keep state in this profile']}
    ]}), encoding='utf-8')
    (boards.parent / 'dashboard.json').write_text(json.dumps({'title': 'Today', 'sections': []}), encoding='utf-8')
    try:
        with daemon(ROOT, home, env, barrier=False) as (_, descriptor):
            target = urlsplit(descriptor['api_origin'])
            proxy.target = target.hostname, target.port
            with httpx.Client(trust_env=False) as client:
                assert client.post(base + '/api/auth/ws-ticket').status_code == 401
            emit({'ready': True, 'base': base})
            for line in sys.stdin:
                command = json.loads(line)
                if 'open' in command:
                    spawn_context_thread(browser, name='remote-fixture-browser', args=(command['open'],)).start()
                elif command.get('command') == 'drop':
                    proxy.drop()
                    emit({'dropped': True})
                elif command.get('command') == 'restore':
                    proxy.restore()
                    emit({'restored': True})
                elif command.get('command') == 'local-genui':
                    emit(local_genui_check(home))
                elif command.get('command') == 'status':
                    emit({'model_calls': model.calls, 'turn_calls': model.turn_calls, 'logins': len(oidc.logins)})
                elif command.get('command') == 'stop':
                    break
    finally:
        proxy.close()
        for server in (oidc, model):
            server.shutdown()
            server.server_close()


if __name__ == '__main__':
    main()
