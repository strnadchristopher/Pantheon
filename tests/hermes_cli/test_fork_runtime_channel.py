"""The backend's release channel: Settings' saved choice picks the feed it reads."""
import json

import httpx
import pytest

from hermes_cli import fork_runtime_release as fork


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
    assert fork.FEEDS["beta"].endswith("/Pantheon/git/ref/heads/beta")


@pytest.mark.parametrize("name", ["stable", "beta"])
def test_native_runtime_check_uses_the_requested_feed_and_running_identity(tmp_path, monkeypatch, name):
    from fastapi import FastAPI
    from fastapi.testclient import TestClient
    from hermes_cli import version_info
    from hermes_cli.web_routers.actions import router

    app = FastAPI()
    app.include_router(router)
    client = TestClient(app)
    root = tmp_path / "releases-store"
    monkeypatch.setenv("HERMES_HOME", str(tmp_path / "profile"))
    monkeypatch.setenv("HERMES_FORK_CHANNEL", "beta" if name == "stable" else "stable")
    monkeypatch.setattr(fork, "release_root", lambda: root)
    running = {"sha": "a" * 40, "version": "0.22.0"}
    monkeypatch.setattr(version_info, "get_code_identity", lambda: running)
    commit = "b" * 40
    build = "20261211.0715-" + commit[:12] if name == "stable" else commit
    payload = {"buildId": build, "commit": commit} if name == "stable" else {
        "ref": fork.BETA_REF, "object": {"type": "commit", "sha": commit},
    }
    requests = []

    def feed(request):
        requests.append(str(request.url))
        return httpx.Response(200, json=payload)

    http_client = httpx.Client
    monkeypatch.setattr(fork.httpx, "Client", lambda **kwargs: http_client(
        transport=httpx.MockTransport(feed), **kwargs,
    ))
    route = "/api/hermes/fork-runtime/check"
    offered = client.get(route, params={"channel": name})
    assert offered.status_code == 200
    assert offered.json()["update_command"] == f"hermes fork-runtime --channel {name} apply {build}"

    directory = root / "releases" / build
    directory.mkdir(parents=True)
    fork._atomic_json(directory / "verified.json", {"build": build, "commit": commit, "version": "0.23.0"})
    fork._atomic_json(root / "selection.json", {"current": build, "previous": None})
    pending = client.get(route, params={"channel": name}).json()
    assert pending["current"] == build
    assert pending["selected_commit"] == commit
    assert pending["running_commit"] == running["sha"]
    assert pending["running_version"] == "0.22.0"
    assert pending["handoff_required"] is True
    assert pending["update_command"] is None

    running.update(sha=commit, version="0.23.0")
    applied = client.get(route, params={"channel": name}).json()
    assert applied["running_commit"] == commit
    assert applied["handoff_required"] is False
    assert applied["available"] is None
    assert requests == [fork.FEEDS[name]] * 3
