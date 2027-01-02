"""Is the person at the computer? Lanes and agents ask the fleet helper, queued jobs ask the compute scheduler."""
from importlib import import_module
import json
import time

import pytest

from gateway.fleet import metrics

remote, watcher = (import_module(f'plugins.compute-scheduler.{name}') for name in ('remote', 'watcher'))


def _screen(name, workspace, special='', focused=False):
    return {'name': name, 'focused': focused, 'activeWorkspace': {'name': workspace}, 'specialWorkspace': {'name': special}}


def _desktop(fullscreen_on, special=''):
    """Two screens, a pointer that never moves, and the focus on a plain window on the second screen."""
    return {'cursorpos': '1, 1',
            'activewindow': json.dumps({'workspace': {'name': '2'}, 'fullscreen': 0}),
            'monitors': json.dumps([_screen('DP-1', '1', special), _screen('DP-3', '2', focused=True)]),
            'workspaces': json.dumps([{'name': name, 'hasfullscreen': name == fullscreen_on}
                                      for name in ('1', '2', '5', 'special:game')])}


def _fleet(answers, monkeypatch, tmp_path):
    monkeypatch.setattr(metrics, '_output', lambda *_args, **_kwargs: b'')
    monitor, desktop = metrics.Monitor(), metrics._Hyprland()
    desktop._ask = lambda question: answers[question.decode().removeprefix('j/')].encode()
    monitor._desktop = desktop
    return monitor.person()['active']


def _scheduler(answers, monkeypatch, tmp_path):
    (tmp_path / 'hypr' / 'session').mkdir(parents=True)
    monkeypatch.setenv('XDG_RUNTIME_DIR', str(tmp_path))
    monkeypatch.setenv('HYPRLAND_INSTANCE_SIGNATURE', '')
    monkeypatch.setattr(remote, 'output', lambda program, question, *_rest: answers[question] if program == 'hyprctl' else '')
    return watcher.in_use(remote.probe(), time.time())


@pytest.mark.parametrize('place', [_fleet, _scheduler])
@pytest.mark.parametrize('desktop, present', [
    pytest.param(_desktop('1'), True, id='unfocused on a visible workspace'),
    pytest.param(_desktop('5'), False, id='on a hidden workspace'),
    pytest.param(_desktop('special:game', special='special:game'), True, id='on an open special workspace'),
    pytest.param(_desktop('special:game'), False, id='on a closed special workspace'),
    pytest.param(_desktop(None), False, id='nothing fullscreen')])
def test_a_fullscreen_window_counts_only_where_it_can_be_seen(place, desktop, present, monkeypatch, tmp_path):
    assert place(desktop, monkeypatch, tmp_path) is present
