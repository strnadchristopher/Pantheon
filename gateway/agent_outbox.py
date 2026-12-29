"""Agent messages that are saved but not yet a turn of their recipient (``gateway.session_agent_message``).

One ``state_meta`` value holds them all, so they outlive a restart. An entry leaves only once its recipient's
admission is committed (or its subagent read it); its ``id`` and ``batch`` make a repeat after a crash the same
admission.
"""
import json

from persistence.core.errors import AuthorityRefusal

KEY = 'agent_message_outbox:v1:held'


def _load(raw):
    try:
        held = json.loads(raw or '{}')
    except ValueError:
        return {}
    return held if isinstance(held, dict) else {}


def _change(store, edit):
    """Run *edit* on the entries under compare-and-swap and return what it returned."""
    if store.state_meta.get(KEY) is None:
        store.state_meta.set(KEY, '{}')
    for _ in range(64):
        raw = store.state_meta.get(KEY)
        held = _load(raw)
        result = edit(held)
        value = json.dumps(held, separators=(',', ':'))
        if value == raw or store.state_meta.replace(KEY, raw, value):
            return result
    raise AuthorityRefusal('session_busy', detail='The saved messages kept changing; try again.')


def entries(store):
    """Every saved message, oldest first."""
    return list(_load(store.state_meta.get(KEY)).values())


def add(store, entry):
    """Save *entry*; the same message twice is saved once."""
    _change(store, lambda held: held.setdefault(entry['id'], entry))


def update(store, ids, **fields):
    def edit(held):
        for key in ids:
            if key in held:
                held[key].update(fields)
    _change(store, edit)


def remove(store, ids):
    """Take *ids* out and return the entries this call removed, so two readers never both get one."""
    return _change(store, lambda held: [held.pop(key) for key in ids if key in held])
