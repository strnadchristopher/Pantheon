"""The fleet view through the authenticated session gateway and a disposable profile's queue file."""
from importlib import import_module
import time

import pytest

from tests.gateway import test_session_assist
from tests.gateway.test_project_decisions import refused
from tests.gateway.test_session_assist import rpc, run
from tui_gateway.contracts.compute import ComputeFleetResult

env = test_session_assist.env
placement, store = (import_module(f'plugins.compute-scheduler.{name}') for name in ('placement', 'store'))
GB = 1024 ** 3

pytestmark = pytest.mark.usefixtures('authority_cwd_in_tmp')


class Hub:
    def hosts(self):
        return [{'name': 'archie', 'connected': True, 'platform': 'linux', 'features': [],
                 'metrics': {'at': time.time(), 'load1': 4.0, 'cpus': 16, 'ram_total': 64 * GB, 'ram_free': 32 * GB,
                             'disk_free': 200 * GB, 'gpu': {'busy_percent': 0, 'held': False}}}]


def archie(fleet):
    ComputeFleetResult.model_validate(fleet)
    return next(host for host in fleet['hosts'] if host['name'] == 'archie')


def test_the_fleet_shows_what_runs_and_every_control_answers_with_the_new_state(env, monkeypatch):
    monkeypatch.setenv('HERMES_HOME', str(env['home']))
    with store.opened() as db:
        store.set_override(db, 'archie', time.time(), available=True, until=None, who='Noah', words='archie is available')
    ask = {'id': 'bench', 'kind': 'job', 'title': 'Benchmark', 'needs': {'gpu': True}, 'exclusive_seconds': 600}
    assert placement.request(ask, client=Hub()).host == 'archie'
    placement.started('bench')
    placement.request({'id': 'next', 'kind': 'agent', 'title': 'Next', 'needs': {'gpu': True}}, client=Hub())

    async def go():
        fleet = await rpc(env, 'compute.fleet')
        shown = archie(fleet)
        assert (shown['state'], shown['hold']['title'], shown['load']['cpu']) == ('held', 'Benchmark', 0.25)
        assert shown['override']['words'] == 'archie is available' and shown['open_until'] is None
        assert [(work['id'], work['state']) for work in shown['work']] == [('bench', 'running')]
        assert fleet['waiting'][0]['hosts']['archie'] == '"Benchmark" has it to itself'

        shown = archie(await rpc(env, 'compute.control', host='archie', do='release_hold'))
        assert shown['hold'] is None and shown['work'], 'the work goes on, only its hold ends'
        for _ in range(2):  # pressing twice changes nothing
            shown = archie(await rpc(env, 'compute.control', host='archie', do='pause'))
            assert shown['state'] == 'paused' and shown['paused']['who'] == 'the user'
        assert archie(await rpc(env, 'compute.control', host='archie', do='resume'))['paused'] is None
        assert archie(await rpc(env, 'compute.control', host='archie', do='end_override'))['override'] is None
        assert await refused(env, 'compute.control', host='shiva', do='pause') == 'not_found'
        assert await refused(env, 'compute.control', host='archie', do='reboot') == 'invalid_params'
    run(go())
