import pytest

from terminal_backends.process_registry import ProcessRegistry, ProcessSession
from terminal_backends.process_registry_completion import (
    ProcessPublication as Phase,
    claim_publication,
    transition_process_publication,
)
from tools.process_registry_wait_policy import _claim_notify_if_running


def test_process_completion_is_claimed_before_publication():
    publishing = transition_process_publication(Phase.UNCLAIMED, Phase.PUBLISHING)
    assert publishing is Phase.PUBLISHING
    assert transition_process_publication(publishing, Phase.PUBLISHED) is Phase.PUBLISHED


@pytest.mark.parametrize(("current", "target"), [
    (Phase.UNCLAIMED, Phase.PUBLISHED),
    (Phase.PUBLISHED, Phase.PUBLISHING),
    (Phase.PUBLISHING, Phase.PUBLISHING),
])
def test_process_completion_cannot_skip_or_repeat_claim(current, target):
    with pytest.raises(ValueError, match=f"{current.name} -> {target.name}"):
        transition_process_publication(current, target)


def test_wait_can_promote_notifications_until_exit_claims_publication():
    registry = ProcessRegistry()
    running = ProcessSession("running", "synthetic")
    finishing = ProcessSession("finishing", "synthetic")
    with registry._lock:
        registry._running[running.id] = running
        registry._running[finishing.id] = finishing
        claim_publication(finishing)

    assert _claim_notify_if_running(registry, running)
    assert running.notify_on_complete
    assert not _claim_notify_if_running(registry, finishing)
    assert not finishing.notify_on_complete
