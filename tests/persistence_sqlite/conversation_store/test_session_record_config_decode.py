"""Listing rows decode ``model_config`` once: recency snapshots build thousands of records."""
import json

from persistence.sqlite.conversation.sessions import session_record


def test_a_readable_model_config_is_decoded_once_and_an_unreadable_one_is_still_flagged(monkeypatch):
    stored = json.dumps({'_branched_from': 'parent', 'note': 'x' * 1000})
    decoded = []
    loads = json.loads
    monkeypatch.setattr(json, 'loads', lambda text, *a, **k: decoded.append(text) or loads(text, *a, **k))

    record = session_record({'id': 's', 'model_config': stored})
    assert decoded.count(stored) == 1
    assert (record.branched_from, record.model_config_corrupt) == ('parent', False)
    for raw, corrupt in (('{broken', True), ('{}', False), ('[1]', False), ('  ', False), (None, False)):
        assert session_record({'id': 's', 'model_config': raw}).model_config_corrupt is corrupt
