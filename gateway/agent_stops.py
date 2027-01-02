"""Exchanges between two agents that went round too often without the user, and wait for a manager.

Each stop is one durable record beside the outbox. The stopped messages stay in ``agent_outbox`` (``entry['stop']``)
while it is open. The record is written before the outbox follows (``followed``), so ``session_agent_message.flush``
can finish a release or a settlement that a crash cut short. A settled stop keeps the words it closed.
"""
import time
import uuid

from gateway.agent_outbox import change, load

KEY = 'agent_message_outbox:v1:stops'
PREFIX = 'stop-'
KEEP_SECONDS = 30 * 86400  # how long a closed stop can still be read


def listed(store):
    return list(load(store.state_meta.get(KEY)).values())


def get(store, stop_id):
    return load(store.state_meta.get(KEY)).get(stop_id)


def open_for(store, pair):
    return next((stop for stop in listed(store) if stop['state'] == 'open' and stop['pair'] == pair), None)


def create(store, *, pair, between, projects, level, why):
    """*pair*: who the two are, whatever chat they use now. *projects*: whose managers may settle it."""
    now = time.time()
    stop = {'id': PREFIX + uuid.uuid4().hex[:10], 'pair': pair, 'between': between, 'projects': projects,
            'level': level, 'why': why, 'at': now, 'level_at': now, 'told': [], 'woke_at': 0, 'state': 'open'}

    def edit(held):
        for key in [key for key, old in held.items()
                    if old['state'] != 'open' and now - old['ended_at'] > KEEP_SECONDS]:
            del held[key]
        held[stop['id']] = stop
    change(store, edit, KEY)
    return stop


def update(store, stop_id, **fields):
    change(store, lambda held: held[stop_id].update(fields) if stop_id in held else None, KEY)


def close(store, stop_id, state, *, by, note='', messages=()):
    """End an open stop; False when somebody else already did."""
    def edit(held):
        stop = held.get(stop_id)
        if stop is None or stop['state'] != 'open':
            return False
        stop.update(state=state, by=by, note=note, messages=list(messages), ended_at=time.time(),
                    followed=False)
        return True
    return change(store, edit, KEY)


def last_wake(store, pair):
    """When a stop of this pair last started a turn, closed ones included: a pair cannot buy wakes by looping."""
    return max((stop['woke_at'] for stop in listed(store) if stop['pair'] == pair), default=0)
