"""pantheon-deadman / pantheon-switch against a disposable runtime, never the live one.

Reproduces the 2026-12-15 Noah outage: a one-click cutover stopped the gateway, the stop ran ~92s,
the dead-man counted three failed minutes as a crash and switched to a "known-good" release that
could not resolve the configured ``claude-max`` seat, so every turn failed while /health was green.

``systemctl``, ``curl`` and ``logger`` are stubs on PATH whose behaviour comes from files in the
sandbox; releases are fake directories whose ``venv/bin/python`` prints a canned preflight verdict.
"""

from __future__ import annotations

import json
import os
import sqlite3
import stat
import subprocess
import time
from pathlib import Path

import pytest

REPO = Path(__file__).resolve().parents[2]
SCRIPTS = REPO / "scripts" / "fork-runtime"
GOOD, BROKEN, CURRENT, OLD = "rel-good", "rel-no-claude-max", "rel-current", "rel-old-good"

pytestmark = pytest.mark.skipif(os.name != "posix", reason="bash scripts")


def _exe(path: Path, body: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text("#!/usr/bin/env bash\n" + body)
    path.chmod(path.stat().st_mode | stat.S_IEXEC | stat.S_IXGRP | stat.S_IXOTH)


class Sandbox:
    def __init__(self, tmp: Path):
        self.tmp = tmp
        self.rt = tmp / "runtime"
        self.cfg = tmp / "config"
        self.bin = tmp / "bin"
        self.sysd = self.cfg / "systemd" / "user"
        self.calls = tmp / "systemctl.calls"
        (self.rt / "releases").mkdir(parents=True)
        for rel, ok in ((GOOD, True), (BROKEN, False), (CURRENT, True), (OLD, True)):
            verdict = json.dumps({"ok": ok, "failures": {} if ok else {"claude-max": "Unknown provider 'claude-max'"}})
            _exe(self.rt / "releases" / rel / "venv" / "bin" / "python", f"echo '{verdict}'\n")
        for unit in ("hermes-gateway", "hermes-dashboard"):
            drop = self.sysd / f"{unit}.service.d" / "90-hermes-fork-runtime.conf"
            drop.parent.mkdir(parents=True)
            drop.write_text(f"[Service]\nExecStart={self.rt}/releases/{CURRENT}/venv/bin/python -m x\n")
        (self.rt / "active").write_text(CURRENT + "\n")
        (self.tmp / "home").mkdir()
        self.set(state="active", health="down", stop="1min 30s")
        # systemctl: answers ActiveState/TimeoutStopUSec from files, records every other call.
        _exe(self.bin / "systemctl", f"""
echo "$*" >> {self.calls}
case "$*" in
  *"-p ActiveState"*) cat {tmp}/state ;;
  *"-p TimeoutStopUSec"*) cat {tmp}/stop ;;
  *is-active*) [ "$(cat {tmp}/state)" = active ] ;;
  *restart*) [ -f {tmp}/heal-on-restart ] && echo up > {tmp}/health ;;
esac
exit 0
""")
        _exe(self.bin / "curl", f'[ "$(cat {tmp}/health)" = up ]\n')
        _exe(self.bin / "logger", "exit 0\n")

    def set(self, **files: str) -> None:
        for name, value in files.items():
            (self.tmp / name).write_text(value)

    def env(self, **extra: str) -> dict[str, str]:
        return {
            "PATH": f"{self.bin}:/usr/bin:/bin", "HOME": str(self.tmp / "home"), "TMPDIR": str(self.tmp),
            "HERMES_HOME": str(self.tmp / "home"), "HERMES_FORK_RUNTIME_ROOT": str(self.rt),
            "XDG_CONFIG_HOME": str(self.cfg), "PANTHEON_SWITCH": str(SCRIPTS / "pantheon-switch"),
            "PANTHEON_NO_NOTIFY": "1", "PANTHEON_SWITCH_WAIT_S": "2", **extra,
        }

    def deadman(self, **extra: str) -> subprocess.CompletedProcess[str]:
        return subprocess.run(["bash", str(SCRIPTS / "pantheon-deadman")], env=self.env(**extra),
                              capture_output=True, text=True, timeout=60, check=False)

    def switch(self, *args: str) -> subprocess.CompletedProcess[str]:
        return subprocess.run(["bash", str(SCRIPTS / "pantheon-switch"), *args], env=self.env(),
                              capture_output=True, text=True, timeout=60, check=False)

    def gateway_release(self) -> str:
        text = (self.sysd / "hermes-gateway.service.d" / "90-hermes-fork-runtime.conf").read_text()
        return text.split("/releases/")[1].split("/")[0]

    def restarted(self) -> bool:
        return self.calls.exists() and "restart" in self.calls.read_text()


@pytest.fixture
def sb(tmp_path: Path) -> Sandbox:
    return Sandbox(tmp_path)


def _fail_minutes(sb: Sandbox, n: int, **extra: str) -> None:
    """n dead-man ticks, the first one far enough back that the window has elapsed."""
    for i in range(n):
        sb.deadman(**extra)
        if i == 0 and (sb.rt / "deadman-fails").exists():
            count, _first = (sb.rt / "deadman-fails").read_text().split()
            (sb.rt / "deadman-fails").write_text(f"{count} {int(time.time()) - 3600}\n")


def test_cutover_stop_is_not_a_crash(sb: Sandbox) -> None:
    """The race: the gateway is deactivating (a 92s stop) and the cutover holds the switching marker."""
    (sb.rt / "known-good").write_text(GOOD)
    sb.set(state="deactivating")
    for _ in range(6):
        out = sb.deadman(PANTHEON_DEADMAN_FAILS="3")
        assert "standing down" in out.stdout
    assert not sb.restarted()
    assert not (sb.rt / "deadman-fails").exists()

    # Same with the unit already inactive but a live cutover holding the marker.
    sb.set(state="inactive")
    (sb.rt / "switching").write_text(json.dumps({"pid": os.getpid(), "until": time.time() + 600,
                                                  "reason": "cutover"}))
    for _ in range(6):
        assert "switch in progress" in sb.deadman(PANTHEON_DEADMAN_FAILS="3").stdout
    assert not sb.restarted() and sb.gateway_release() == CURRENT


def test_running_update_job_holds_deadman(sb: Sandbox) -> None:
    sb.set(state="inactive")
    (sb.rt / "update-job.json").write_text(json.dumps({"action": "cutover", "state": "running",
                                                        "pid": os.getpid()}))
    for _ in range(6):
        assert "update job running" in sb.deadman(PANTHEON_DEADMAN_FAILS="3").stdout
    assert not sb.restarted()
    # A download (stage job) never stops the services, so it must not blind the dead-man.
    (sb.rt / "update-job.json").write_text(json.dumps({"action": "stage", "state": "running", "pid": os.getpid()}))
    assert "health check failed" in sb.deadman().stdout


def test_stale_switching_marker_does_not_silence_deadman_forever(sb: Sandbox) -> None:
    (sb.rt / "known-good").write_text(GOOD)
    sb.set(state="failed")
    (sb.rt / "switching").write_text(json.dumps({"pid": 2**22 + 12345, "until": time.time() + 600}))
    sb.set(**{"heal-on-restart": "1"})
    _fail_minutes(sb, 5)
    assert sb.gateway_release() == GOOD


def test_threshold_waits_out_the_longest_legitimate_stop(sb: Sandbox) -> None:
    """Five failures alone are not enough: they must span TimeoutStopSec + 90s."""
    (sb.rt / "known-good").write_text(GOOD)
    sb.set(state="failed")
    for _ in range(8):  # all within a few seconds: window (90 + 90 = 180s) not elapsed
        sb.deadman()
    assert not sb.restarted() and sb.gateway_release() == CURRENT


def test_incompatible_known_good_is_skipped_for_previous(sb: Sandbox) -> None:
    """The incident: known-good cannot resolve claude-max. Roll back to `previous` instead."""
    (sb.rt / "known-good").write_text(BROKEN)
    (sb.rt / "previous").write_text(OLD)
    sb.set(state="failed", **{"heal-on-restart": "1"})
    _fail_minutes(sb, 5)
    assert sb.gateway_release() == OLD
    assert (sb.rt / "active").read_text().strip() == OLD
    assert (sb.rt / "previous").read_text().strip() == CURRENT
    assert not (sb.rt / "switching").exists()


def test_no_compatible_target_refuses_pauses_and_does_not_switch(sb: Sandbox) -> None:
    (sb.rt / "known-good").write_text(BROKEN)
    (sb.rt / "previous").write_text(BROKEN)
    sb.set(state="failed")
    _fail_minutes(sb, 5)
    assert sb.gateway_release() == CURRENT
    assert not sb.restarted()
    assert (sb.rt / "deadman-paused").exists()


def test_health_means_turn_ready_not_just_process_up(sb: Sandbox) -> None:
    """/health green on a release that cannot resolve the configured provider is still unhealthy."""
    for unit in ("hermes-gateway", "hermes-dashboard"):
        drop = sb.sysd / f"{unit}.service.d" / "90-hermes-fork-runtime.conf"
        drop.write_text(drop.read_text().replace(CURRENT, BROKEN))
    sb.set(state="active", health="up")
    status = sb.switch("status")
    assert "FAILING (turn-ready" in status.stdout and "claude-max" in status.stdout


def test_manual_switch_refuses_incompatible_release(sb: Sandbox) -> None:
    out = sb.switch(BROKEN)
    assert out.returncode == 3 and "cannot run the current config" in out.stderr
    assert sb.gateway_release() == CURRENT and not sb.restarted()


def test_switch_rebaselines_updater_journal(sb: Sandbox) -> None:
    """A switch keeps the updater's service journal in step so the next update does not stop then refuse."""
    journal = sb.sysd / ".hermes-fork-runtime" / "services.json"
    journal.parent.mkdir(parents=True)
    drops = [sb.sysd / f"{u}.service.d" / "90-hermes-fork-runtime.conf" for u in ("hermes-gateway", "hermes-dashboard")]
    journal.write_text(json.dumps({"root": str(sb.rt), "build": CURRENT, "after": [p.read_text() for p in drops],
                                   "after_argv": [[f"{sb.rt}/releases/{CURRENT}/venv/bin/python"]] * 2}))
    # The fake release interpreter is a canned echo; give rebaseline a real python.
    real = sb.rt / "releases" / GOOD / "venv" / "bin" / "python"
    preflight_ok = real.read_text()
    real.write_text('#!/usr/bin/env bash\nif [ "$1" = -I ] && [ "$2" = - ]; then exec python3 "$@"; fi\n'
                    + preflight_ok.split("\n", 1)[1])
    sb.set(**{"heal-on-restart": "1"})
    assert sb.switch(GOOD).returncode == 0
    record = json.loads(journal.read_text())
    assert record["after"] == record["before"] == [p.read_text() for p in drops]
    assert record["build"] == GOOD and record["external_switch"] is True
    assert all(f"releases/{GOOD}/" in argv[0] for argv in record["after_argv"])


def _status(sb: Sandbox) -> dict:
    out = subprocess.run(["python3", "-I", str(REPO / "hermes_cli" / "backend_update_status.py"), "--root", str(sb.rt), "show"],
                         env=sb.env(), capture_output=True, text=True, timeout=30, check=True)
    return json.loads(out.stdout)


def _install(sb: Sandbox) -> Path:
    """The scripts and the status module side by side, as they are in ~/.local/bin."""
    home = sb.tmp / "installed"
    home.mkdir()
    for name in ("pantheon-switch", "pantheon-switch-when-idle", "release_preflight.py"):
        (home / name).write_bytes((SCRIPTS / name).read_bytes())
        (home / name).chmod(0o755)
    (home / "backend_update_status.py").write_bytes((REPO / "hermes_cli" / "backend_update_status.py").read_bytes())
    return home


@pytest.mark.parametrize(("args", "heals", "state", "code"), [
    ([GOOD], True, "succeeded", None),
    ([BROKEN], False, "failed", "incompatible"),
    ([GOOD], False, "failed", "restore_failed"),
])
def test_switch_reports_its_outcome(sb: Sandbox, args: list[str], heals: bool, state: str, code: str | None) -> None:
    if heals:
        sb.set(**{"heal-on-restart": "1"})
    subprocess.run(["bash", str(_install(sb) / "pantheon-switch"), *args], env=sb.env(),
                   capture_output=True, timeout=60, check=False)
    body = _status(sb)
    assert body["state"] == state and body["target"] == args[0] and body["previous"] == CURRENT
    assert (body["error"] or {}).get("code") == code


@pytest.mark.parametrize("answer", ["no", "yes", ""])  # "": a release that predates the check
def test_a_busy_system_is_updated_between_two_steps(sb: Sandbox, answer: str) -> None:
    db = sqlite3.connect(sb.tmp / "home" / "state.db")
    db.execute("CREATE TABLE session_turn_leases (conversation_id TEXT, expires_at REAL)")
    db.execute("INSERT INTO session_turn_leases VALUES ('a', ?)", (time.time() + 600,))
    db.commit()
    db.close()
    sb.set(**{"heal-on-restart": "1"})
    asked = sb.tmp / "asked"
    _exe(sb.rt / "releases" / GOOD / "venv" / "bin" / "python", f"""
case "$*" in
  *between-steps*) echo "{answer}" ;;
  *force_update_record*) echo "$*" >> {asked} ;;
  *) echo '{{"ok": true}}' ;;
esac
""")
    home = _install(sb)
    out = subprocess.run(["bash", str(home / "pantheon-switch-when-idle"), GOOD], capture_output=True, text=True,
                         env=sb.env(PANTHEON_SWITCH=str(home / "pantheon-switch"), PANTHEON_IDLE_CAP_S="4",
                                    PANTHEON_IDLE_POLL_S="1", PANTHEON_IDLE_PATIENCE_S="1"), timeout=60, check=False)
    if answer == "yes":
        assert out.returncode == 0 and sb.gateway_release() == GOOD and "pause switch-" in asked.read_text()
    else:
        assert out.returncode == 4 and not sb.restarted() and not asked.exists()


@pytest.mark.parametrize("busy", [False, True])
def test_switch_when_idle_waits_for_live_turns(sb: Sandbox, busy: bool) -> None:
    db = sqlite3.connect(sb.tmp / "home" / "state.db")
    db.execute("CREATE TABLE session_turn_leases (conversation_id TEXT, expires_at REAL)")
    if busy:
        db.execute("INSERT INTO session_turn_leases VALUES ('a', ?)", (time.time() + 600,))
    db.commit()
    db.close()
    sb.set(**{"heal-on-restart": "1"})
    home = _install(sb)
    out = subprocess.run(["bash", str(home / "pantheon-switch-when-idle"), GOOD], capture_output=True, text=True,
                         env=sb.env(PANTHEON_SWITCH=str(home / "pantheon-switch"), PANTHEON_IDLE_CAP_S="1" if busy else "30",
                                    PANTHEON_IDLE_POLL_S="1"), timeout=60, check=False)
    body = _status(sb)
    if busy:
        assert out.returncode == 4 and "1 chat still running" in out.stdout
        assert body["error"]["code"] == "busy_timeout" and not sb.restarted()
    else:
        assert out.returncode == 0 and body["state"] == "succeeded" and sb.gateway_release() == GOOD
