import pytest

from terminal_backends.process_registry_completion import ProcessPublication as Phase, transition_process_publication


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
