"""Automatic housekeeping preserves scratch without a provenance record in every served home."""

import os
import time
from types import SimpleNamespace

import gateway.run as gateway_run
from hermes_constants import get_scratch_dir


class _OneTickStopEvent:
    def __init__(self):
        self.waited = False

    def is_set(self):
        return self.waited

    def wait(self, timeout=None):
        self.waited = True
        return True


def test_housekeeping_never_sweeps_unrecorded_scratch_in_served_homes(scratch_prune_spawns, tmp_path, monkeypatch):
    import hermes_constants as constants
    from agent.checkpoints import maintenance as checkpoint_maintenance

    launch = tmp_path / "launch"
    served, unused = launch / "profiles" / "b", launch / "profiles" / "c"
    for home in (launch, served, unused):
        home.mkdir(parents=True)
        (home / "config.yaml").write_text("model:\n  provider: nous\n", encoding="utf-8")
    monkeypatch.setenv("HERMES_HOME", str(launch))
    # Its ``git gc`` is not what this test is about, and it can block for tens of seconds.
    monkeypatch.setattr(checkpoint_maintenance, "auto_prune_from_config", lambda: None)
    runner = SimpleNamespace(config=SimpleNamespace(
        multiplex_profiles=True,
        _runtime_profile_homes=(("default", launch), ("b", served), ("c", unused))))

    # Resolving a scratch root is not cleanup authorization.
    monkeypatch.setattr(constants, "_scratch_pruned_roots", set(), raising=False)
    scratches = [get_scratch_dir(home) for home in (launch, served)]
    for scratch in scratches:
        (scratch / ".last_prune").touch()
    scratch_prune_spawns.clear()

    gateway_run._start_gateway_housekeeping(_OneTickStopEvent(), interval=0, runner=runner)
    assert scratch_prune_spawns == []  # inside the stamped hour: a tick starts nothing

    two_hours_ago = time.time() - 2 * 3600
    for scratch in scratches:
        os.utime(scratch / ".last_prune", (two_hours_ago, two_hours_ago))
    gateway_run._start_gateway_housekeeping(_OneTickStopEvent(), interval=0, runner=runner)
    assert scratch_prune_spawns == []  # elapsed time cannot authorize the legacy sweep

    gateway_run._start_gateway_housekeeping(_OneTickStopEvent(), interval=0, runner=runner)
    assert scratch_prune_spawns == []
    # A served profile that never wrote a scratch folder is given none (no folder, stamp or child).
    assert not (unused / "cache" / "scratch").exists()
