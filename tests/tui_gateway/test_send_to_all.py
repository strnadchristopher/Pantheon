"""A broadcast encodes its frame once, reaches each socket once, and survives a failing peer."""
import json
import logging

from tui_gateway import transport as transport_mod
from tui_gateway.transport import accepts_encoded

FRAME = {"jsonrpc": "2.0", "method": "event", "params": {"type": "x"}}


class Encoded:
    def __init__(self):
        self.got = []

    @accepts_encoded
    def write(self, obj, *, encoded=None):
        self.got.append(encoded)
        return True


class Plain:
    def __init__(self):
        self.got = []

    def write(self, obj):
        self.got.append(obj)
        return True


class Broken:
    def write(self, obj):
        raise OSError("gone")


def test_one_encoding_reaches_every_client_once(monkeypatch):
    real, calls = transport_mod.serialize_frame, []

    def counted(*args, **kwargs):
        calls.append(1)
        return real(*args, **kwargs)

    monkeypatch.setattr(transport_mod, "serialize_frame", counted)
    clients, plain = [Encoded() for _ in range(50)], Plain()
    transport_mod.send_to_all([Broken(), None, *clients, clients[0], plain], FRAME, logging.getLogger("t"))
    assert len(calls) == 1
    assert all(len(c.got) == 1 and json.loads(c.got[0]) == FRAME for c in clients)
    assert plain.got == [FRAME]
