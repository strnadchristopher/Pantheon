"""G5: routines that need the person come first, say why, read in plain words, and reach the phone once."""
import asyncio
import json
from types import SimpleNamespace

import pytest

from starlette.testclient import TestClient  # imported before the home guard

from cron import scheduler, schedule_words
from hermes_cli import web_server
from gateway import notifications, routine_attention, session_runtime_workers
from tests.hermes_cli.test_routines_dashboard import _action, _create_script, _run_script

# The sibling's `dashboard` fixture (authenticated app on an isolated home), registered rather than imported.
pytest_plugins = ['tests.hermes_cli.test_routines_dashboard']


@pytest.mark.parametrize('display, words', [
    ('every 30m', 'Every 30 minutes'), ('every 60m', 'Every hour'), ('every 120m', 'Every 2 hours'),
    ('every 1440m', 'Every day'), ('0 9 * * 1-5', 'Weekdays at 9:00 AM'), ('30 18 * * *', 'Every day at 6:30 PM'),
    ('0 8 * * 1', 'Every Monday at 8:00 AM'), ('0 10 * * 0,6', 'Weekends at 10:00 AM'),
    ('*/15 * * * *', 'Every 15 minutes'), ('0 */4 * * *', 'Every 4 hours'), ('5 * * * *', 'Every hour at :05'),
    ('0 7 1 * *', 'Monthly on the 1st at 7:00 AM'), ('once at 2026-12-21 08:00', 'Once on Dec 21 at 8:00 AM'),
    ('0 9 1 1 *', '0 9 1 1 *'), ('', 'No schedule'),
])
def test_schedules_read_in_plain_words(display, words):
    assert schedule_words.describe(display) == words


def test_a_failed_routine_needs_you_comes_first_and_can_run_now(dashboard, monkeypatch):
    client, home = dashboard
    monkeypatch.setattr(scheduler, '_launch_external_cron_worker', lambda job: False)
    # With self-repair off nobody is fixing it, so the failure itself needs the person.
    (home / 'config.yaml').write_text('model: test-model\ncron:\n  routine_repair:\n    enabled: false\n', encoding='utf-8')
    (home / 'scripts' / 'check.sh').touch()
    quiet = _create_script(client, name='Quiet check')
    broken = _create_script(client, name='Broken check')
    _run_script(home, quiet['id'], 'echo fine\n')
    _run_script(home, broken['id'], 'echo boom >&2\nexit 3\n')
    rows = client.get('/api/routines').json()['routines']
    assert rows[0]['name'] == 'Broken check'
    first = rows[0]
    assert first['needs_you']['kind'] == 'failed' and first['needs_you']['reason']
    assert first['needs_you']['subject'] == '“Broken check” stopped working'
    assert 'exit' not in first['needs_you']['reason'] and first['why'].startswith('Script exited with code 3')
    assert first['schedule_text'] == 'Every hour'
    assert {row['name']: row['needs_you'] for row in rows}['Quiet check'] is None
    response = _action(client, 'run', quiet['id'])
    assert response.status_code == 200, response.text
    from cron.jobs import get_job
    assert get_job(quiet['id']).get('manual_run_at')


class _Meta:
    def __init__(self):
        self.values = {}

    def get(self, key):
        return self.values.get(key)

    def set(self, key, value):
        self.values[key] = value


def _authority(transports):
    store = SimpleNamespace(state_meta=_Meta())
    return SimpleNamespace(events=transports, persistence=store, profile_id='/nonexistent', sessions={}, executing={})


def _row(rid, kind='failed', at='2026-12-20T05:00:00'):
    return {'id': rid, 'name': f'Routine {rid}', 'needs_you': {'kind': kind, 'reason': 'The last run failed.', 'at': at}}


def test_a_new_need_is_pushed_once_and_reaches_the_phone_only_when_nobody_is_looking(monkeypatch):
    frames, phone = [], []
    desk = SimpleNamespace(write=frames.append)
    authority = _authority({'a': desk})
    rows = [_row('r1')]
    monkeypatch.setattr(routine_attention, 'snapshot', lambda authority: {
        'routines': list(rows), 'items': [], 'needs_you_count': len(rows)})
    monkeypatch.setattr(routine_attention, 'authority_persistence', lambda authority: authority.persistence)
    monkeypatch.setattr(notifications, 'authority_persistence', lambda authority: authority.persistence)

    async def tracked(authority, work):
        return work()
    monkeypatch.setattr(session_runtime_workers, 'tracked_write', tracked)
    monkeypatch.setattr(routine_attention, 'notify_phone', lambda authority, title, why, group: phone.append(
        (title, why, group)) or 'sent')

    # The first look after this ships only records what already needed the person.
    assert asyncio.run(routine_attention.look(authority)) == [] and phone == [] and frames == []
    rows.append(_row('r2'))
    fresh = asyncio.run(routine_attention.look(authority))
    assert [row['id'] for row in fresh] == ['r2']
    event, notice = [frame['params'] for frame in frames]
    assert event['type'] == 'routines.needs_you' and event['payload']['routine_id'] == 'r2'
    # The one notification is the gate's; ``routines.needs_you`` only refreshes the Routines view.
    wire = notice['payload']['notification']
    assert (wire['title'], wire['routine_id'], wire['state']) == ('Needs You: Routine r2', 'r2', 'open')
    # The notice is plain words, never the raw failure text.
    assert phone == [('“Routine r2” needs a hand', "Pantheon couldn't sort it out alone. Open the routine to see what it tried.",
                      'r2')]
    assert event['payload']['name'] == '“Routine r2” needs a hand' and event['payload']['title'] == 'Routine r2'
    assert asyncio.run(routine_attention.look(authority)) == []  # told once
    # Someone has Pantheon in front of them: the push still goes, the phone stays quiet.
    desk.pantheon_foreground = True
    rows.append(_row('r3', kind='approval', at=None))
    asyncio.run(routine_attention.look(authority))
    # A run waiting on an approval is told by the prompt itself, not a second time as a routine.
    assert [frame['params']['type'] for frame in frames[2:]] == ['routines.needs_you'] and len(phone) == 1
    # A routine that recovers and fails again is new again.
    rows[:] = [row for row in rows if row['id'] != 'r2']
    asyncio.run(routine_attention.look(authority))
    assert frames[-1]['params']['payload']['notification']['cleared_reason'] == 'resolved'
    desk.pantheon_foreground = False
    rows.append(_row('r2', at='2026-12-21T05:00:00'))
    asyncio.run(routine_attention.look(authority))
    assert [group for _, _, group in phone] == ['r2', 'r2']
    assert json.loads(authority.persistence.state_meta.get(routine_attention.KEY))


def test_the_phone_notifier_is_the_existing_script_and_is_skipped_without_one(tmp_path, monkeypatch):
    authority = SimpleNamespace(profile_id=str(tmp_path))
    monkeypatch.setattr('hermes_constants.get_hermes_home', lambda: tmp_path)
    assert routine_attention.notify_phone(authority, 'Title', 'Why', 'g') is None
    script = tmp_path / 'scripts' / 'notify' / 'hermes_notify.py'
    script.parent.mkdir(parents=True)
    script.write_text('import sys, json\nprint(json.dumps(sys.argv[1:]))\n', encoding='utf-8')
    said = json.loads(routine_attention.notify_phone(authority, 'Nightly build', 'The last run failed.', 'job-1'))
    assert said == ['--title', 'Nightly build', '--why', 'The last run failed.', '--channels', 'iphone',
                    '--group', 'job-1', '--level', 'alert']


def test_config_yaml_turns_the_phone_notifier_off(tmp_path):
    from hermes_constants import get_hermes_home
    authority = SimpleNamespace(profile_id=str(tmp_path))
    script = tmp_path / 'scripts' / 'notify' / 'hermes_notify.py'
    script.parent.mkdir(parents=True)
    script.write_text('print("sent")\n', encoding='utf-8')
    config = get_hermes_home() / 'config.yaml'
    assert routine_attention.notify_phone(authority, 'Title', 'Why', 'g') == 'sent'  # on by default
    config.write_text('cron:\n  routine_phone_notify: false\n', encoding='utf-8')
    assert not routine_attention._phone_enabled()
    config.write_text('cron:\n  routine_phone_notify: true\n', encoding='utf-8')
    assert routine_attention._phone_enabled()


def _looker(monkeypatch, rows):
    frames, phone = [], []
    authority = _authority({'a': SimpleNamespace(write=frames.append)})
    monkeypatch.setattr(routine_attention, 'snapshot', lambda authority: {
        'routines': [dict(row) for row in rows], 'items': [], 'needs_you_count': len(rows)})
    monkeypatch.setattr(routine_attention, 'authority_persistence', lambda authority: authority.persistence)
    monkeypatch.setattr(notifications, 'authority_persistence', lambda authority: authority.persistence)

    async def tracked(authority, work):
        return work()
    monkeypatch.setattr(session_runtime_workers, 'tracked_write', tracked)
    monkeypatch.setattr(routine_attention, 'notify_phone', lambda authority, title, why, group: phone.append(
        (title, why)) or 'sent')
    asyncio.run(routine_attention.look(authority))  # the first look only records
    return authority, phone


def test_a_routine_failing_every_run_is_told_once_not_once_per_run(monkeypatch):
    rows = []
    authority, phone = _looker(monkeypatch, rows)
    for minute in range(20):  # the same routine fails again every 15 minutes
        rows[:] = [_row('bookmarks', at=f'2026-12-21T{5 + minute // 4:02d}:{minute % 4 * 15:02d}:00')]
        asyncio.run(routine_attention.look(authority))
    assert len(phone) == 1


def test_an_ask_is_told_once_per_key_and_reminds_once_per_period(monkeypatch):
    ask = {'kind': 'ask', 'key': 'new-port', 'subject': 'Time for a new qBittorrent port',
           'body': 'Get one from Windscribe.', 'reason': 'Get one from Windscribe.', 'reminder': 0}
    rows = []
    authority, phone = _looker(monkeypatch, rows)
    rows[:] = [{'id': 'guard', 'name': 'Keep the qBittorrent port open', 'needs_you': dict(ask)}]
    for _ in range(5):
        asyncio.run(routine_attention.look(authority))
    assert phone == [('Time for a new qBittorrent port', 'Get one from Windscribe.')]
    rows[0]['needs_you']['reminder'] = 1  # a day later and still open
    asyncio.run(routine_attention.look(authority))
    asyncio.run(routine_attention.look(authority))
    assert len(phone) == 2
