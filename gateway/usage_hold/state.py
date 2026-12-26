"""The owner's usage holds: one stored record per chat, changed by compare-and-set.

A record is ``{'revision': int, 'holds': [hold, ...]}``, newest last. A hold is its wire fields plus
``private`` (never sent). The open hold is the last one while it is not ``resolved``, and it resolves only
once its continuation is admitted. One owner process writes the
records, so the in-memory copy answers the drain without storage I/O. Contract:
``docs/usage-hold-contract.md``.
"""
from __future__ import annotations

import copy
import json
import logging
import threading
import time
import uuid

from gateway.session_persistence import authority_persistence
from gateway.usage_hold import route as routes
from persistence.core.errors import AuthorityRefusal

logger = logging.getLogger(__name__)

KEY_PREFIX = 'gateway.usage_hold.v1.'
REQUEST_PREFIX = 'usage-hold:'
KEEP_RESOLVED_S = 7 * 24 * 3600
#: An automatic continuation that stops again within this counts against early resume.
REPEAT_WINDOW_S = 30 * 60
_BACKOFF_S = 15 * 60
_BACKOFF_MAX_S = 6 * 3600
_now = time.time  # tests move the clock here


def clock() -> float:
    return _now()


def view(hold: dict | None) -> dict | None:
    return None if hold is None else copy.deepcopy({k: v for k, v in hold.items() if k != 'private'})


def is_open(hold: dict | None) -> bool:
    return hold is not None and hold['state'] != 'resolved'


def expired(hold: dict) -> bool:
    return (not is_open(hold)
            and hold['resolution']['resolved_at'] <= _now() - KEEP_RESOLVED_S)


def _latest(record: dict | None) -> dict | None:
    return record['holds'][-1] if record and record['holds'] else None


def wait_option(resets_at) -> dict:
    return {'id': 'wait', 'kind': 'wait', 'label': 'Wait for reset', 'resets_at': resets_at}


def resolve(hold: dict, outcome: str, by: str, *, route=None, model=None, continued=None) -> None:
    hold.update(state='resolved', options=[], phase=None, error=None, resolution={
        'outcome': outcome, 'resolved_by': by, 'resolved_at': _now(), 'route': route, 'model': model,
        'model_label': None if model is None else routes.model_label(model), 'continued_session_id': continued})


def continued(hold: dict) -> None:
    """Resolve ``hold`` as continued in its own chat: by the switch under way, else by the reset."""
    chosen = hold['state'] == 'switching'
    target = hold['selection'] if chosen else hold['exhausted']
    resolve(hold, 'continued', 'choice' if chosen else 'reset', route=target['route'], model=target['model'])


class UsageHolds:
    def __init__(self, authority):
        self.authority = authority
        self.store = authority_persistence(authority)
        self.lock = threading.RLock()
        self.records: dict[str, tuple[str, dict]] = {}
        self.tasks: dict[str, object] = {}
        self.watch = self.loop = self.wake = None
        for entry in self.store.state_meta.list_prefix(KEY_PREFIX):
            try:
                record = json.loads(entry.value)
                record['holds'] = list(record['holds'])
            except (TypeError, ValueError, KeyError):
                logger.warning('Ignoring an unreadable usage hold record %s', entry.key)
                continue
            self.records[entry.key[len(KEY_PREFIX):]] = (entry.value, record)

    # -- reads (no I/O) ----------------------------------------------------------------------------

    def latest(self, session_id: str) -> dict | None:
        return _latest(self.records.get(session_id, (None, None))[1])

    def open_view(self, session_id: str) -> dict | None:
        hold = self.latest(session_id)
        return view(hold) if is_open(hold) else None

    def holding(self, session_id: str) -> bool:
        """Whether nothing but the hold's own continuation may run in this chat."""
        return is_open(self.latest(session_id))

    def blocks(self, session_id: str, head) -> bool:
        return head is not None and self.holding(session_id) and not str(head['request_id']).startswith(REQUEST_PREFIX)

    # -- the one writer ----------------------------------------------------------------------------

    def change(self, session_id: str, edit, *, publish=True):
        """Run ``edit(record)`` and store it; ``edit`` returns the hold it changed, else None.
        Returns the changed hold."""
        with self.lock:
            raw, current = self.records.get(session_id, (None, None))
            record = copy.deepcopy(current) if current else {'revision': 0, 'holds': []}
            hold = edit(record)
            if hold is None:
                return None
            record['revision'] += 1
            hold['revision'] = record['revision']
            self._store(session_id, raw, record)
            if publish:
                self.publish(session_id, hold)
            self._wake()
            return hold

    def _store(self, session_id, raw, record):
        record['holds'] = [h for h in record['holds']
                           if not expired(h)]
        new = json.dumps(record, sort_keys=True)
        key = KEY_PREFIX + session_id
        if raw is None:
            self.store.state_meta.set(key, new)
        elif not self.store.state_meta.replace(key, raw, new):
            raise AuthorityRefusal('stale_generation', detail='The usage hold changed under its writer')
        self.records[session_id] = (new, record)

    def publish(self, session_id, hold):
        live = self.authority.sessions.get(session_id)
        if live is not None:
            live.event_stream.publish(session_id, {'hold': view(hold)}, event_type='usage_hold.changed')

    def _wake(self):
        if self.loop is not None and not self.loop.is_closed():
            self.loop.call_soon_threadsafe(self.wake.set)

    def edit_open(self, session_id, hold_id, apply, **kwargs):
        """``apply(hold)`` on the open hold ``hold_id``; a False return leaves it unchanged."""
        def edit(record):
            hold = _latest(record)
            if not is_open(hold) or hold['hold_id'] != hold_id or apply(hold) is False:
                return None
            return hold
        return self.change(session_id, edit, **kwargs)

    # -- opening -----------------------------------------------------------------------------------

    def open(self, session_id, row, *, route, model, resets_at, config) -> dict:
        """The hold for the stop of admission ``row`` (the same one when settlement is retried)."""
        existing = self.latest(session_id)
        if existing and existing['private']['admission_id'] == row['admission_id']:
            return existing
        options = routes.switch_options(config, route, model)

        def edit(record):
            now = _now()
            previous = _latest(record)
            if is_open(previous):
                # Its continuation (or an older client's retry) ran and hit the limit before we said so.
                continued(previous)
                previous['revision'] = record['revision']
            label = routes.route_label(route)
            hold = {
                'hold_id': f'uh_{uuid.uuid4().hex[:16]}', 'session_id': session_id, 'state': 'offered',
                'reason': 'usage_limit', 'sentence': f'{label} ran out of usage.',
                'exhausted': {'route': route, 'label': label, 'model': model, 'model_label': routes.model_label(model)},
                'resets_at': resets_at, 'opened_at': now, 'options': [*options, wait_option(resets_at)],
                'selection': None, 'phase': None, 'error': None, 'resolution': None,
                'private': {'admission_id': row['admission_id'], 'principal_id': row['principal_id'],
                            'payload': row['payload'], 'winners': [], **self._repeat_guard(previous, resets_at, now)}}
            record['holds'].append(hold)
            return hold
        return self.change(session_id, edit, publish=False)

    @staticmethod
    def _repeat_guard(previous, resets_at, now) -> dict:
        """A healthy account reading can hide a spent model limit: after an automatic continuation
        that stops again, wait for the named reset, or back off when there is none."""
        resolution = (previous or {}).get('resolution') or {}
        if resolution.get('resolved_by') != 'reset' or now - resolution['resolved_at'] > REPEAT_WINDOW_S:
            return {'repeats': 0, 'early_after': 0.0}
        repeats = previous['private'].get('repeats', 0) + 1
        backoff = min(_BACKOFF_S * 2 ** (repeats - 1), _BACKOFF_MAX_S)
        return {'repeats': repeats, 'early_after': None if resets_at else now + backoff}

    # -- choosing ----------------------------------------------------------------------------------

    def choose(self, session_id, hold_id, option_id, expected_state, request_id) -> tuple[str, dict]:
        """``(outcome, hold)``. Blocking; the caller starts the work of an accepted switch."""
        self.refresh(session_id)
        with self.lock:
            record = self.records.get(session_id, (None, None))[1]
            hold = next((h for h in (record or {}).get('holds', ()) if h['hold_id'] == hold_id), None)
            if hold is None or expired(hold):
                raise AuthorityRefusal('not_found', field='hold_id')
            outcome = self._refusal(hold, option_id, expected_state, request_id)
            if outcome is not None:
                return outcome, view(hold)

            def claim(current):
                current['private']['winners'].append(request_id)
                self._apply_choice(current, option_id)
            return 'accepted', view(self.edit_open(session_id, hold_id, claim))

    @staticmethod
    def _refusal(hold, option_id, expected_state, request_id) -> str | None:
        if request_id in hold['private']['winners']:
            return 'accepted'
        if hold['state'] == 'resolved':
            return 'already_resolved'
        if hold['state'] != expected_state:
            return 'already_chosen'
        if option_id != 'dismiss' and option_id not in {option['id'] for option in hold['options']}:
            return 'option_unavailable'
        return None

    def _apply_choice(self, hold, option_id):
        if option_id == 'dismiss':
            resolve(hold, 'dismissed', 'dismiss')
            return
        option = next(option for option in hold['options'] if option['id'] == option_id)
        model = option.get('model')
        hold['selection'] = {
            'option_id': option_id, 'kind': option['kind'], 'route': option.get('route'), 'label': option['label'],
            'model': model, 'model_label': option.get('model_label'), 'chosen_at': _now()}
        hold['error'] = None
        if option['kind'] == 'wait':
            hold['state'] = 'waiting'
            hold['private'].pop('auto_failed', None)
            hold['options'] = [o for o in hold['options'] if o['kind'] == 'switch']
        else:
            hold.update(state='switching', options=[], phase=None)
            # Each attempt has its own request ids: a second pick must not be answered by the first's receipts.
            hold['private'].update(driver='gateway', attempt=hold['private'].get('attempt', 0) + 1)

    # -- ending without a continuation -------------------------------------------------------------

    def supersede(self, session_id, by: str):
        """A person's new message, a hand-picked model or a reset of the chat ends the hold; nothing
        continues by itself after it."""
        with self.lock:
            hold = self.latest(session_id)
            if hold is None or (is_open(hold) and hold['private'].get('driver') == 'client'):
                return None  # that client's own admission is the choice
            was_open = is_open(hold)
            if not was_open and hold['private'].get('followed'):
                return None

            def edit(record):
                current = _latest(record)
                if was_open:
                    resolve(current, 'dismissed' if by == 'dismiss' else 'superseded', by)
                current['private']['followed'] = True
                return current
            return self.change(session_id, edit, publish=was_open)

    def followed(self, session_id):
        """The chat moved on from the latest hold: an older client's retry is its own action again."""
        def edit(record):
            current = _latest(record)
            if current is None or is_open(current) or current['private'].get('followed'):
                return None
            current['private']['followed'] = True
            return current
        self.change(session_id, edit, publish=False)

    def reoffer(self, session_id, hold_id, error: str, *, auto_failed=False):
        """A switch, or the continuation at the reset (``auto_failed``: it is not tried again by itself),
        that could not start: offered again, with the reason."""
        def apply(hold):
            resets_at = hold['resets_at']
            hold.update(state='offered', selection=None, phase=None, error=error,
                        options=[wait_option(resets_at)])
            hold['private'].pop('driver', None)
            if auto_failed:
                hold['private']['auto_failed'] = True
        if self.edit_open(session_id, hold_id, apply):
            self.refresh(session_id)

    # -- the reading and the reset -----------------------------------------------------------------

    def refresh(self, session_id) -> dict:
        """Bring an offered or waiting hold's options up to the current reading; returns the seat's row."""
        hold = self.latest(session_id)
        if not is_open(hold) or hold['state'] == 'switching':
            return {}
        exhausted = hold['exhausted']
        with routes.owner_scope(self.authority):
            config = routes.profile_config()
            options = routes.switch_options(config, exhausted['route'], exhausted['model'])
            row = routes.reading(config, exhausted['route'])
        _spent, window_reset = routes.spent_reset(row)

        def apply(current):
            if current['state'] == 'switching':
                return False
            resets_at = current['resets_at']
            if resets_at is None and window_reset and window_reset > _now():
                resets_at = window_reset
            fresh = [*options, *([wait_option(resets_at)] if current['state'] == 'offered' else [])]
            if fresh == current['options'] and resets_at == current['resets_at']:
                return False
            current.update(options=fresh, resets_at=resets_at)
        self.edit_open(session_id, hold['hold_id'], apply)
        return row

    def reset_due(self, session_id) -> bool:
        """Whether the usage is back and the chat should continue by itself."""
        row = self.refresh(session_id)
        hold = self.latest(session_id)
        if not is_open(hold) or hold['state'] == 'switching' or hold['private'].get('auto_failed'):
            return False
        now, resets_at, early_after = _now(), hold['resets_at'], hold['private'].get('early_after')
        return bool(resets_at and now >= resets_at) or (
            early_after is not None and now >= early_after and routes.has_usage_again(row, hold['opened_at']))
