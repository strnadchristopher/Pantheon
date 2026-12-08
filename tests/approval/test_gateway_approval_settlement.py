import pytest

from approval.gateway_wait import ApprovalSettlement as Settlement, _ApprovalEntry


@pytest.mark.parametrize(("steps", "projection"), [
    ([(Settlement.ANSWERED, "deny")], ("deny", None, False)),
    ([(Settlement.WITHDRAWN, "disconnected")], (None, "disconnected", False)),
    ([(Settlement.EXPIRED, None)], (None, None, True)),
    ([(Settlement.INTERRUPTING, "stopped")], (None, "stopped", False)),
    ([(Settlement.INTERRUPTING, "stopped"), (Settlement.ANSWERED, "once")], ("once", None, False)),
    ([(Settlement.INTERRUPTING, "stopped"), (Settlement.WITHDRAWN, "stopped")], (None, "stopped", False)),
    ([(Settlement.WITHDRAWN, "disconnected"), (Settlement.WITHDRAWN, "replaced")], (None, "replaced", False)),
    ([(Settlement.WITHDRAWN, "disconnected"), (Settlement.EXPIRED, None)], (None, None, True)),
    ([(Settlement.WITHDRAWN, "disconnected"), (Settlement.INTERRUPTING, "stopped")], (None, "stopped", False)),
])
def test_approval_settlement_projects_answer_withdrawal_or_expiry(steps, projection):
    entry = _ApprovalEntry({"command": "synthetic"})
    for state, detail in steps:
        entry.transition(state, detail)
    assert (entry.result, entry.cancelled, entry.expired) == projection


def test_answer_cannot_be_replaced_after_settlement():
    entry = _ApprovalEntry({"command": "synthetic"})
    entry.transition(Settlement.ANSWERED, "deny")
    with pytest.raises(ValueError, match="ANSWERED -> EXPIRED"):
        entry.transition(Settlement.EXPIRED)
    assert entry.result == "deny"
