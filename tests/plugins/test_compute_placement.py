"""Placement: work states its needs, the scheduler picks the computer, and the user's own use comes first."""
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime
from importlib import import_module
from zoneinfo import ZoneInfo

from pydantic import ValidationError
import pytest

hold, machines, placement, store, watcher = (
    import_module(f'plugins.compute-scheduler.{name}') for name in ('hold', 'machines', 'placement', 'store', 'watcher'))
NOON = datetime(2026, 12, 28, 12, tzinfo=ZoneInfo('America/Chicago')).timestamp()  # a Monday, inside Archie's hours
GB = machines.GB


class HubDown(Exception):
    reason = 'hub_down'


class Hub:
    """The helpers' hub: what each computer reports, and the work it runs."""

    def __init__(self):
        self.now, self.off, self.down, self.work, self.said = NOON, set(), False, {}, []
        self.metrics = {name: {'load1': 0.0, 'cpus': cpus, 'ram_total': 64 * GB, 'ram_free': 32 * GB, 'disk_free': 200 * GB,
                               'person': {'active': False, 'locked': False}} for name, cpus in
                        (('archie', 16), ('sonnet', 8), ('haiku', 8))}
        self.metrics['archie']['gpu'] = {'busy_percent': 0, 'held': False}

    def hosts(self):
        if self.down:
            raise HubDown
        return [{'name': name, 'connected': name not in self.off, 'platform': 'darwin' if name == 'sonnet' else 'linux',
                 'features': ['xcode'] if name == 'sonnet' else ['cargo'], 'metrics': {'at': self.now, **metrics}}
                for name, metrics in self.metrics.items()]

    def jobs(self, open_only=False):
        if self.down:
            raise HubDown
        return [dict(job) for job in self.work.values()]

    def pause(self, job):
        self.said.append(('pause', job))
        self.work[job]['state'] = 'paused'

    def resume(self, job):
        self.said.append(('resume', job))
        self.work[job]['state'] = 'running'

    def abandon(self, job):
        self.said.append(('abandon', job))


@pytest.fixture
def hub(tmp_path, monkeypatch):
    monkeypatch.setenv('HERMES_HOME', str(tmp_path))
    here = machines.Metrics(at=9e9, load1=0, cpus=6, ram_total=9 * GB, ram_free=4 * GB, disk_free=60 * GB)
    monkeypatch.setattr(machines, 'here', lambda: machines.Report(name='noah', connected=True, platform='linux', metrics=here))
    return Hub()


def ask(hub, name, kind='agent', **fields):
    return placement.request({'id': name, 'kind': kind, 'title': name, **fields}, hub.now, hub)


def run(hub, name, **fields):
    placed = ask(hub, name, **fields)
    assert placed.host, placed
    placement.started(name, hub.now)
    hub.work[f'job-{name}'] = {'id': f'job-{name}', 'host': placed.host, 'label': placed.run, 'state': 'running'}
    return placed


def later(hub, seconds, step=30):
    """Time passes with the gateway watching."""
    for _ in range(0, seconds, step):
        hub.now += step
        placement.sweep(hub.now, hub)


def test_parallel_requests_spread_out_and_stop_at_the_limits(hub):
    with ThreadPoolExecutor(8) as pool:
        placed = list(pool.map(lambda index: ask(hub, f'a{index}'), range(24)))
    count = {name: sum(one.host == name for one in placed) for name in ('archie', 'sonnet', 'haiku', 'noah')}
    assert count == {'archie': 10, 'sonnet': 6, 'haiku': 3, 'noah': 2}
    assert [one.state for one in placed].count('waiting') == 3
    waiting = next(one for one in placed if one.state == 'waiting')
    assert waiting.refusals['archie'] == '10 of 10 agents'
    placement.release(next(one.id for one in placed if one.host == 'archie'), now=hub.now, client=hub)
    first = min((one.id for one in placed if one.state == 'waiting'), key=lambda name: _seq(name))
    assert placement.status(first, hub.now).host == 'archie', 'the oldest request gets the free place'


def _seq(name):
    with store.opened() as db:
        return db.execute('SELECT seq FROM placements WHERE id=?', (name,)).fetchone()['seq']


def test_many_first_opens_at_once_and_an_older_queue_file(tmp_path, monkeypatch):
    monkeypatch.setenv('HERMES_HOME', str(tmp_path))

    def hosts(_):
        with store.opened() as db:
            return db.execute('SELECT count(*) FROM hosts').fetchone()[0]
    with ThreadPoolExecutor(16) as pool:
        assert set(pool.map(hosts, range(48))) == {4}
    with store.opened() as db:  # as the version before this one left it
        db.execute('ALTER TABLE jobs DROP COLUMN draining')
        db.execute('DROP TABLE placements')
        db.execute("DELETE FROM hosts WHERE name='noah'")
        db.execute("UPDATE hosts SET ssh='ideapad' WHERE name='haiku'")
        db.execute('PRAGMA user_version=0')
    assert hosts(0) == 4
    with store.opened() as db:
        assert store.host(db, 'haiku')['ssh'] == 'haiku'
        assert store.job(db, store.add(db, 0, title='Old', host='archie', command='true', resources='[]', seconds=60,
                                       fallback='wait'))['draining'] == 0


def test_this_machine_is_the_last_choice(hub):
    assert ask(hub, 'one').host != 'noah'
    hub.off = {'archie', 'sonnet', 'haiku'}
    hub.now += 1
    assert ask(hub, 'two').host == 'noah'


def test_needs_choose_the_computer_and_a_name_is_refused(hub):
    assert ask(hub, 'ios', needs={'os': 'macos', 'xcode': True}).host == 'sonnet'
    assert ask(hub, 'gpu', needs={'gpu': True}).host == 'archie'
    second = ask(hub, 'gpu2', needs={'gpu': True})
    assert second.state == 'waiting' and second.refusals['archie'] == 'other work has the GPU'
    with pytest.raises(ValidationError):
        ask(hub, 'named', host='archie')


def test_an_xcode_build_lowers_the_limit(hub):
    hub.metrics['sonnet']['xcode_build'] = True
    placed = [ask(hub, f'm{index}', needs={'os': 'macos'}) for index in range(3)]
    assert [one.host for one in placed] == ['sonnet', 'sonnet', None]


def test_the_same_id_is_the_same_place(hub):
    assert ask(hub, 'one') == ask(hub, 'one')
    with store.opened() as db:
        assert sum(machines.agents(db, name)[0] for name in ('archie', 'sonnet', 'haiku', 'noah')) == 1


def test_a_full_disk_takes_no_new_work_and_keeps_what_runs(hub):
    placed = run(hub, 'old', needs={'gpu': True})
    hub.metrics['archie']['disk_free'] = 5 * GB
    later(hub, 30)
    assert ask(hub, 'new').host != 'archie'
    assert placement.status('old', hub.now)[:3] == ('old', 'running', placed.host) and not hub.said
    with store.opened() as db:
        state = machines.state(db, store.host(db, 'archie'), hub.now)
    assert state.name == 'full' and 'disk is nearly full' in state.why


def test_a_build_is_not_placed_on_a_nearly_full_haiku(hub):
    hub.off, hub.metrics['haiku']['disk_free'] = {'archie', 'sonnet'}, 2 * GB
    placed = ask(hub, 'build', kind='lane', needs={'os': 'linux', 'features': ['cargo'], 'disk_gb': 10})
    assert placed.host is None and 'nearly full' in placed.refusals['haiku']


def test_he_sits_down_work_pauses_and_goes_on_when_he_leaves(hub):
    run(hub, 'mine', needs={'gpu': True})
    hub.metrics['archie']['person']['active'] = True
    later(hub, 30)
    paused = placement.status('mine', hub.now)
    assert (paused.state, paused.leave) == ('paused', True) and hub.said == [('pause', 'job-mine')]
    assert ask(hub, 'new').host != 'archie'
    hub.metrics['archie']['person']['active'] = False
    later(hub, 30)
    assert placement.status('mine', hub.now)[1] == 'running' and hub.said[-1] == ('resume', 'job-mine')


def test_an_agent_that_can_move_finishes_its_step_before_it_is_paused(hub):
    run(hub, 'mine', needs={'gpu': True}, repeat_safe=True)  # only Archie has the GPU, so there is nowhere to move
    hub.metrics['archie']['person']['active'] = True
    later(hub, 60)
    leaving = placement.status('mine', hub.now)
    assert (leaving.state, leaving.leave) == ('running', True) and not hub.said
    assert placement.move('mine', hub.now, hub).host == 'archie'
    later(hub, 30)
    assert placement.status('mine', hub.now).state == 'paused' and hub.said == [('pause', 'job-mine')]
    hub.metrics['archie']['person']['active'] = False
    later(hub, 30)
    assert placement.status('mine', hub.now).state == 'running'
    hub.metrics['archie']['person']['active'] = True
    later(hub, 60)
    assert placement.status('mine', hub.now).state == 'running', 'each time he sits down it gets the full time'


def test_a_queue_file_from_the_version_before_keeps_its_work(hub):
    run(hub, 'mine')
    with store.opened() as db:
        db.execute('ALTER TABLE placements DROP COLUMN leaving_since')
        db.execute('PRAGMA user_version=2')
    later(hub, 30)
    assert placement.status('mine', hub.now).state == 'running'


def test_work_can_move_when_he_sits_down(hub):
    run(hub, 'mine')
    with store.opened() as db:
        db.execute("UPDATE placements SET host='archie'")
    hub.metrics['archie']['person']['active'] = True
    later(hub, 30)
    moved = placement.move('mine', hub.now, hub)
    assert moved.host not in (None, 'archie') and moved.state == 'reserved' and moved.run == 'mine/2'


def test_a_dead_computer_restarts_only_what_is_safe_to_repeat(hub):
    run(hub, 'unsafe', needs={'gpu': True})
    run(hub, 'safe', repeat_safe=True)
    with store.opened() as db:
        db.execute("UPDATE placements SET host='archie'")
    hub.off = {'archie'}
    later(hub, 60)
    assert placement.status('safe', hub.now).host == 'archie', 'a short drop moves nothing'
    later(hub, 60)
    again, lost = placement.status('safe', hub.now), placement.status('unsafe', hub.now)
    assert again.host not in (None, 'archie') and again.run == 'safe/2' and ('abandon', 'job-safe') in hub.said
    assert lost.state == 'lost' and 'may have run in part' in lost.why


def test_a_gateway_restart_keeps_placements_and_buries_nobody(hub):
    run(hub, 'one', needs={'gpu': True})
    later(hub, 30)
    hub.now += 3600  # the gateway was down for an hour, and the helpers have not called back yet
    hub.off = {'archie', 'sonnet', 'haiku'}
    later(hub, 60)
    hub.off = set()
    later(hub, 30)
    assert placement.status('one', hub.now)[1:3] == ('running', 'archie')


def test_a_silent_hub_says_nothing_about_the_machines(hub):
    run(hub, 'one', needs={'gpu': True})
    hub.down = True
    later(hub, 600)
    assert placement.status('one', hub.now).state == 'running'


def test_a_lost_queue_file_is_rebuilt_from_what_helpers_report(hub, tmp_path, monkeypatch):
    run(hub, 'one', needs={'gpu': True})
    monkeypatch.setenv('HERMES_HOME', str(tmp_path / 'again'))
    placement.sweep(hub.now, hub)
    assert placement.status('one', hub.now)[1:3] == ('running', 'archie')


def test_alone_waits_for_the_rest_then_keeps_everything_off(hub):
    run(hub, 'old', needs={'gpu': True})
    alone = ask(hub, 'bench', kind='job', needs={'gpu': True}, exclusive_seconds=600)
    assert alone.state == 'waiting' and 'to empty' in alone.why
    assert ask(hub, 'new').host != 'archie', 'nothing new joins while it empties'
    placement.release('old', now=hub.now, client=hub)
    hub.work.clear()
    assert placement.status('bench', hub.now).host == 'archie'
    placement.started('bench', hub.now)
    with store.opened() as db:
        assert machines.state(db, store.host(db, 'archie'), hub.now).name == 'held'
        job = store.add(db, hub.now, title='Build', host='archie', command='true', resources='["cpu"]', seconds=60, fallback='wait')
        db.commit()
        watcher.tick(db, hub.now, lambda ssh, request: {'locked': True})
        assert 'has archie to itself' in store.job(db, job)['note']
    assert ask(hub, 'new2').host != 'archie'
    later(hub, 630)
    with store.opened() as db:
        assert machines.holder(db, 'archie') is None, 'the hold ends at its time'


def test_his_pause_button_stops_new_work_only(hub):
    run(hub, 'old', needs={'gpu': True})
    placement.pause_host('archie', 'Christopher', hub.now)
    later(hub, 30)
    refused = ask(hub, 'gpu', needs={'gpu': True})
    assert refused.refusals['archie'] == 'Paused by Christopher'
    assert placement.status('old', hub.now).state == 'running' and not hub.said
    placement.release('old', now=hub.now, client=hub)
    placement.resume_host('archie')
    later(hub, 30)
    assert placement.status('gpu', hub.now).host == 'archie'


def test_his_word_closes_and_opens_a_computer_to_placements(hub):
    with store.opened() as db:
        store.set_override(db, 'archie', hub.now, available=False, until=None, who='Noah', words='archie is mine')
    assert 'until further notice' in ask(hub, 'gpu', needs={'gpu': True}).refusals['archie']
    with store.opened() as db:
        store.set_override(db, 'archie', hub.now, available=True, until=hub.now + 60, who='Noah', words='archie is free')
    later(hub, 30)
    assert placement.status('gpu', hub.now).host == 'archie'


def test_a_place_nobody_starts_is_given_back(hub):
    ask(hub, 'one', needs={'gpu': True})
    later(hub, 150)
    assert placement.status('one', hub.now).state == 'ended' and not placement.started('one', hub.now)


def test_a_lane_keeps_its_place_while_its_script_lives(hub, monkeypatch):
    monkeypatch.setattr(hold, 'POLL_SECONDS', 0)
    monkeypatch.setattr(hold.placement.time, 'time', lambda: hub.now)
    said, lives = [], iter([True, True, False])

    def alive():
        going = next(lives)
        if said and going:
            hub.metrics['archie']['person']['active'] = True
            placement.sweep(hub.now, hub)
            assert placement.status('build', hub.now).state == 'running', 'no helper job of it can be paused'
        return going
    hold.hold({'id': 'build', 'kind': 'lane', 'title': 'Build', 'needs': {'features': ['cargo'], 'os': 'linux', 'cpu': 8}}, 0, hub, alive,
              said.append)
    assert said == ['placed archie archie']
    assert placement.status('build', hub.now).state == 'ended'


def test_a_script_hears_why_there_is_no_place_and_chooses_itself_without_helpers(hub, monkeypatch):
    monkeypatch.setattr(hold.placement.time, 'time', lambda: hub.now)
    said = []
    hold.hold({'id': 'ios', 'kind': 'lane', 'title': 'iOS', 'needs': {'features': ['blender']}}, 0, hub, lambda: True, said.append)
    assert said[0].startswith('none ') and 'archie: it has no blender' in said[0]
    assert placement.status('ios', hub.now).state == 'ended'
    hub.down = True
    hold.hold({'id': 'x', 'kind': 'lane', 'title': 'x'}, 0, hub, lambda: True, said.append)
    hold.hold({'id': 'x', 'kind': 'lane', 'title': 'x'}, 0, None, lambda: True, said.append)
    assert said[1:] == ['unseen', 'unseen']


def test_a_reserved_computer_takes_no_new_agent_and_tells_the_ones_there_to_leave(hub):
    first = run(hub, 'first', needs={'os': 'linux', 'features': ['cargo'], 'ram_gb': 30}, repeat_safe=True)
    with store.opened() as db:
        import_module('plugins.compute-scheduler.reservations').add(
            db, first.host, hub.now, start=hub.now, until=hub.now + 3600, who='Gwen', why='a benchmark')
    there = placement.status('first', hub.now)
    assert there.leave and 'Reserved by Gwen' in there.why
    second = ask(hub, 'second', needs={'os': 'linux', 'features': ['cargo']})
    assert second.host != first.host


def test_a_request_nobody_waits_for_any_more_takes_no_place(hub):
    hub.off = {'archie', 'sonnet', 'haiku'}
    ask(hub, 'gone', kind='lane', needs={'features': ['cargo']})
    later(hub, placement.UNOWNED_SECONDS + 60)
    hub.off = set()
    later(hub, 30)
    assert placement.status('gone', hub.now).state == 'ended'
