"""screen reads list modes inside bundled short flags; a fixed word list misses them."""

import pytest

from approval.detection.patterns import detect_hardline_command


def _blocked(command: str) -> bool:
    result = detect_hardline_command(command)
    return bool(result[0] if isinstance(result, tuple) else result)


@pytest.mark.parametrize("command", [
    "screen -Dls reboot",
    "screen -dmls reboot",
    "screen -Rls reboot",
    "screen -lsD reboot",
    "screen -dlist reboot",
    "screen -dls shutdown",
])
def test_bundled_list_modes_take_a_session_filter_not_a_program(command):
    assert not _blocked(command)


@pytest.mark.parametrize("command", ["screen -dm reboot", "screen -S x reboot", "screen -dmS x reboot"])
def test_bundles_without_a_list_mode_still_run_the_program(command):
    assert _blocked(command)
