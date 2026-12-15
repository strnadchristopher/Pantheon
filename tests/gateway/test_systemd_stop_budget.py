"""Signal-driven stops under systemd must fit the live ``TimeoutStopSec``.

2026-12-15 Noah outage: ``restart_drain_timeout`` 60s plus the 60s shutdown-watchdog grace gave a
120s leash, while systemd SIGKILLs at ``TimeoutStopSec=90s`` measured from SIGTERM. The gateway was
SIGKILLed mid-drain with no watchdog stack dump, and the loop's 10-12s lag on the loaded host ate
into the window before the handler even armed the watchdog. The fix reads the live systemd budget at
boot (as it already does for launchd) and caps both drain and leash inside it.
"""

from __future__ import annotations

import subprocess
from types import SimpleNamespace

import pytest

from gateway.restart import (
    SYSTEMD_STOP_HEADROOM_S,
    SYSTEMD_WATCHDOG_DUMP_MARGIN_S,
    effective_stop_drain_timeout,
    effective_stop_watchdog_delay,
    parse_systemd_timespan,
    read_systemd_timeout_stop_s,
    systemd_service_unit,
)
from gateway.shutdown_watchdog import resolve_shutdown_watchdog_delay

_USER_CGROUP = "0::/user.slice/user-1000.slice/user@1000.service/app.slice/hermes-gateway.service\n"
_SYSTEM_CGROUP = "0::/system.slice/hermes-gateway.service\n"


@pytest.mark.parametrize("text, seconds", [
    ("1min 30s", 90.0), ("90s", 90.0), ("90", 90.0), ("2min", 120.0), ("1h", 3600.0),
    ("500ms", 0.5), ("infinity", None), ("", None), ("nonsense", None), ("5 parsecs", None),
])
def test_parse_systemd_timespan(text, seconds):
    assert parse_systemd_timespan(text) == seconds


def test_systemd_service_unit_from_cgroup():
    env = {"INVOCATION_ID": "abc"}
    assert systemd_service_unit(env, _USER_CGROUP) == ("hermes-gateway.service", True)
    assert systemd_service_unit(env, _SYSTEM_CGROUP) == ("hermes-gateway.service", False)
    # Not systemd-run (a terminal, a test): no budget, fail-open.
    assert systemd_service_unit({}, _USER_CGROUP) is None
    assert systemd_service_unit(env, "0::/user.slice/user-1000.slice/session-3.scope\n") is None


def test_read_systemd_timeout_stop_queries_the_owning_manager():
    calls = []

    def run(argv, **_kw):
        calls.append(argv)
        return subprocess.CompletedProcess(argv, 0, stdout="1min 30s\n", stderr="")

    got = read_systemd_timeout_stop_s(environ={"INVOCATION_ID": "x"}, cgroup_text=_USER_CGROUP, run=run,
                                      platform="linux")
    assert got == 90.0
    assert calls == [["systemctl", "--user", "show", "-p", "TimeoutStopUSec", "--value", "hermes-gateway.service"]]
    # Fail-open everywhere it cannot know.
    assert read_systemd_timeout_stop_s(environ={"INVOCATION_ID": "x"}, cgroup_text=_USER_CGROUP, run=run,
                                       platform="darwin") is None

    def broken(argv, **_kw):
        raise subprocess.TimeoutExpired(argv, 5)

    assert read_systemd_timeout_stop_s(environ={"INVOCATION_ID": "x"}, cgroup_text=_USER_CGROUP, run=broken,
                                       platform="linux") is None


def _runner(*, budget, supervisor="systemd", signal=True, drain=60.0):
    return SimpleNamespace(_restart_drain_timeout=drain, _launchd_exit_timeout_s=budget,
                           _stop_budget_supervisor=supervisor, _stop_requested_by_signal=signal)


def test_incident_shape_leash_and_drain_fit_inside_systemd_budget():
    """The exact 2026-12-15 numbers: 60s drain, 60s watchdog grace, TimeoutStopSec=90s."""
    runner = _runner(budget=90.0)
    leash = effective_stop_watchdog_delay(runner, resolve_shutdown_watchdog_delay(60.0))
    drain = effective_stop_drain_timeout(runner)
    # Before the fix the leash was 120s: SIGKILL (at 90s) always beat the watchdog's stack dump.
    assert leash <= 90.0 - SYSTEMD_WATCHDOG_DUMP_MARGIN_S
    assert drain <= 90.0 - SYSTEMD_STOP_HEADROOM_S
    # The leash must also survive the measured 10-12s SIGTERM-to-handler lag on a loaded loop.
    assert leash + 12.0 < 90.0


def test_non_signal_and_unsupervised_stops_keep_configured_budget():
    assert effective_stop_drain_timeout(_runner(budget=90.0, signal=False)) == 60.0
    assert effective_stop_drain_timeout(_runner(budget=None, supervisor=None)) == 60.0
    # launchd keeps its own (tighter) reserve; the systemd margins do not leak into it.
    launchd = _runner(budget=60.0, supervisor="launchd", drain=180.0)
    from gateway.restart import LAUNCHD_STOP_CLEANUP_RESERVE_S
    assert effective_stop_drain_timeout(launchd) == 60.0 - LAUNCHD_STOP_CLEANUP_RESERVE_S


def test_runtime_init_reads_systemd_budget_when_not_under_launchd(monkeypatch):
    from gateway import run_config_loaders

    monkeypatch.setattr("gateway.restart.read_systemd_timeout_stop_s", lambda: 90.0)
    assert run_config_loaders.GatewayConfigLoadersMixin._load_systemd_stop_timeout(60.0) == 90.0
    monkeypatch.setattr("gateway.restart.read_systemd_timeout_stop_s", lambda: None)
    assert run_config_loaders.GatewayConfigLoadersMixin._load_systemd_stop_timeout(60.0) is None
