"""Routine API behavior through the authenticated app and fenced cron producer."""

from datetime import UTC, datetime, timedelta

import pytest


@pytest.fixture
def dashboard(tmp_path, monkeypatch, _isolate_hermes_home):
    from starlette.testclient import TestClient

    from hermes_cli import profiles, web_server
    from hermes_constants import get_hermes_home

    home = get_hermes_home()
    monkeypatch.setattr(profiles, "_get_default_hermes_home", lambda: home)
    monkeypatch.setattr(profiles, "_get_profiles_root", lambda: home / "profiles")
    (home / "scripts").mkdir(exist_ok=True, parents=True)
    (home / "config.yaml").write_text("model: test-model\n", encoding="utf-8")
    client = TestClient(web_server.app)
    client.headers[web_server._SESSION_HEADER_NAME] = web_server._SESSION_TOKEN
    return client, home


def _action(client, action, target, value=None, **params):
    return client.post(
        "/api/routines/action",
        params=params,
        json={
            "action": action,
            "id": target,
            "value": value,
        },
    )


def _create_script(client, **overrides):
    response = client.post(
        "/api/cron/jobs",
        json={
            "name": "Service check",
            "schedule": "every 1h",
            "deliver": "local",
            "script": "check.sh",
            "no_agent": True,
            "routine_lifetime": "review",
            "routine_notify": "changes",
            "origin_session_id": "source-session",
            **overrides,
        },
    )
    assert response.status_code == 200, response.text
    return response.json()


def _run_script(home, job_id, body):
    from cron.jobs import get_job
    from cron.scheduler import run_one_job

    (home / "scripts" / "check.sh").write_text(body, encoding="utf-8")
    assert run_one_job(get_job(job_id))


def test_routines_require_dashboard_auth(dashboard):
    from starlette.testclient import TestClient

    client, _home = dashboard
    anonymous = TestClient(client.app)
    assert anonymous.get("/api/routines").status_code == 401
    assert _action(anonymous, "keep", "anything").status_code == 401
    assert client.get("/api/routines").json() == {"routines": [], "items": []}


def test_script_results_roll_up_and_recover(dashboard, monkeypatch):
    from cron import routine_outcomes, scheduler

    client, home = dashboard
    # Exercise the complete in-process worker tail without starting a detached daemon.
    monkeypatch.setattr(scheduler, "_launch_external_cron_worker", lambda job: False)
    (home / "scripts" / "check.sh").touch()
    job_id = _create_script(client)["id"]
    for output in (
        "All clear. No changes detected.",
        "Task completed successfully.",
        "This cron job ran successfully, nothing happened.",
        "[SILENT] No updates",
    ):
        _run_script(home, job_id, f"echo '{output}'\n")
    quiet = client.get("/api/routines").json()
    assert quiet["items"] == []
    assert quiet["routines"][0]["history"] == []
    assert quiet["routines"][0]["mode"] == "script"
    assert quiet["routines"][0]["origin_session_id"] == "source-session"

    _run_script(home, job_id, "echo 'Queue grew to 42 outstanding checks'\n")
    (first,) = client.get("/api/routines").json()["items"]
    assert first["kind"] == "change"
    assert first["session_id"] is None
    assert _action(client, "dismiss", first["id"]).json()["items"] == []
    _run_script(home, job_id, "echo 'Queue grew to 42 outstanding checks'\n")
    assert client.get("/api/routines").json()["items"] == []
    _run_script(home, job_id, "echo 'Queue grew to 72 outstanding checks'\n")
    (second,) = client.get("/api/routines").json()["items"]
    assert second["id"] != first["id"]
    with monkeypatch.context() as clock:
        future = (datetime.now(UTC) + timedelta(days=15)).isoformat()
        clock.setattr(routine_outcomes, "utc_now", lambda: future)
        expired = client.get("/api/routines").json()
        assert expired["items"] == []
        assert expired["routines"][0]["history"][0]["summary"] == second["summary"]
    assert _action(client, "notify", job_id, "failures").json()["items"] == []

    _run_script(home, job_id, "echo 'Service unreachable' >&2\nexit 2\n")
    failed = client.get("/api/routines").json()
    (incident,) = failed["items"]
    assert incident["kind"] == "failure"
    assert failed["routines"][0]["state"] == "error"
    assert _action(client, "dismiss", incident["id"]).status_code == 200
    _run_script(home, job_id, "echo 'Still unreachable' >&2\nexit 3\n")
    assert client.get("/api/routines").json()["items"] == []
    _run_script(home, job_id, "echo '[SILENT]'\n")
    recovered = client.get("/api/routines").json()
    assert recovered["items"] == []
    assert recovered["routines"][0]["state"] == "active"
    # Four run outcomes, plus self-repair saying it started looking into the failure.
    history = recovered["routines"][0]["history"]
    assert len(history) == 5
    assert [entry["status"] for entry in history].count("repair_investigating") == 1

    _run_script(home, job_id, "echo 'Service unreachable' >&2\nexit 2\n")
    (new_incident,) = client.get("/api/routines").json()["items"]
    assert new_incident["id"] != incident["id"]


def test_review_actions_are_profile_local_and_preserve_cron_semantics(
    dashboard, monkeypatch
):
    from cron import scheduler
    from cron.jobs import get_job, update_job
    from hermes_constants import reset_hermes_home_override, set_hermes_home_override

    client, home = dashboard
    monkeypatch.setattr(scheduler, "_launch_external_cron_worker", lambda job: False)
    (home / "scripts" / "check.sh").touch()
    job_id = _create_script(client)["id"]
    old = (datetime.now(UTC) - timedelta(days=60)).isoformat()
    update_job(job_id, {"created_at": old})
    overdue = client.get("/api/routines").json()
    (decision,) = overdue["items"]
    assert decision["kind"] == "decision"
    assert overdue["routines"][0]["state"] == "active"
    assert get_job(job_id)["enabled"] is True

    other = home / "profiles" / "another"
    other.mkdir(parents=True)
    token = set_hermes_home_override(other)
    try:
        assert client.get("/api/routines").json() == {"routines": [], "items": []}
        assert _action(client, "pause", job_id).status_code == 404
        assert _action(client, "dismiss", decision["id"]).status_code == 404
    finally:
        reset_hermes_home_override(token)

    renewed = _action(client, "keep", job_id).json()
    assert renewed["items"] == []
    assert renewed["routines"][0]["review_at"] > overdue["routines"][0]["review_at"]
    assert _action(client, "pause", job_id).json()["routines"][0]["state"] == "paused"
    edited = _action(client, "edit", job_id, "every 2h").json()["routines"][0]
    assert edited["state"] == "paused"
    assert edited["schedule"] != renewed["routines"][0]["schedule"]
    assert _action(client, "resume", job_id).json()["routines"][0]["state"] == "active"
    assert _action(client, "care", job_id, "on").json()["routines"][0]["care"]["enabled"]
    assert _action(client, "budget", job_id, "1.5").status_code == 400
    assert _action(client, "edit", job_id, "").status_code == 400

    once = _create_script(client, schedule="in 2h", routine_lifetime="once")["id"]
    assert _action(client, "lifetime", once, "ongoing").status_code == 400
    _run_script(home, once, "echo 'One-time report for approval'\n")
    row = next(
        row
        for row in client.get("/api/routines").json()["routines"]
        if row["id"] == once
    )
    assert row["lifetime"] == "once"
    assert row["state"] == "finished"
    assert row["next_at"] is None


def test_briefings_supersede_and_flag_ignored_results(dashboard, monkeypatch):
    from cron import scheduler

    client, home = dashboard
    monkeypatch.setattr(scheduler, "_launch_external_cron_worker", lambda job: False)
    (home / "scripts" / "check.sh").touch()
    job_id = _create_script(client, routine_lifetime="briefing")["id"]

    for total in (12, 19, 27):
        _run_script(home, job_id, f"echo 'Briefing shows {total} orders to review'\n")
    result = client.get("/api/routines").json()
    assert {row["kind"] for row in result["items"]} == {"briefing", "decision"}
    (briefing,) = [row for row in result["items"] if row["kind"] == "briefing"]
    assert "27 orders" in briefing["summary"]
    assert result["routines"][0]["state"] == "active"
    renewed = _action(client, "keep", job_id).json()
    assert {row["kind"] for row in renewed["items"]} == {"briefing"}
    assert renewed["routines"][0]["review_at"]


def test_webhook_inventory_honors_profile_and_read_only_actions(dashboard):
    from hermes_constants import reset_hermes_home_override, set_hermes_home_override

    client, home = dashboard
    (home / "config.yaml").write_text(
        "platforms:\n"
        "  webhook:\n"
        "    enabled: true\n"
        "    extra:\n"
        "      routes:\n"
        "        build-status:\n"
        "          prompt: 'Private prompt contents'\n"
        "        separate-profile:\n"
        "          profile: another\n",
        encoding="utf-8",
    )
    snapshot = client.get("/api/routines").json()
    (row,) = snapshot["routines"]
    assert row["name"] == "build-status"
    assert row["source"] == "webhook"
    assert row["mode"] == "event"
    assert "Private prompt contents" not in str(snapshot)
    another = home / "profiles" / "another"
    another.mkdir(parents=True)
    token = set_hermes_home_override(another)
    try:
        assert [
            item["name"] for item in client.get("/api/routines").json()["routines"]
        ] == ["separate-profile"]
    finally:
        reset_hermes_home_override(token)
    for action, value in (
        ("pause", None),
        ("resume", None),
        ("keep", None),
        ("lifetime", "review"),
        ("edit", "every 2h"),
        ("budget", "0"),
        ("undo", None),
        ("care", "on"),
    ):
        assert _action(client, action, row["id"], value).status_code == 400
    assert (
        _action(client, "notify", row["id"], "off").json()["routines"][0]["notify"]
        == "off"
    )
