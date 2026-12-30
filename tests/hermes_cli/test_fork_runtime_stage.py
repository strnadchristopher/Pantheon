"""Update backend: check first, download on the click, report real stages, never restart over work."""
import httpx
import pytest

from hermes_cli import fork_runtime_release as fork
from hermes_cli import fork_runtime_update as update


@pytest.fixture
def anyio_backend():
    return "asyncio"


@pytest.fixture
async def client(anyio_backend, monkeypatch):
    from types import SimpleNamespace
    from fastapi import FastAPI
    from hermes_cli.web_routers import actions

    async def inline(call, *args, **kwargs):
        return call(*args, **kwargs)

    monkeypatch.setattr(actions, "asyncio", SimpleNamespace(to_thread=inline))
    app = FastAPI()
    app.include_router(actions.router)
    async with httpx.AsyncClient(transport=httpx.ASGITransport(app=app), base_url="http://test") as c:
        yield c


@pytest.fixture
def backend(tmp_path, monkeypatch):
    """A disposable release root, a movable beta feed, and recorded (never real) worker launches."""
    from hermes_cli import version_info

    root = tmp_path / "runtime"
    feed = {"release": fork.Release.beta("b" * 40), "error": None}

    def latest(_name=None):
        if feed["error"]:
            raise httpx.ConnectError(feed["error"])
        return feed["release"]

    monkeypatch.setattr(fork, "release_root", lambda: root)
    monkeypatch.setattr(fork, "latest", latest)
    running = {"sha": "a" * 40}
    monkeypatch.setattr(version_info, "get_code_identity", lambda: running)
    spawned = []
    monkeypatch.setattr(update, "_spawn", lambda *args: spawned.append(args))
    monkeypatch.setattr(update, "cutover_problem", lambda: None)
    return root, feed, spawned, running


CHECK = "/api/hermes/fork-runtime/check"
STAGE = "/api/hermes/fork-runtime/stage"


@pytest.mark.anyio
async def test_check_only_reports_and_the_click_downloads_once(client, backend, monkeypatch):
    _, feed, spawned, _ = backend
    build = feed["release"].build
    offered = (await client.get(CHECK, params={"channel": "beta", "stage": "false"})).json()
    assert offered["available"] == build and offered["job"] is None
    assert spawned == []
    # A double click (or a reconnect replaying the request) starts one download.
    for _ in range(2):
        assert (await client.post(STAGE, json={"channel": "beta", "build": build})).json() == {
            "ok": True, "build": build}
    assert [args[1] for args in spawned] == ["stage"]
    job = (await client.get(CHECK, params={"channel": "beta", "stage": "false"})).json()["job"]
    assert (job["state"], job["phase"]) == ("running", "downloading")

    seen = []

    def stage(store, candidate, *, on_phase):
        seen.append(update.read_job(store)["phase"])
        on_phase("installing")
        seen.append(update.read_job(store)["phase"])
        directory = store / "releases" / candidate.build
        directory.mkdir(parents=True)
        fork._atomic_json(directory / "verified.json", {"build": candidate.build, "commit": candidate.commit})

    monkeypatch.setattr(fork, "stage", stage)
    monkeypatch.setattr(fork, "_verified", lambda *_: (None, {"build": build}))
    assert update.run_job(*spawned[0]) == 0
    assert seen == ["downloading", "installing"]
    ready = (await client.get(CHECK, params={"channel": "beta", "stage": "false"})).json()
    assert ready["handoff_required"] is True and ready["job"]["state"] == "done"
    # Staged and selected: another click is Restart needed, not another download.
    assert (await client.post(STAGE, json={"channel": "beta", "build": build})).json()["ok"] is True
    assert len(spawned) == 1


@pytest.mark.parametrize("behind, command, failed", [
    (2, "pantheon update", False), (0, None, False), (None, None, True),
])
@pytest.mark.anyio
async def test_a_checkout_without_services_is_never_offered_a_release_it_cannot_start(
        client, backend, monkeypatch, behind, command, failed):
    from hermes_cli import config, source_check

    monkeypatch.setattr(update, "cutover_problem", lambda: "no user services")
    monkeypatch.setattr(config, "detect_install_method", lambda *_: "git")
    monkeypatch.setattr(source_check, "check_for_updates", lambda **_: {"behind": behind})
    for stage in ("false", "true"):
        status = (await client.get(CHECK, params={"channel": "stable", "stage": stage})).json()
        assert (status["available"], status["terminal_command"], status["check_failed"]) == (None, command, failed)
    assert backend[2] == []


@pytest.mark.anyio
async def test_older_desktops_still_download_on_check(client, backend):
    _, _, spawned, _ = backend
    status = (await client.get(CHECK, params={"channel": "beta"})).json()
    assert status["job"]["action"] == "stage" and [a[1] for a in spawned] == ["stage"]


@pytest.mark.anyio
async def test_a_release_published_after_the_check_is_never_the_one_downloaded(client, backend):
    _, feed, spawned, _ = backend
    shown = feed["release"].build
    feed["release"] = fork.Release.beta("c" * 40)
    moved = (await client.post(STAGE, json={"channel": "beta", "build": shown})).json()
    assert moved["ok"] is False and moved["moved"] is True and moved["build"] == "c" * 40
    assert spawned == []


@pytest.mark.anyio
async def test_feed_moving_during_the_download_fails_that_stage_without_selecting_it(client, backend, monkeypatch):
    root, feed, spawned, _ = backend
    build = feed["release"].build
    await client.post(STAGE, json={"channel": "beta", "build": build})

    def stage(store, candidate, *, on_phase):
        on_phase("installing")
        feed["release"] = fork.Release.beta("c" * 40)

    monkeypatch.setattr(fork, "stage", stage)
    assert update.run_job(*spawned[0]) == 1
    job = update.read_job(root)
    assert job["state"] == "failed" and job["phase"] == "installing" and "moved" in job["error"]
    assert fork._read_selection(root)["current"] is None


@pytest.mark.anyio
async def test_up_to_date_and_unreadable_feeds_download_nothing(client, backend):
    _, feed, spawned, running = backend
    build = feed["release"].build
    feed["error"] = "offline"
    failed = (await client.post(STAGE, json={"channel": "beta", "build": build})).json()
    assert failed["ok"] is False and failed["check_failed"] is True and "offline" in failed["message"]
    feed["error"] = None
    running["sha"] = feed["release"].commit
    current = (await client.post(STAGE, json={"channel": "beta", "build": build})).json()
    assert current == {"ok": False, "current": True, "message": "The backend is already up to date."}
    assert spawned == []


@pytest.mark.anyio
async def test_try_again_restages_a_failed_download_at_once(client, backend, monkeypatch):
    root, feed, spawned, _ = backend
    build = feed["release"].build
    await client.post(STAGE, json={"channel": "beta", "build": build})

    def broken(*_args, **_kwargs):
        raise ValueError("Build failed")

    monkeypatch.setattr(fork, "stage", broken)
    assert update.run_job(*spawned[0]) == 1
    job = update.read_job(root)
    assert job["state"] == "failed" and job["phase"] == "downloading"
    # The background retry waits out its delay; the click does not.
    assert (await client.get(CHECK, params={"channel": "beta"})).json()["job"]["state"] == "failed"
    assert len(spawned) == 1
    assert (await client.post(STAGE, json={"channel": "beta", "build": build})).json()["ok"] is True
    assert len(spawned) == 2 and spawned[1][4] != spawned[0][4]


def test_restart_is_refused_while_work_runs_and_names_it(backend, monkeypatch):
    root, feed, spawned, _ = backend
    candidate = feed["release"]
    directory = root / "releases" / candidate.build
    directory.mkdir(parents=True)
    fork._atomic_json(directory / "verified.json", {"build": candidate.build, "commit": candidate.commit})
    fork._atomic_json(root / "selection.json", {"current": candidate.build, "previous": None})
    work = [{"kind": "agent_turn", "title": "Refactor the sidebar"}, {"kind": "cron"}]
    monkeypatch.setattr(update, "_active_work", lambda: work)
    monkeypatch.setattr(update, "cutover_problem", lambda: None)
    reply = update.start_update("beta", candidate.build)
    assert reply == {"ok": False, "waiting": True, "message": update.WAITING,
                     "active": ["Refactor the sidebar (agent turn)", "Running cron"]}
    assert spawned == []


def test_cached_release_still_reports_installing(tmp_path):
    root = tmp_path
    candidate = fork.Release.beta("d" * 40)
    directory = root / "releases" / candidate.build
    directory.mkdir(parents=True)
    fork._atomic_json(directory / "verified.json", {"build": candidate.build, "commit": candidate.commit})
    phases = []
    from unittest import mock

    with mock.patch.object(fork, "_verified", return_value=(None, {"commit": candidate.commit})):
        fork.stage(root, candidate, on_phase=phases.append)
    assert phases == ["installing"]
