"""The update status contract (docs/backend-update-status.md): record, payload and server."""
import json
import os
import subprocess
import sys
import threading
import urllib.request

import pytest

from hermes_cli import backend_update_status as status

pytestmark = pytest.mark.skipif(not sys.platform.startswith("linux"), reason="updater runs on Linux")


def test_a_run_moves_forward_and_ends_idle(tmp_path):
    assert status.payload(tmp_path)["state"] == "idle"
    run = status.Run(tmp_path).begin("new", "old")
    seen = []
    for step in status.ORDER:
        run.step(step)
        body = status.payload(tmp_path)
        seen.append((body["state"], body["step_index"], body["progress"]))
    assert seen == [("running", i + 1, i / 5) for i in range(5)]
    run.step("checking")
    assert status.payload(tmp_path)["step"] == "verifying"
    run.finish("succeeded")
    body = status.payload(tmp_path)
    assert (body["state"], body["progress"], body["error"]) == ("succeeded", 1.0, None)
    assert status.payload(tmp_path, body["finished_at"] + status.RESULT_TTL_S + 1)["state"] == "idle"


def test_a_failed_start_is_restored_then_failed(tmp_path):
    run = status.Run(tmp_path).begin("new", "old")
    run.step("starting")
    run.step("restoring", code="unhealthy")
    run.step("starting")  # the restore restarts services too; it stays "restoring"
    body = status.payload(tmp_path)
    assert (body["state"], body["step_index"], body["error"]["code"]) == ("restoring", None, "unhealthy")
    run.finish("failed", "unhealthy")
    assert status.payload(tmp_path)["state"] == "failed"


def test_a_step_past_its_limit_is_stalled_and_can_recover(tmp_path):
    run = status.Run(tmp_path).begin("new")
    run.step("stopping")
    started = status.payload(tmp_path)["step_started_at"]
    body = status.payload(tmp_path, started + status.STEPS["stopping"][1] + 1)
    assert (body["state"], body["error"]["code"]) == ("stalled", "step_timeout")
    run.step("starting")
    assert status.payload(tmp_path)["state"] == "running"


def test_a_dead_updater_is_failed_even_when_its_pid_is_reused(tmp_path):
    worker = subprocess.Popen(["sleep", "60"])
    status.Run(tmp_path, worker.pid).begin("new")
    assert status.payload(tmp_path)["state"] == "running"
    worker.kill()
    worker.wait()
    assert status.payload(tmp_path)["error"]["code"] == "updater_died"
    record = json.loads((tmp_path / status.FILE).read_text())
    (tmp_path / status.FILE).write_text(json.dumps({**record, "pid": os.getpid()}))
    assert status.payload(tmp_path)["state"] == "failed"


def test_the_switch_continues_the_idle_wait_it_was_started_by(tmp_path):
    waiter = subprocess.Popen(["sleep", "60"])
    try:
        status.Run(tmp_path, waiter.pid).begin("new")
        first = status.payload(tmp_path)["run_id"]
        run = status.Run(tmp_path).begin("new")
        run.step("checking")
        assert status.payload(tmp_path)["run_id"] == first
        status.Run(tmp_path, waiter.pid).finish("failed")  # no longer the owner
        assert status.payload(tmp_path)["state"] == "running"
    finally:
        waiter.kill()
        waiter.wait()


@pytest.mark.parametrize("text", ["", "[]", "{}", '{"state": "running", "step": "x"}', '{"state": 4, "step": null}'])
def test_an_unreadable_record_is_idle(tmp_path, text):
    (tmp_path / status.FILE).write_text(text)
    assert status.payload(tmp_path)["state"] == "idle"


def test_reporting_never_breaks_the_update(tmp_path):
    run = status.Run(tmp_path / "missing").begin("new")
    run.step("checking")
    run.finish("succeeded")


def test_the_service_and_the_gateway_route_serve_the_same_payload(tmp_path, monkeypatch):
    from hermes_cli.dashboard_auth.public_paths import PUBLIC_API_PATHS
    from hermes_cli.web_routers.status import get_backend_update

    status.Run(tmp_path).begin("new", "old").step("checking", detail="x")
    server = status._Server(("127.0.0.1", 0), tmp_path)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    try:
        with urllib.request.urlopen(f"http://127.0.0.1:{server.server_port}{status.ROUTE}", timeout=5) as reply:
            assert reply.headers["Cache-Control"] == "no-store"
            served = json.load(reply)
    finally:
        server.shutdown()
        server.server_close()
    monkeypatch.setattr(status, "default_root", lambda: tmp_path)
    routed = json.loads(get_backend_update().body)
    assert served.pop("now") <= routed.pop("now")
    assert served == routed
    assert "pid" not in served
    assert status.ROUTE in PUBLIC_API_PATHS


def test_the_status_is_kept_where_the_updater_keeps_its_releases(tmp_path, monkeypatch):
    from hermes_cli.fork_runtime_release import release_root

    monkeypatch.setenv("XDG_DATA_HOME", str(tmp_path))
    assert status.default_root() == release_root()
