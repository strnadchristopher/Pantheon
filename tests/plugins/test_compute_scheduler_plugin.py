"""Compute scheduler: free hours, placement, the watcher's rules and the real process supervisor."""
from datetime import datetime
from importlib import import_module
import json
import sys
import time
from types import SimpleNamespace
from zoneinfo import ZoneInfo

import pytest

link, machines, opening, reservations, store, tool, ui, watcher, windows = (import_module(f'plugins.compute-scheduler.{name}') for name in (
    'link', 'machines', 'opening', 'reservations', 'store', 'tool', 'ui', 'watcher', 'windows'))
TZ = 'America/Chicago'
HOURS = 'Sun-Fri 02:00-16:00'


def at(day, hour, minute=0):
    """December 2026: the 27th is a Sunday."""
    return datetime(2026, 12, day, hour, minute, tzinfo=ZoneInfo(TZ)).timestamp()


class Host:
    """The far end of the link: what each run does there, and what the user is doing."""

    def __init__(self):
        self.runs, self.probe, self.down = {}, {'locked': False, 'cursor': '1, 1'}, set()

    def __call__(self, ssh, request):
        if ssh in self.down:
            return None
        if request['do'] == 'probe':
            return dict(self.probe)
        run = request['run']
        if request['do'] == 'start':
            self.runs[run] = {'state': 'running', 'tail': '', 'quiet': 0, 'ssh': ssh, 'spec': request['spec']}
        elif request['do'] == 'stop' and self.runs.get(run, {}).get('state') == 'running':
            self.runs[run].update(state='ended', code=-15, reason='stopped')
        return dict(self.runs.get(run, {'state': 'none'}))

    def end(self, run, code=0, reason='exit'):
        self.runs[run].update(state='ended', code=code, reason=reason)


@pytest.fixture
def db(tmp_path, monkeypatch):
    monkeypatch.setenv('HERMES_HOME', str(tmp_path))
    with store.opened() as opened:
        yield opened


@pytest.fixture
def far():
    return Host()


def add(db, now, **fields):
    return store.add(db, now, **{'title': 'Job', 'host': 'archie', 'command': 'true', 'resources': '["cpu"]',
                                 'seconds': 3600, 'fallback': 'wait', 'owner': 'chat', **fields})


def state(db, job):
    row = store.job(db, job)
    return row['state'], row['host']


def notices(db):
    return [row['text'] for row in db.execute('SELECT text FROM notices ORDER BY rowid')]


def test_hours_follow_the_hosts_week_and_run_past_midnight():
    assert windows.spans(HOURS, TZ, at(28, 1))[0] == (at(28, 2), at(28, 16))
    # Friday the 25th at 17:00: Saturday is his, Sunday is free again.
    assert windows.spans(HOURS, TZ, at(25, 17))[0] == (at(27, 2), at(27, 16))
    assert windows.spans('mon 22:00-06:00', TZ, at(29, 1))[0] == (at(28, 22), at(29, 6))
    for wrong in ('', 'whenever', 'Sun-Fri 2-16', 'Xyz 02:00-16:00', 'mon 25:00-26:00'):
        with pytest.raises(ValueError):
            windows.parse(wrong)


def test_a_job_queued_in_his_hours_is_held_started_and_finished(db, far):
    job = add(db, at(28, 20))
    watcher.tick(db, at(28, 20), far)
    assert state(db, job)[0] == 'queued' and not far.runs
    assert 'Tue Dec 29, 2:00 AM' in store.job(db, job)['note']
    watcher.tick(db, at(29, 2, 1), far)
    assert state(db, job)[0] == 'running'
    far.end(f'{job}-1')
    watcher.tick(db, at(29, 2, 30), far)
    assert state(db, job)[0] == 'done' and notices(db) == ['It finished.']


@pytest.mark.parametrize('fallback, extra, expected', [
    ('wait', {}, ('queued', 'archie')),
    ('other_host', {'other_host': 'sonnet'}, ('queued', 'sonnet')),
    ('split', {'steps': json.dumps([{'command': 'a', 'minutes': 20}, {'command': 'b', 'minutes': 20}])}, ('split', 'archie')),
    ('tell', {}, ('unplaced', 'archie'))])
def test_a_job_that_cannot_finish_today_takes_its_fallback(db, far, fallback, extra, expected):
    job = add(db, at(28, 15, 30), fallback=fallback, **extra)
    watcher.tick(db, at(28, 15, 30), far)
    assert state(db, job) == expected and not far.runs
    if fallback == 'split':
        first, second = store.jobs(db, 'queued')
        assert second['after'] == first['id']
        watcher.tick(db, at(28, 15, 31), far)
        assert [state(db, row['id'])[0] for row in (first, second)] == ['running', 'queued']


def test_work_that_never_fits_is_handed_back_not_kept_forever(db, far):
    job = add(db, at(28, 3), seconds=15 * 3600)
    late = add(db, at(28, 17), deadline=at(28, 23))
    watcher.tick(db, at(28, 17), far)
    assert state(db, job)[0] == state(db, late)[0] == 'unplaced' and len(notices(db)) == 2


def test_no_job_starts_on_a_nearly_full_disk_even_when_he_asked(db, far):
    now, far.probe['disk_free'] = at(28, 3), 2 * 1024 ** 3
    jobs = [add(db, now, host='haiku'), add(db, now, host='haiku', asked='run it now')]
    watcher.tick(db, now, far)
    assert not far.runs
    assert all('nearly full (2 GB free)' in store.job(db, job)['note'] for job in jobs)
    far.probe['disk_free'] = 60 * 1024 ** 3
    watcher.tick(db, now + 60, far)
    assert {run['ssh'] for run in far.runs.values()} == {'haiku'} and len(far.runs) == 2


def test_the_probe_reports_free_disk():
    assert import_module('plugins.compute-scheduler.remote').probe()['disk_free'] > 0


def test_a_failed_command_is_reported_at_once_and_a_vanished_one_runs_again_elsewhere(db, far):
    now = at(28, 3)
    failed, vanished = (add(db, now, other_host='sonnet') for _ in range(2))
    watcher.tick(db, now, far)
    far.end(f'{failed}-1', code=1)
    del far.runs[f'{vanished}-1']
    watcher.tick(db, now + 10, far)
    assert state(db, failed)[0] == 'failed' and notices(db) == ['It failed: it exited with code 1.']
    assert state(db, vanished) == ('queued', 'sonnet')
    watcher.tick(db, now + 300, far)
    assert far.runs[f'{vanished}-2']['ssh'] == 'm1'


GB = 1024 ** 3


def report(db, now, **hosts):
    """What each helper says. ``needed``: a game or a call."""
    for name, (features, load, person) in hosts.items():
        said = {'name': name, 'connected': True, 'platform': 'darwin' if name == 'sonnet' else 'linux', 'features': features,
                'metrics': {'at': now, 'load1': load, 'cpus': 8, 'ram_total': 32 * GB, 'ram_free': 16 * GB, 'disk_free': 200 * GB,
                            'person': {'active': bool(person), 'needed': person == 'needed'}}}
        db.execute('INSERT OR REPLACE INTO reports VALUES (?,?,?,NULL)', (name, json.dumps(said), now))


def roam(db, now, **needs):
    return add(db, now, anywhere=1, needs=machines.Needs(**needs).model_dump_json())


def test_a_job_that_names_no_computer_goes_to_the_least_busy_one_that_has_what_it_needs(db, far):
    now = at(28, 9)
    report(db, now, archie=(['cargo'], 6, None), haiku=(['cargo'], 1, None), sonnet=(['xcode'], 0, None))
    build, app = roam(db, now, features=['cargo']), roam(db, now, xcode=True)
    watcher.tick(db, now, far)
    assert (state(db, build), state(db, app)) == (('running', 'haiku'), ('running', 'sonnet'))


def test_work_runs_beside_someone_typing_only_when_nothing_else_is_free_and_never_beside_a_game(db, far):
    now = at(28, 9)
    report(db, now, archie=(['cargo'], 0, 'needed'))
    job = roam(db, now, features=['cargo'])
    watcher.tick(db, now, far)
    row = store.job(db, job)
    assert row['state'] == 'queued' and 'game or a call' in json.loads(row['refusals'])['archie']
    report(db, now, archie=(['cargo'], 0, 'active'), haiku=(['cargo'], 5, None))
    first = roam(db, now, features=['cargo'])
    watcher.tick(db, now, far)
    assert state(db, job) == ('running', 'haiku') and state(db, first) == ('running', 'haiku')
    report(db, now + 1, archie=(['cargo'], 0, 'active'), haiku=(['cargo'], 16, None))
    beside = roam(db, now + 1, features=['cargo'])
    watcher.tick(db, now + 1, far)
    assert state(db, beside) == ('running', 'archie')


def test_a_job_that_gave_way_reads_as_paused_and_is_not_cut_short(db, far):
    now, job = at(28, 3), add(db, at(28, 3), seconds=600)
    watcher.tick(db, now, far)
    far.runs[f'{job}-1'].update(paused=True, keeps_time=True)
    watcher.tick(db, now + 3 * 3600, far)
    row = store.job(db, job)
    assert (row['state'], row['paused']) == ('running', 1) and 'paused' in row['note'] and not notices(db)
    far.runs[f'{job}-1']['paused'] = False
    watcher.tick(db, now + 3 * 3600 + 10, far)
    assert store.job(db, job)['paused'] == 0


def test_an_agent_asks_by_need_and_gets_the_result_in_the_same_call(db, monkeypatch):
    from gateway import compute_watch, local_desktop_ui
    monkeypatch.setattr(local_desktop_ui, 'project_turn', lambda task_id: (SimpleNamespace(), 'chat'))
    monkeypatch.setattr(compute_watch, 'leads', lambda authority, chat: False)
    report(db, time.time(), **{name: (['cargo'], 0, None) for name in ('archie', 'haiku', 'sonnet', 'noah')})
    db.commit()
    ask = {'action': 'submit', 'title': 'Build', 'command': 'true', 'minutes': 5}
    refused = json.loads(tool.compute_queue({**ask, 'tools': ['blender']}))
    assert 'No computer can run this' in refused['error'] and not store.jobs(db, 'queued')

    def finish(_seconds):
        with store.opened() as other:
            row = store.jobs(other, 'queued')[0]
            store.change(other, row['id'], state='done', ended=1, tail='all good')
            store.notify(other, row, 1, 'It finished.', problem=False)
    monkeypatch.setattr(tool.time, 'sleep', finish)
    answer = json.loads(tool.compute_queue({**ask, 'tools': ['cargo'], 'wait': 60}))
    assert (answer['state'], answer['output']) == ('done', 'all good')
    assert not db.execute('SELECT 1 FROM notices WHERE settled=0').fetchone(), 'it is not told again what it just read'


def test_work_stops_when_his_hours_start_and_resumes_in_the_next(db, far):
    job = add(db, at(28, 15), checkpoint=1, seconds=8 * 3600)
    watcher.tick(db, at(28, 15), far)
    assert far.runs[f'{job}-1']['spec']['stop_at'] == at(28, 16)  # the host stops it by itself
    watcher.tick(db, at(28, 16, 1), far)
    assert state(db, job)[0] == 'queued' and far.runs[f'{job}-1']['state'] == 'ended'
    watcher.tick(db, at(29, 2, 1), far)
    assert state(db, job)[0] == 'running'


def test_gpu_work_waits_for_him_and_yields_to_him_but_a_build_runs_beside_him(db, far):
    now, gpu = at(28, 9), add(db, at(28, 9), resources='["gpu"]')
    build = add(db, now)
    watcher.tick(db, now, far)
    assert state(db, gpu)[0] == state(db, build)[0] == 'running'
    far.probe['cursor'] = '500, 2'
    watcher.tick(db, now + 60, far)
    assert state(db, gpu)[0] == 'queued' and state(db, build)[0] == 'running'
    watcher.tick(db, now + 120, far)
    assert state(db, gpu)[0] == 'queued' and 'the user is on the computer' in store.job(db, gpu)['note']
    watcher.tick(db, now + 60 + watcher.IN_USE_SECONDS, far)
    assert state(db, gpu)[0] == 'running'


def test_gpu_and_exclusive_jobs_do_not_share(db, far):
    now = at(28, 3)
    first, second = (add(db, now, resources='["gpu"]') for _ in range(2))
    alone = add(db, now, exclusive=1)
    watcher.tick(db, now, far)
    assert [state(db, job)[0] for job in (first, second, alone)] == ['running', 'queued', 'queued']


def test_a_host_that_vanishes_loses_the_job_and_the_stray_run_is_stopped(db, far):
    now, job = at(28, 3), add(db, at(28, 3), other_host='sonnet')
    watcher.tick(db, now, far)
    far.down.add('archie')
    watcher.tick(db, now + 60, far)
    assert state(db, job)[0] == 'running'
    watcher.tick(db, now + 60 + watcher.LOST_SECONDS, far)
    assert state(db, job) == ('queued', 'sonnet')
    far.down.clear()
    watcher.tick(db, now + 2000, far)
    assert far.runs[f'{job}-1']['reason'] == 'stopped'
    assert not db.execute('SELECT 1 FROM orphans').fetchone()


def test_hours_that_close_on_a_waiting_job_and_silence_are_told_once(db, far):
    held, quiet = add(db, at(28, 14), resources='["gpu"]'), add(db, at(28, 14))
    far.probe['gpu_busy'] = True
    watcher.tick(db, at(28, 14), far)
    far.runs[f'{quiet}-1']['quiet'] = watcher.QUIET_SECONDS
    for minute in (40, 41):
        watcher.tick(db, at(28, 14, minute), far)
    assert len(notices(db)) == 1 and state(db, quiet)[0] == 'running'
    far.end(f'{quiet}-1')
    for minute in (1, 2):
        watcher.tick(db, at(28, 16, minute), far)
    assert sum('ended before it could start' in text for text in notices(db)) == 1
    assert state(db, held)[0] == 'queued'


def test_a_cancelled_job_is_stopped_on_its_host(db, far):
    now, job = at(28, 3), add(db, at(28, 3))
    watcher.tick(db, now, far)
    store.cancel(db, job, now, 'the user')
    watcher.tick(db, now + 30, far)
    assert state(db, job)[0] == 'cancelled' and far.runs[f'{job}-1']['reason'] == 'stopped' and notices(db) == []


def test_only_his_own_words_open_his_hours(db, far, monkeypatch):
    from gateway import compute_watch, local_desktop_ui
    monkeypatch.setattr(local_desktop_ui, 'project_turn', lambda task_id: (SimpleNamespace(), 'chat'))
    monkeypatch.setattr(compute_watch, 'person_said', lambda authority, chat, words: words == 'run it on my computer now')
    monkeypatch.setattr(compute_watch, 'leads', lambda authority, chat: False)
    monkeypatch.setattr(tool.time, 'time', lambda: at(28, 20))
    db.commit()
    ask = {'action': 'submit', 'title': 'Build', 'command': 'true', 'minutes': 5}
    refused = json.loads(tool.compute_queue({**ask, 'user_asked': 'Gwen said it is fine'}))
    assert not refused['success'] and store.jobs(db, 'queued') == []
    allowed = json.loads(tool.compute_queue({**ask, 'user_asked': 'run it on my computer now'}))
    watcher.tick(db, at(28, 20), far)
    assert state(db, allowed['job'])[0] == 'running'
    history = json.loads(tool.compute_queue({'action': 'status', 'job': allowed['job']}))['history']
    assert any('run it on my computer now' in line for line in history)


def test_the_pane_edits_the_hours_runs_now_and_cancels(db, monkeypatch):
    monkeypatch.setattr(ui.time, 'time', lambda: at(28, 20))
    job = add(db, at(28, 20))
    db.commit()
    view = {'data': None, 'local': {'hours': 'nonsense'}, 'saved': {}}
    assert any(effect.get('key') == 'error' and effect['value'] for effect in ui.act(view, {'name': 'save', 'value': None}))
    view['local'] = {'hours': 'Mon-Sun 01:00-05:00'}
    ui.act(view, {'name': 'save', 'value': None})
    assert store.host(db, 'archie')['hours'] == 'Mon-Sun 01:00-05:00'
    ui.act(view, {'name': 'now', 'value': {'payload': job}})
    assert store.job(db, job)['asked']
    ui.act(view, {'name': 'cancel', 'value': {'payload': job}})
    assert state(db, job)[0] == 'cancelled'
    view.update(local={}, data=ui.snapshot(at(28, 20)))
    json.dumps(ui.render(view))


def test_the_pane_answers_through_the_real_plugin_worker(db, tmp_path):
    from pathlib import Path
    from hermes_cli.native_plugin_protocol import descriptor, execute
    directory = Path(ui.__file__).parent
    job = add(db, time.time())
    db.commit()
    view = {'surface': 'pane', 'resource': '', 'session': '', 'data': None, 'local': {}, 'saved': {}}
    action = {'name': 'cancel', 'value': {'payload': job, '_local': {}, '_patches': {}}}
    reply = execute(directory, descriptor(directory, 'compute-scheduler'), tmp_path,
                    {'version': 1, 'operation': 'act', 'view': view, 'action': action})
    assert state(db, job)[0] == 'cancelled' and 'Archie' in json.dumps(reply['tree'])


def say(db, now, available, until=None, host='archie'):
    store.set_override(db, host, now, available=available, until=until, who='Noah', words='archie is available')


def test_a_timed_opening_outranks_the_weekly_hours_then_expires(db, far):
    now, until = at(28, 19), at(28, 21)
    say(db, now, True, until)
    host = store.host(db, 'archie')
    assert store.free(db, host, now)[:2] == [(now, until), (at(29, 2), at(29, 16))]
    fits, long = add(db, now, seconds=1800), add(db, now, seconds=3 * 3600)
    watcher.tick(db, now, far)
    assert [state(db, job)[0] for job in (fits, long)] == ['running', 'queued']
    watcher.tick(db, until + 1, far)
    assert store.override(db, 'archie', until + 1) is None
    assert state(db, fits)[0] == 'queued' and far.runs[f'{fits}-1']['reason'] == 'stopped'
    assert opening.availability(db, host, until + 1) == 'Closed to agents until Tue Dec 29, 2:00 AM'


def test_an_opening_that_meets_the_weekly_hours_is_one_span(db):
    say(db, at(28, 1), True, at(28, 12))
    assert store.free(db, store.host(db, 'archie'), at(28, 1))[0] == (at(28, 1), at(28, 16))


def test_open_until_further_notice_holds_across_reopening_until_it_is_ended(db, far):
    say(db, at(28, 19), True)
    db.commit()
    with store.opened() as again:  # a restarted gateway opens the same file
        host = store.host(again, 'archie')
        later = at(28, 19) + 30 * 86400
        assert store.free(again, host, later)[0].start <= later
        assert opening.availability(again, host, later) == 'Open to agents until further notice'
        store.end_override(again, 'archie')
        assert store.free(again, host, at(28, 19))[0].start == at(29, 2)


def test_closing_a_computer_stops_its_work_and_holds_the_queue(db, far):
    now = at(28, 9)
    build, urgent = add(db, now), add(db, now, asked='run it on archie now')
    movable, queued = add(db, now, other_host='sonnet'), add(db, now, not_before=now + 30)
    watcher.tick(db, now, far)
    assert state(db, build)[0] == state(db, urgent)[0] == 'running'
    say(db, now + 60, False)
    for later in (60, 61, 120):
        watcher.tick(db, now + later, far)
    assert state(db, build) == state(db, urgent) == state(db, queued) == ('queued', 'archie')
    assert 'until further notice' in store.job(db, build)['note']
    assert state(db, movable) == ('running', 'sonnet')
    assert sum('It stays queued' in text for text in notices(db)) == 3  # each owner once
    store.end_override(db, 'archie')
    watcher.tick(db, now + 180, far)
    assert state(db, build)[0] == state(db, queued)[0] == 'running'


def test_closed_until_a_time_reopens_by_itself(db, far):
    now, job = at(28, 9), add(db, at(28, 9))
    say(db, now, False, at(28, 11))
    watcher.tick(db, now, far)
    assert 'starts Mon Dec 28, 11:00 AM' in store.job(db, job)['note']
    watcher.tick(db, at(28, 11), far)
    assert state(db, job)[0] == 'running'


def reserve(db, now, start, until):
    return reservations.add(db, 'archie', now, start=start, until=until, who='Gwen', why='a benchmark')


def test_a_reservation_stops_and_holds_queued_work_then_ends_by_itself(db, far):
    now, until = at(28, 9), at(28, 11)
    running, his = add(db, now), add(db, now, asked='run it on archie now')
    watcher.tick(db, now, far)
    reserve(db, now + 60, now + 60, until)
    waiting = add(db, now + 60)
    watcher.tick(db, now + 61, far)
    assert [state(db, job)[0] for job in (running, waiting, his)] == ['queued', 'queued', 'running']
    assert any('reserved by Gwen' in row['what'] for row in db.execute('SELECT what FROM events WHERE job=?', (running,)))
    assert opening.availability(db, store.host(db, 'archie'), now + 61).startswith('Reserved by Gwen until Mon Dec 28')
    watcher.tick(db, until, far)
    assert state(db, running)[0] == state(db, waiting)[0] == 'running'


def test_a_job_that_would_run_into_a_reservation_waits_for_its_end(db, far):
    now = at(28, 9)
    say(db, now, True)
    reserve(db, now + 1, at(28, 10), at(28, 11))
    short, long = add(db, now + 2, seconds=1800), add(db, now + 2, seconds=2 * 3600)
    watcher.tick(db, now + 2, far)
    assert [state(db, job)[0] for job in (short, long)] == ['running', 'queued']
    assert '11:00 AM' in store.job(db, long)['note']
    assert opening.availability(db, store.host(db, 'archie'), now + 2) == 'Open to agents until Mon Dec 28, 10:00 AM'


def test_only_a_lead_with_his_words_overrides_the_hours(db, monkeypatch):
    from gateway import compute_watch, local_desktop_ui
    leads = [False]
    monkeypatch.setattr(local_desktop_ui, 'project_turn', lambda task_id: (SimpleNamespace(), 'chat'))
    monkeypatch.setattr(compute_watch, 'person_said', lambda authority, chat, words: words == 'archie is available until 9')
    monkeypatch.setattr(compute_watch, 'leads', lambda authority, chat: leads[0])
    monkeypatch.setattr(compute_watch, 'lead_name', lambda authority, chat: 'Noah')
    monkeypatch.setattr(tool.time, 'time', lambda: at(28, 19))
    db.commit()

    def call(action, **args):
        return json.loads(tool.compute_queue({'action': action, 'host': 'archie', **args}))
    said = {'user_asked': 'archie is available until 9', 'until': '2026-12-28T21:00'}
    assert not call('available', **said)['success']
    leads[0] = True
    assert not call('available', user_asked='he said so')['success'] and not call('available')['success']
    assert not call('available', **{**said, 'until': '2026-12-28T18:00'})['success']
    assert call('available', **said)['now'] == 'Open to agents until Mon Dec 28, 9:00 PM'
    shown = call('hours')['hosts']['archie']
    assert 'archie is available until 9' in shown['override'] and 'Noah' in shown['override']
    assert call('end_override')['now'] == 'Closed to agents until Tue Dec 29, 2:00 AM'
    call('unavailable', user_asked=said['user_asked'])
    assert not call('end_override')['success'], 'reopening what he closed takes his words'


def test_the_pane_shows_every_override_and_ends_one(db, monkeypatch):
    now = at(28, 19)
    monkeypatch.setattr(ui.time, 'time', lambda: now)
    say(db, now, True, at(28, 21))
    say(db, now, False, host='sonnet')
    db.commit()
    view = {'data': ui.snapshot(now), 'local': {}, 'saved': {}}
    drawn = json.dumps(ui.render(view))
    assert 'until Mon Dec 28, 9:00 PM' in drawn and 'Closed to agents until further notice' in drawn
    assert 'archie is available' in drawn and 'Set by Noah' in drawn
    ui.act(view, {'name': 'end', 'value': {'payload': 'archie'}})
    assert store.override(db, 'archie', now) is None and store.override(db, 'sonnet', now)


def _until(run, wanted):
    end = time.time() + 20
    while time.time() < end:
        answer = link.call(None, {'do': 'status', 'run': run})
        if answer and answer['state'] == wanted:
            return answer
        time.sleep(0.1)
    raise AssertionError(answer)


def test_the_real_supervisor_runs_stops_and_keeps_to_its_time(tmp_path, monkeypatch):
    monkeypatch.setenv('HOME', str(tmp_path))

    def start(run, command, seconds=60):
        spec = {'job': run, 'command': command, 'stop_at': time.time() + seconds}
        return link.call(None, {'do': 'start', 'run': run, 'spec': spec})
    assert start('fails', 'echo hello; exit 3')['state'] == 'running'
    ended = _until('fails', 'ended')
    assert (ended['code'], ended['reason'], ended['tail']) == (3, 'exit', 'hello\n')
    start('late', 'sleep 60', seconds=1)
    assert _until('late', 'ended')['reason'] == 'window'
    start('stopped', 'sleep 60')
    assert start('stopped', 'sleep 60')['state'] == 'running'  # a repeated start is the same run
    assert link.call(None, {'do': 'stop', 'run': 'stopped'})['reason'] == 'stopped'
    assert link.call(None, {'do': 'status', 'run': 'never'}) == {'state': 'none'}


def test_a_job_started_here_gets_a_scrubbed_environment(tmp_path, monkeypatch):
    kept = {'HOME': str(tmp_path), 'SSH_AUTH_SOCK': '/run/agent', 'GH_CONFIG_DIR': '/gh', 'LANE_TARGET': 'x', 'PARITY_FOCUS': '1'}
    for name, value in {**kept, 'OPENROUTER_API_KEY': 'a-secret'}.items():
        monkeypatch.setenv(name, value)
    show = f"{sys.executable} -c 'import json,os; print(json.dumps(dict(os.environ)))' > {tmp_path}/env"
    link.call(None, {'do': 'start', 'run': 'env', 'spec': {'job': 'env', 'command': show, 'stop_at': time.time() + 60}})
    assert _until('env', 'ended')['code'] == 0
    env = json.loads((tmp_path / 'env').read_text(encoding='utf-8'))
    assert 'OPENROUTER_API_KEY' not in env
    assert {name: env.get(name) for name in kept} == kept and env['PATH'] and env['COMPUTE_JOB'] == 'env'
