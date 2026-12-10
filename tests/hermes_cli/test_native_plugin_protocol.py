"""Native UI plugins run only in their profile, outside the gateway interpreter."""
import json
from pathlib import Path
import time

from fastapi import FastAPI
from fastapi.testclient import TestClient
import pytest

from agent.runtime_scope import bind_state, scope_for_profile
from hermes_cli.native_plugin_protocol import descriptor, execute, native_id
from hermes_cli.web_routers.native_plugins import router

ROOT = Path(__file__).resolve().parents[2]
EXAMPLE = ROOT / 'plugins/native-ui-example'


def view(surface='page'):
    return dict(surface=surface, resource='', session='synthetic-chat', data=None, local={}, saved={})


def call(operation='load', state=None, action=None):
    return dict(version=1, operation=operation, view=state or view(), action=action)


def test_python_plugin_real_worker_actions_render_and_preferences_are_data(tmp_path):
    spec = descriptor(EXAMPLE, 'native-ui-example')
    reply = execute(EXAMPLE, spec, tmp_path, call())
    assert reply['version'] == 1
    assert reply['tree']['children'][0]['text'] == 'Observatory'
    assert reply['tree']['children'][3]['icon'] == 'check'
    assert reply['tree']['children'][-1]['kind'] == 'Json'
    assert json.loads(reply['tree']['children'][-1]['text']) == {'checks': 0, 'quiet': False}
    state = view()
    state['local']['count'] = 3
    action = {'name': 'record', 'value': {'payload': 3}}
    reply = execute(EXAMPLE, spec, tmp_path, call('act', state, action))
    assert reply['effects'] == [{'kind': 'save', 'key': 'count', 'value': 3}]
    assert reply['tree']['children'][2]['text'] == '3 checks recorded'
    assert not (tmp_path / 'plugin-data').exists()  # host owns durable preferences


def test_manifest_discovery_never_imports_and_refuses_symlink_escape(tmp_path):
    (tmp_path / 'plugin.yaml').write_text('name: probe\nnative_ui:\n  version: 1\n  entry: ui.py\n  contributions: [{id: page, title: Probe, area: Page}]\n')
    (tmp_path / 'ui.py').write_text('raise RuntimeError("listing must not execute this")')
    assert descriptor(tmp_path, 'probe')['id'] == 'probe'
    outside = tmp_path.parent / 'outside-native.py'
    outside.write_text('')
    (tmp_path / 'ui.py').unlink()
    (tmp_path / 'ui.py').symlink_to(outside)
    assert descriptor(tmp_path, 'probe') is None
    assert '/' not in native_id('category/probe')


@pytest.mark.parametrize('patch', [
    {'version': True},
    {'routes': [{}]},
    {'routes': [{'verb': 3, 'path': '/data'}]},
    {'contributions': [{'id': 'page', 'title': 'Probe', 'area': 'Page', 'open': 'page'}]},
    {'contributions': [{'id': 'page', 'title': 'Probe', 'area': 'Page', 'open': {'surface': 'page', 'pane': 'yes'}}]},
    {'contributions': [{'id': 'page', 'title': 'Probe', 'area': 'Page', 'dock': {'preference': 42}}]},
])
def test_bad_native_metadata_is_omitted_before_the_inventory_result_contract(tmp_path, patch):
    spec = {'version': 1, 'entry': 'ui.py', 'contributions': [{'id': 'page', 'title': 'Probe', 'area': 'Page'}]}
    (tmp_path / 'plugin.yaml').write_text(json.dumps({'name': 'probe', 'native_ui': {**spec, **patch}}))
    (tmp_path / 'ui.py').write_text('raise RuntimeError("discovery must not import")')
    assert descriptor(tmp_path, 'probe') is None


def test_plugin_failure_and_deadline_do_not_block_another_plugin(tmp_path, monkeypatch):
    from hermes_cli import native_plugin_protocol as protocol
    monkeypatch.setattr(protocol, 'TIMEOUT', .6)
    slow = tmp_path / 'slow.py'
    slow.write_text('import time\ntime.sleep(20)')
    started = time.monotonic()
    with pytest.raises(TimeoutError):
        execute(tmp_path, {'entry': 'slow.py'}, tmp_path, call())
    assert time.monotonic() - started < 5
    slow.write_text('raise RuntimeError("broken plugin")')
    with pytest.raises(RuntimeError, match='plugin_failed'):
        execute(tmp_path, {'entry': 'slow.py'}, tmp_path, call())
    monkeypatch.setattr(protocol, 'TIMEOUT', 3)
    assert execute(EXAMPLE, descriptor(EXAMPLE, 'native-ui-example'), tmp_path, call())['tree']['key'] == 'observatory'


def test_worker_binds_profile_before_import_and_drops_launch_credentials(tmp_path, monkeypatch):
    monkeypatch.setenv('OPENAI_API_KEY', 'launch-private-sentinel')
    script = tmp_path / 'ui.py'
    script.write_text('''import os
from hermes_constants import get_hermes_home
from hermes_cli.native_plugin_ui import text
def render(view):
    return text('scope', str(get_hermes_home()) + ':' + os.environ.get('OPENAI_API_KEY', 'absent'))
''')
    for owner in ['owner-a', 'owner-b']:
        home = tmp_path / owner
        home.mkdir()
        reply = execute(tmp_path, {'entry': 'ui.py'}, home, call())
        assert reply['tree']['text'] == str(home) + ':absent'


def test_protocol_http_entry_checks_enabled_inventory_each_call(tmp_path, monkeypatch):
    # Use actual bundled discovery/consent, with two isolated profile homes.
    app = FastAPI()
    app.include_router(router)
    enabled = tmp_path / 'enabled'
    disabled = tmp_path / 'disabled'
    for home, on in [(enabled, True), (disabled, False)]:
        home.mkdir()
        (home / 'config.yaml').write_text(json.dumps({'_config_version': 12, 'plugins': {'enabled': ['native-ui-example'] if on else []}}))
    for home, status in [(enabled, 200), (disabled, 403), (enabled, 200)]:
        with bind_state(scope_for_profile(home), secrets={}, terminal=False):
            response = TestClient(app).post('/api/native-plugins/native-ui-example/call', json=call())
            assert response.status_code == status, response.text
    with bind_state(scope_for_profile(enabled), secrets={}, terminal=False):
        response = TestClient(app).post('/api/native-plugins/native-ui-example/call', json=call(state=view('foreign')))
        assert response.status_code == 400
        response = TestClient(app).post('/api/native-plugins/missing-native-plugin/call', json=call())
        assert response.status_code == 404


def test_python_appearance_uses_the_compiled_surface_state_contract(tmp_path):
    directory = ROOT / 'plugins/native-session-appearance'
    spec = descriptor(directory, 'native-session-appearance')
    state = view('settings')
    state['saved'] = {'colors': {'synthetic-chat': '#3b82f6'}, 'glyphs': {'synthetic-chat': 'heart'}}
    reply = execute(directory, spec, tmp_path, call(state=state))
    swatches = reply['tree']['children'][1]['children']
    assert len(swatches) == 8
    assert swatches[5]['kind'] == {'Swatch': {'color': 0x3b82f6, 'selected': True}}
    choices = reply['tree']['children'][3]['children']
    assert [choice['icon'] for row in choices for choice in row['children']] == [
        'circle-filled', 'star-full', 'heart', 'lightbulb', 'beaker', 'rocket', 'zap', 'flame',
        'book', 'bookmark', 'bug', 'gear', 'tools', 'terminal', 'database', 'cloud', 'globe',
        'law', 'pulse', 'shield', 'wand', 'sparkle', 'note', 'piano']
    action = {'name': 'glyph', 'value': {'payload': 'shield'}}
    reply = execute(directory, spec, tmp_path, call('act', state, action))
    assert reply['effects'][0] == {'kind': 'save', 'key': 'glyphs', 'value': {'synthetic-chat': 'shield'}}


def test_public_fixture_inventory_matches_manifest_metadata():
    fixture = json.loads((ROOT / 'apps/desktop-gpui/tests/fixtures/python-plugins.json').read_text(encoding='utf-8-sig'))
    for name, metadata in fixture.items():
        assert descriptor(ROOT / 'plugins' / name, name) == metadata


def test_python_appearance_reset_clears_optimistic_state_and_keeps_incomplete_color_drafts(tmp_path):
    directory = ROOT / 'plugins/native-session-appearance'
    spec = descriptor(directory, 'native-session-appearance')
    state = view('settings')
    state['saved'] = {'colors': {'synthetic-chat': '#3b82f6'}, 'glyphs': {'synthetic-chat': 'heart'}}
    state['local'] = {'color': '#3b82f6', 'glyph': 'heart', 'custom': '#3b82f6'}
    reply = execute(directory, spec, tmp_path, call('act', state, {'name': 'reset', 'value': None}))
    swatches = reply['tree']['children'][1]['children']
    assert not any(n['kind']['Swatch']['selected'] for n in swatches)
    assert reply['tree']['children'][2]['kind']['Input']['value'] == ''
    reply = execute(directory, spec, tmp_path, call('act', state, {'name': 'custom-color', 'value': {'value': '#ff'}}))
    assert reply['tree']['children'][2]['kind']['Input']['value'] == '#ff'
    assert all(e['kind'] != 'save' for e in reply['effects'])
