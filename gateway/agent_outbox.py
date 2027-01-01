"""Agent messages that are saved but not yet a turn of their recipient (``gateway.session_agent_message``).

One ``state_meta`` value holds them all, so they outlive a restart. An entry leaves only once its recipient's
admission is committed (or its subagent read it); its ``id`` and ``batch`` make a repeat after a crash the same
admission.

An entry of kind ``fyi`` never becomes a turn. It waits for its recipient's next one, which claims it (``turn``) and
carries it in its own user message; it leaves once that turn is known to have stored or finished with it. An entry
with a ``stop`` waits for a manager (``gateway.agent_stops``).

Every entry that leaves keeps a receipt under its ``id``, written first. A sender's turn that a restart runs again
finds it, so words already read, batched or settled are not saved a second time.
"""
import json
import time

from persistence.core.errors import AuthorityRefusal

KEY = 'agent_message_outbox:v1:held'
SENT_KEY = 'agent_message_outbox:v1:scheduled'
RECEIPT_KEY = 'agent_message_outbox:v1:receipts'
RECEIPT_SECONDS = 30 * 86400
#: Scheduled messages: (how many, within seconds), to one agent and to all of them.
EACH_LIMITS = ((2, 3600), (12, 86400))
ALL_LIMIT = (6, 3600)


def load(raw):
    try:
        held = json.loads(raw or '{}')
    except ValueError:
        return {}
    return held if isinstance(held, dict) else {}


def change(store, edit, key=KEY):
    """Run *edit* on the entries under compare-and-swap and return what it returned."""
    if store.state_meta.get(key) is None:
        store.state_meta.set(key, '{}')
    for _ in range(64):
        raw = store.state_meta.get(key)
        held = load(raw)
        result = edit(held)
        value = json.dumps(held, separators=(',', ':'))
        if value == raw or store.state_meta.replace(key, raw, value):
            return result
    raise AuthorityRefusal('session_busy', detail='The saved messages kept changing; try again.')


def entries(store):
    """Every saved message, oldest first."""
    return list(load(store.state_meta.get(KEY)).values())


def add(store, entry):
    """Save *entry*; the same message twice is saved once, also after it left."""
    def edit(held):
        # In this order: a receipt is written before its entry goes, so an absent entry without one is new.
        if entry['id'] not in held and not receipt(store, entry['id']):
            held[entry['id']] = entry
    change(store, edit)


def receipt(store, key):
    """How message *key* left the outbox (``handled`` or ``returned``), or None."""
    return (load(store.state_meta.get(RECEIPT_KEY)).get(key) or {}).get('how')


def update(store, ids, **fields):
    def edit(held):
        for key in ids:
            if key in held:
                held[key].update(fields)
    change(store, edit)


def remove(store, ids, how='handled'):
    """Take *ids* out and return the entries this call removed, so two readers never both get one."""
    now, there = time.time(), load(store.state_meta.get(KEY))
    leaving = [key for key in ids if key in there]
    if not leaving:
        return []

    def note(receipts):
        for key in [key for key, old in receipts.items() if now - old['at'] > RECEIPT_SECONDS]:
            del receipts[key]
        for key in leaving:
            receipts.setdefault(key, {'at': now, 'how': how})
    change(store, note, RECEIPT_KEY)
    return change(store, lambda held: [held.pop(key) for key in ids if key in held])


def release(store, stop_id):
    """Let a stop's messages go at the next pass, as the start of a new chain."""
    def edit(held):
        for entry in held.values():
            if entry.get('stop') == stop_id:
                del entry['stop']
                # due=1 is past, and still tells ``flush`` a running subagent was not nudged yet.
                entry.update(why='', due=1, sender={**entry['sender'], 'hops': 1})
    change(store, edit)


def reserve_scheduled(store, to, now=None):
    """Count one scheduled message to *to* and return 0, or the seconds until one is allowed."""
    now = time.time() if now is None else now

    def edit(sent):
        for who in list(sent):
            sent[who] = [at for at in sent[who] if now - at < 86400]
            if not sent[who]:
                del sent[who]
        mine, everyone = sent.get(to, []), [at for times in sent.values() for at in times]
        wait = 0
        for times, (most, within) in (*((mine, limit) for limit in EACH_LIMITS), (everyone, ALL_LIMIT)):
            recent = sorted(at for at in times if now - at < within)
            if len(recent) >= most:
                wait = max(wait, recent[-most] + within - now)
        if not wait:
            sent[to] = [*mine, now]
        return wait
    return change(store, edit, SENT_KEY)
