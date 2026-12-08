import pytest

from gateway.session_producer_lifecycle import ProducerTurnPhase as Phase, transition_producer_turn


@pytest.mark.parametrize(("current", "target"), [
    (Phase.EXECUTING, Phase.AWAITING_DELIVERY),
    (Phase.EXECUTING, Phase.CLOSED),
    (Phase.AWAITING_DELIVERY, Phase.CLOSED),
])
def test_producer_turn_can_finish_execution_then_delivery(current, target):
    assert transition_producer_turn(current, target) is target


@pytest.mark.parametrize(("current", "target"), [
    (Phase.AWAITING_DELIVERY, Phase.EXECUTING),
    (Phase.CLOSED, Phase.AWAITING_DELIVERY),
])
def test_producer_turn_cannot_return_to_execution_or_delivery(current, target):
    with pytest.raises(ValueError, match=f"{current.name} -> {target.name}"):
        transition_producer_turn(current, target)
