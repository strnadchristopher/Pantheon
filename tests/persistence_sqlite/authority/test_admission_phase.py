import pytest

from persistence.authority.admissions import AdmissionStatus as Status, transition_admission
from persistence.authority.vocabulary import STEERING


@pytest.mark.parametrize(("source", "targets"), [
    (Status.QUEUED, {Status.STARTED, Status.TERMINAL}),
    (Status.STARTED, {Status.STARTED, Status.QUEUED, Status.UNKNOWN, Status.TERMINAL}),
    (Status.UNKNOWN, {Status.STARTED, Status.TERMINAL}),
    (Status.TERMINAL, set()),
])
def test_admission_transitions_allow_claim_recovery_and_settlement(source, targets):
    for target in Status:
        if target in targets:
            assert transition_admission(source, target) is target
        else:
            with pytest.raises(ValueError, match=f"{source} -> {target}"):
                transition_admission(source, target)


def test_only_an_unfinished_steer_transfer_can_return_from_terminal_to_queued():
    assert transition_admission(Status.TERMINAL, Status.QUEUED, outcome=STEERING) is Status.QUEUED
    with pytest.raises(ValueError, match="terminal -> queued"):
        transition_admission(Status.TERMINAL, Status.QUEUED, outcome="steered")
