"""The one-click cutover must not stop the services when it is going to refuse anyway.

2026-12-15 Noah: the drop-ins had been switched by hand (``pantheon-switch``) since the updater's
journal was written. The cutover stopped gateway + dashboard (five turns in flight), and only then
did ``apply`` compare the journal and raise "Service definitions changed outside this command".
Meanwhile the dead-man counted that stop as a crash and rolled back underneath it.
"""

from __future__ import annotations

import json
import os
from contextlib import contextmanager
from pathlib import Path

import pytest

from hermes_cli import fork_runtime_services as services
from hermes_cli import fork_runtime_update as update


def _drops(cfg: Path) -> list[Path]:
    return [cfg / "systemd" / "user" / f"{name}.d" / services.DROPIN for name in services.UNITS]


@pytest.fixture
def systemd_dir(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> Path:
    cfg = tmp_path / "config"
    monkeypatch.setenv("XDG_CONFIG_HOME", str(cfg))
    root = tmp_path / "runtime"
    root.mkdir()
    for path in _drops(cfg):
        path.parent.mkdir(parents=True)
        path.write_text(f"[Service]\nExecStart={root}/releases/A/venv/bin/python\n")
    journal = cfg / "systemd" / "user" / ".hermes-fork-runtime" / "services.json"
    journal.parent.mkdir(parents=True)
    journal.write_text(json.dumps({"root": str(root), "build": "A", "after": [p.read_text() for p in _drops(cfg)]}))
    return cfg


def test_preflight_apply_accepts_journal_in_step(systemd_dir: Path, tmp_path: Path) -> None:
    assert services.preflight_apply(tmp_path / "runtime") is None


def test_preflight_apply_refuses_hand_switched_dropins_without_stopping(systemd_dir: Path, tmp_path: Path) -> None:
    gateway = _drops(systemd_dir)[0]
    gateway.write_text(gateway.read_text().replace("releases/A/", "releases/B/"))  # pantheon-switch B
    reason = services.preflight_apply(tmp_path / "runtime")
    assert reason and "outside the updater" in reason and "nothing was stopped" in reason


def test_cutover_refuses_before_stopping_and_never_holds_deadman(
    systemd_dir: Path, tmp_path: Path, monkeypatch: pytest.MonkeyPatch,
) -> None:
    root = tmp_path / "runtime"
    gateway = _drops(systemd_dir)[0]
    gateway.write_text(gateway.read_text().replace("releases/A/", "releases/B/"))
    calls: list[tuple[str, ...]] = []

    @contextmanager
    def session(_root, *, interactive=True):
        yield lambda *a: calls.append(("change", *a))

    monkeypatch.setattr(services, "service_session", session)
    monkeypatch.setattr(update.time, "sleep", lambda _s: None)
    monkeypatch.setattr(update, "_wait_for_idle", lambda _root, _report: None)
    monkeypatch.setattr(update.release, "_read_selection", lambda _root: {"current": "B"})
    monkeypatch.setattr(update, "_systemctl", lambda *a: calls.append(("systemctl", *a)))

    with pytest.raises(ValueError, match="outside the updater"):
        update._cutover(root, "B")
    assert calls == []  # not stopped, not applied
    assert not (root / update.SWITCHING).exists()


def test_cutover_holds_deadman_across_stop_and_releases_after(
    systemd_dir: Path, tmp_path: Path, monkeypatch: pytest.MonkeyPatch,
) -> None:
    root = tmp_path / "runtime"
    seen: list[dict] = []

    @contextmanager
    def session(_root, *, interactive=True):
        yield lambda *a: None

    def systemctl(*args):
        marker = root / update.SWITCHING
        assert marker.exists(), f"dead-man not held during systemctl {args}"
        seen.append(json.loads(marker.read_text()))

    monkeypatch.setattr(services, "service_session", session)
    monkeypatch.setattr(update.time, "sleep", lambda _s: None)
    monkeypatch.setattr(update, "_wait_for_idle", lambda _root, _report: None)
    monkeypatch.setattr(update.release, "_read_selection", lambda _root: {"current": "B"})
    monkeypatch.setattr(update, "_systemctl", systemctl)
    monkeypatch.setattr(update, "_verifies", lambda *_a, **_k: True)

    update._cutover(root, "B")
    assert seen and all(m["pid"] == os.getpid() and m["until"] > 0 for m in seen)
    assert not (root / update.SWITCHING).exists()


def test_unanswering_live_gateway_is_not_idle(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    """The active-work guard read an empty snapshot from a lagging gateway as "nothing in flight"."""
    from hermes_cli.web_routers import update_wait

    root = tmp_path / ".hermes"
    root.mkdir()
    (root / "gateway_state.json").write_text("{}")
    monkeypatch.setattr(update_wait, "get_hermes_home", lambda: root)
    monkeypatch.setattr(update_wait, "get_default_hermes_root", lambda home=None: root)
    monkeypatch.setattr("gateway.control_socket.query_gateway_control", lambda *a, **k: None)  # timed out
    monkeypatch.setattr("gateway.status.read_runtime_status",
                        lambda _p=None: {"pid": os.getpid(), "active_work": [], "active_agents": 5, "updated_at": "x"})
    monkeypatch.setattr("gateway.status.runtime_status_pid_is_live", lambda _r: True)
    monkeypatch.setattr("gateway.status.runtime_status_is_stale", lambda _r: False)

    work = update_wait.collect_update_active_work()
    assert len(work) == 1 and work[0]["kind"] == "gateway"

    # Idle per its own count: no phantom work.
    monkeypatch.setattr("gateway.status.read_runtime_status",
                        lambda _p=None: {"pid": os.getpid(), "active_work": [], "active_agents": 0, "updated_at": "x"})
    assert update_wait.collect_update_active_work() == []
    # A dead gateway still leaves no ghost work.
    monkeypatch.setattr("gateway.status.runtime_status_pid_is_live", lambda _r: False)
    assert update_wait.collect_update_active_work() == []
