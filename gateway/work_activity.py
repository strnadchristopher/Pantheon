"""The iPhone's one Live Activity: everything asked for, on the lock screen, also while the app is closed.

The app starts the activity and hands over its push token (``push.activity``, ``work_activity`` in
``gateway.ready`` ``features``). From then on every change of the list goes to it through Apple, at most one per
``_EVERY`` seconds unless something newly needs the person. The gateway never starts one: Apple shows an alert
for that, and only Needs You and Ready for Review may alert."""
import asyncio
from functools import partial
import json
import logging
from pathlib import Path
import time

from gateway import phone_push
from persistence.core.errors import AuthorityRefusal
from utils.files import read_json_or_empty

logger = logging.getLogger(__name__)
TOKENS = Path('notify') / 'pantheon-activities.json'
_EVERY = 15
#: An unchanged list is sent again before iOS calls it out of date.
_REFRESH = 20 * 60
_STALE = 45 * 60
#: iOS ends an activity after eight hours; its token is useless soon after.
_KEEP = 12 * 3600
LINES = 3
DOTS = 8


def content(snapshot):
    """What the lock screen shows: the headline and the first asks that are not Done, each with its dots."""
    live = [item for item in snapshot['work'] if item['state'] != 'done']
    return {'headline': snapshot['headline'],
            'needsYou': sum(item['state'] == 'needs_you' for item in live),
            'running': sum(item['state'] == 'running' for item in live),
            'review': sum(item['state'] == 'review' for item in live),
            'lines': [{'id': item['id'][:200], 'title': item['title'][:60], 'state': item['state'],
                       'line': ' '.join(item['line'].split())[:110],
                       'dots': [part['state'] for part in item['parts']][:DOTS] or [item['state']]}
                      for item in live[:LINES]]}


def payload(state, now):
    """The push for *state*. Nothing left to show ends the activity."""
    over = not state['lines']
    aps = {'timestamp': int(now), 'event': 'end' if over else 'update', 'content-state': state}
    aps.update({'dismissal-date': int(now)} if over else {'stale-date': int(now + _STALE)})
    return {'aps': aps}


async def register_rpc(connection, ref, params):
    """Keep this activity's token, or with ``ended`` forget it."""
    token = phone_push.authorized_token(connection, params, {'profile', 'token', 'environment', 'ended'})
    if params.get('environment') not in phone_push.HOSTS or not isinstance(params.get('ended', False), bool):
        raise AuthorityRefusal('invalid_params', field='environment')
    if await asyncio.to_thread(phone_push.settings) is None:
        return {'registered': False}
    from gateway.session_home_attention import _authorize, watch
    authority, actor = _authorize(connection)

    def edit(tokens):
        for old in [key for key, held in tokens.items() if held['at'] < time.time() - _KEEP]:
            del tokens[old]
        tokens.pop(token, None)
        if not params.get('ended'):
            tokens[token] = {'environment': params['environment'], 'owner': actor.subject, 'at': time.time()}
    await asyncio.to_thread(phone_push.change, authority.profile_id, TOKENS, edit)
    watch(authority)
    return {'registered': not params.get('ended', False)}


def _send(home, owner, state, urgent):
    now = time.time()
    tokens = {token: held for token, held in read_json_or_empty(Path(home) / TOKENS).items()
              if held['owner'] == owner and held['at'] >= now - _KEEP}
    gone = phone_push.send_activity(tokens, json.dumps(payload(state, now), ensure_ascii=False), 10 if urgent else 5)
    if not state['lines']:
        gone = list(tokens)
    if gone:
        phone_push.change(home, TOKENS, lambda held: [held.pop(token, None) for token in gone])


async def look(authority):
    """Send the list to the activities that do not show it yet. Called about once a second."""
    from gateway.session_home_attention import _next_snapshot, signature
    home = authority.profile_id
    tokens = await asyncio.to_thread(read_json_or_empty, Path(home) / TOKENS)
    if not tokens:
        return
    told = authority.__dict__.setdefault('_work_activity_told', {})
    now, seen = time.monotonic(), signature(authority)
    for owner in {held['owner'] for held in tokens.values()}:
        mine = sorted(token for token, held in tokens.items() if held['owner'] == owner)
        last = told.get(owner) or {'at': float('-inf'), 'seen': None, 'state': None, 'tokens': None}
        waited = now - last['at']
        if (seen, mine) == (last['seen'], last['tokens']) and waited < _EVERY:
            continue
        state = content(await _next_snapshot(authority, owner))
        before = last['state']
        urgent = before is None or state['needsYou'] > before['needsYou']
        same = state == before and mine == last['tokens']
        if same and waited < _REFRESH or not urgent and mine == last['tokens'] and waited < _EVERY:
            told[owner] = {**last, 'seen': seen if same else last['seen']}
            continue
        told[owner] = {'at': now, 'seen': seen, 'state': state, 'tokens': mine}
        await asyncio.to_thread(_send, home, owner, state, urgent)


def handlers(connection):
    return {'push.activity': partial(register_rpc, connection)}
