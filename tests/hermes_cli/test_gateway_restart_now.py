"""``gateway restart`` asks the live gateway to stop now, and only believes the gateway it asked."""
from __future__ import annotations

import pytest

from hermes_cli import gateway_restart_now as now


@pytest.mark.parametrize(("ack", "accepted"), [
    ({"pid": 7, "force": True, "pausing": True}, True),
    ({"pid": 7, "force": True, "already_stopping": True}, True),
    ({"pid": 7, "force": True}, False),
    ({"pid": 8, "force": True, "pausing": True}, False),
    ({"pid": 7, "pausing": True}, False),  # predates the forced restart: it would wait for idle
    (None, False),
])
def test_only_the_named_gateways_forced_answer_counts(monkeypatch, ack, accepted):
    asked = []
    monkeypatch.setattr("gateway.control_socket.pause_gateway_for_update",
                        lambda *_args, **kwargs: asked.append(kwargs["force"]) or ack)
    assert now.request_restart_now(7) is accepted
    assert asked == [True]


def test_an_unreachable_gateway_falls_back(monkeypatch):
    def refuse(*_args, **_kwargs):
        raise OSError("no socket")
    monkeypatch.setattr("gateway.control_socket.pause_gateway_for_update", refuse)
    assert now.request_restart_now(7) is False


def test_ctrl_c_ends_with_a_sentence_and_130(capsys):
    with pytest.raises(SystemExit) as stopped, now.clean_interrupt():
        raise KeyboardInterrupt
    assert stopped.value.code == 130
    assert "still goes ahead" in capsys.readouterr().out
