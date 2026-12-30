"""The backend's release channel: Settings' saved choice picks the feed it reads."""
import json
import subprocess

import httpx
import pytest

from hermes_cli import fork_runtime_release as fork


@pytest.fixture
def anyio_backend():
    return "asyncio"


@pytest.fixture
async def runtime_client(anyio_backend, monkeypatch):
    from types import SimpleNamespace
    from fastapi import FastAPI
    from hermes_cli.web_routers import actions

    async def inline(call, *args, **kwargs):
        return call(*args, **kwargs)

    # Run the route's already-stubbed host work in-process with the ASGI transport.
    monkeypatch.setattr(actions, "asyncio", SimpleNamespace(to_thread=inline))
    app = FastAPI()
    app.include_router(actions.router)
    async with httpx.AsyncClient(transport=httpx.ASGITransport(app=app), base_url="http://test") as client:
        yield client


@pytest.mark.parametrize("origin", [
    "git@github.com:strnadchristopher/Pantheon.git",
    "https://github.com/strnadchristopher/pantheon/",
    "ssh://git@github.com/strnadchristopher/Pantheon.git",
])
def test_pantheon_never_enters_legacy_fork_sync(origin):
    from hermes_cli.update_cmd_git import _is_fork

    assert not _is_fork(origin)
    assert _is_fork("https://github.com/example/Pantheon.git")


def _save(home, settings):
    (home / "desktop").mkdir(parents=True, exist_ok=True)
    (home / "desktop" / "ui-settings.json").write_text(
        json.dumps({"settings": settings, "revision": 1}), encoding="utf-8-sig",
    )


def test_channel_follows_saved_choice_then_env(tmp_path, monkeypatch):
    monkeypatch.setenv("HERMES_HOME", str(tmp_path))
    monkeypatch.delenv("HERMES_FORK_CHANNEL", raising=False)
    assert fork.channel() == "stable"
    _save(tmp_path, {"backendUpdateChannel": "beta"})
    assert fork.channel() == "beta"
    _save(tmp_path, {"backendUpdateChannel": "nightly-from-the-future"})
    assert fork.channel() == "stable"
    (tmp_path / "desktop" / "ui-settings.json").write_text("[not an object")
    assert fork.channel() == "stable"
    monkeypatch.setenv("HERMES_FORK_CHANNEL", "beta")
    assert fork.channel() == "beta"


def test_advertised_release_reads_the_chosen_feed_and_refetches_on_switch(tmp_path, monkeypatch):
    monkeypatch.setenv("HERMES_HOME", str(tmp_path))
    monkeypatch.delenv("HERMES_FORK_CHANNEL", raising=False)
    monkeypatch.setattr(fork, "_feed_cache", None)
    asked = []
    releases = {
        "stable": fork.Release("20261211.0715-08997eec179b", "08997eec179b" + "0" * 28),
        "beta": fork.Release.beta("a" * 40),
    }
    monkeypatch.setattr(fork, "latest", lambda name=None: asked.append(name) or releases[name])
    assert fork._advertised_release() == releases["stable"]
    assert fork._advertised_release() == releases["stable"]
    _save(tmp_path, {"backendUpdateChannel": "beta"})
    assert fork._advertised_release() == releases["beta"]
    assert asked == ["stable", "beta"]


def test_beta_is_read_from_the_git_branch_not_the_rate_limited_api(tmp_path, monkeypatch):
    repo = tmp_path / "repo"

    def git(*args):
        return subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@example.com", *args], cwd=repo,
                              check=True, capture_output=True, text=True).stdout.strip()

    repo.mkdir()
    git("init", "--quiet", "--initial-branch=main")
    git("commit", "--quiet", "--allow-empty", "-m", "one")
    assert "api.github.com" not in fork.FEEDS["beta"]
    monkeypatch.setattr(fork, "_git", lambda: ["git"])
    monkeypatch.setitem(fork.FEEDS, "beta", str(repo))
    monkeypatch.setattr(fork.httpx, "Client", lambda **_: pytest.fail("beta must not use the HTTP API"))
    with pytest.raises(ValueError, match="Could not read the Pantheon beta branch"):
        fork.latest("beta")
    git("branch", "beta")
    git("commit", "--quiet", "--allow-empty", "-m", "two")  # main moves on; beta does not
    assert fork.latest("beta") == fork.Release.beta(git("rev-parse", "beta"))


@pytest.mark.parametrize("name", ["stable", "beta"])
@pytest.mark.anyio
async def test_native_runtime_check_uses_the_requested_feed_and_running_identity(tmp_path, monkeypatch,
                                                                                runtime_client, name):
    action = "/api/hermes/fork-runtime/update"
    invalid = await runtime_client.post(action, json={"channel": "nightly", "build": "invalid"})
    assert invalid.status_code == 422
    from hermes_cli import fork_runtime_update as update, version_info

    client = runtime_client
    root = tmp_path / "releases-store"
    monkeypatch.setenv("HERMES_HOME", str(tmp_path / "profile"))
    monkeypatch.setenv("HERMES_FORK_CHANNEL", "beta" if name == "stable" else "stable")
    monkeypatch.setattr(fork, "release_root", lambda: root)
    running = {"sha": "a" * 40, "version": "0.22.0"}
    monkeypatch.setattr(version_info, "get_code_identity", lambda: running)
    spawned = []
    monkeypatch.setattr(update, "_spawn", lambda *args: spawned.append(args))
    active = [object()]
    monkeypatch.setattr(update, "_active_work", lambda: active)
    monkeypatch.setattr(update, "cutover_problem", lambda: None)
    commit = "b" * 40
    build = "20261211.0715-" + commit[:12] if name == "stable" else commit
    payload = {"buildId": build, "commit": commit}
    requests = []

    def feed(request):
        requests.append(str(request.url))
        return httpx.Response(200, json=payload)

    http_client = httpx.Client
    monkeypatch.setattr(fork.httpx, "Client", lambda **kwargs: http_client(
        transport=httpx.MockTransport(feed), **kwargs,
    ))
    monkeypatch.setattr(fork, "_beta_commit", lambda: requests.append(fork.FEEDS["beta"]) or commit)
    route = "/api/hermes/fork-runtime/check"
    offered = await client.get(route, params={"channel": name})
    assert offered.status_code == 200
    assert offered.json()["update_command"] == f"pantheon fork-runtime --channel {name} apply {build}"
    assert offered.json()["job"]["state"] == "running"
    assert offered.json()["job"]["action"] == "stage"
    assert [args[:4] for args in spawned] == [(root, "stage", name, build)]
    assert not (root / "selection.json").exists()
    await client.get(route, params={"channel": name})
    assert len(spawned) == 1

    def build_runtime(store, candidate, **_):
        assert candidate.build == build
        directory = store / "releases" / build
        directory.mkdir(parents=True)
        fork._atomic_json(directory / "verified.json", {"build": build, "commit": commit, "version": "0.23.0"})

    monkeypatch.setattr(fork, "stage", build_runtime)
    monkeypatch.setattr(fork, "_verified", lambda *_: (None, {"build": build}))
    request_body = {"channel": name, "build": build}
    assert (await client.post(action, json=request_body)).json()["ok"] is False
    assert update.run_job(*spawned[0]) == 0
    pending = (await client.get(route, params={"channel": name})).json()
    assert pending["current"] == build
    assert pending["selected_commit"] == commit
    assert pending["running_commit"] == running["sha"]
    assert pending["running_version"] == "0.22.0"
    assert pending["handoff_required"] is True
    assert pending["update_command"] is None
    assert pending["job"]["state"] == "done"

    assert (await client.post(action, json=request_body)).json() == {
        "ok": False, "waiting": True, "message": "Waiting for active work to finish", "active": ["Running work"],
    }
    assert len(spawned) == 1
    active.clear()
    assert not (await client.post(action, json={**request_body, "build": "wrong"})).json()["ok"]
    for _ in range(2):
        assert (await client.post(action, json=request_body)).json() == {"ok": True, "build": build}
    assert [args[:4] for args in spawned] == [(root, "stage", name, build), (root, "cutover", name, build)]
    in_progress = (await client.get(route, params={"channel": name})).json()
    assert in_progress["job"]["state"] == "running"
    assert in_progress["running_commit"] == "a" * 40

    def cutover(store, target):
        assert (store, target) == (root, build)
        running.update(sha=commit, version="0.23.0")

    monkeypatch.setattr(update, "_cutover", cutover)
    assert update.run_job(*spawned[1]) == 0

    applied = (await client.get(route, params={"channel": name})).json()
    assert applied["running_commit"] == commit
    assert applied["handoff_required"] is False
    assert applied["available"] is None
    assert applied["job"]["state"] == "done"
    assert not (await client.post(action, json=request_body)).json()["ok"]
    # Five checks, plus a fresh resolve for each cutover request that got past its checks.
    assert requests == [fork.FEEDS[name]] * 7


@pytest.mark.anyio
async def test_failed_stage_retries_in_the_background_after_a_delay(tmp_path, monkeypatch, runtime_client):
    from hermes_cli import fork_runtime_update as update, version_info

    client = runtime_client
    root = tmp_path / "runtime"
    candidate = fork.Release.beta("b" * 40)
    monkeypatch.setattr(fork, "release_root", lambda: root)
    monkeypatch.setattr(fork, "latest", lambda _: candidate)
    monkeypatch.setattr(version_info, "get_code_identity", lambda: {"sha": "a" * 40})
    spawned = []
    monkeypatch.setattr(update, "cutover_problem", lambda: None)
    monkeypatch.setattr(update, "_spawn", lambda *args: spawned.append(args))

    def fail(*args, **_):
        raise ValueError("Build failed")

    monkeypatch.setattr(fork, "stage", fail)
    route = "/api/hermes/fork-runtime/check"
    await client.get(route, params={"channel": "beta"})
    assert update.run_job(*spawned[0]) == 1
    failed = (await client.get(route, params={"channel": "beta"})).json()["job"]
    assert failed["state"] == "failed" and failed["error"] == "Build failed"
    assert len(spawned) == 1
    action = "/api/hermes/fork-runtime/update"
    body = {"channel": "beta", "build": candidate.build}
    assert (await client.post(action, json=body)).json()["ok"] is False
    monkeypatch.setattr(update, "STAGE_RETRY_DELAY", 0)
    await client.get(route, params={"channel": "beta"})
    assert [job[1] for job in spawned] == ["stage", "stage"]
    assert update.run_job(*spawned[0]) == 1
    assert (await client.get(route, params={"channel": "beta"})).json()["job"]["state"] == "running"
