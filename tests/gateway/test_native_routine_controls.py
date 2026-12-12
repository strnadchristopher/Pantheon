"""Use real native tickets and the mounted dashboard. No production profiles or model calls."""
import httpx
import pytest

from tests.gateway.test_native_http_auth import daemon, headers, ticket


@pytest.mark.platforms("linux")
def test_native_routine_lifecycle_and_meter_in_owning_profile(tmp_path):
    with daemon(tmp_path) as (home, descriptor), httpx.Client(
        base_url=descriptor['api_origin'], trust_env=False, timeout=30,
    ) as client:
        def request(path, body=None, profile='current'):
            return client.request('GET' if body is None else 'POST', path, params={'profile': profile},
                                  headers=headers(ticket(home, descriptor)), json=body)

        def ok(path, body=None):
            response = request(path, body)
            assert response.status_code == 200, response.text
            return response.json()

        assert client.get('/api/routines').status_code == 401
        assert request('/api/routines', profile='other').status_code == 403
        (home / 'scripts').mkdir(exist_ok=True)
        (home / 'scripts' / 'digest.py').write_text('print("Calendar changed")\n')
        created = ok('/api/routines/create', {'name': 'Calendar conflicts', 'schedule': 'every 12h',
            'script': 'digest.py', 'no_agent': True, 'deliver': 'local', 'routine_lifetime': 'briefing',
            'routine_notify': 'changes', 'origin_session_id': 'fixture-home'})
        job_id = created['id']

        def row(snapshot):
            return next(job for job in snapshot['routines'] if job['id'] == job_id)

        def change(action, **fields):
            payload = {'action': action, 'id': job_id, **fields}
            result = row(ok('/api/routines/action', payload))
            assert row(ok('/api/routines')) == result
            return result

        item = row(ok('/api/routines'))
        assert item['mode'] == 'script' and item['lifetime'] == 'briefing'
        assert item['origin_session_id'] == 'fixture-home'
        assert item['care']['enabled'] is False
        assert change('pause')['state'] == 'paused'
        assert change('notify', value='failures')['notify'] == 'failures'
        assert change('care', value='on')['care']['enabled'] is True
        assert change('budget', value='5000')['care']['budget'] == 5000
        assert change('lifetime', value='review')['review_at']
        assert change('resume')['state'] == 'active'
        attack = {'action': 'pause', 'id': job_id}
        assert request('/api/routines/action', attack, profile='other').status_code == 403
        assert row(ok('/api/routines'))['state'] == 'active'
