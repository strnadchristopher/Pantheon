"""The dashboard recommends models from the requested profile's provider inventory."""

import pytest

pytest.importorskip("fastapi")
from fastapi.testclient import TestClient


@pytest.fixture()
def client(_isolate_hermes_home, monkeypatch):
    from hermes_cli import inventory, profiles
    from hermes_constants import get_hermes_home

    named_home = profiles.get_profile_dir("work")
    named_home.mkdir(parents=True)
    (named_home / "config.yaml").write_text("model: {}\n", encoding="utf-8")

    def provider_inventory(_context):
        model = "vendor/work-model" if get_hermes_home() == named_home else "vendor/default-model"
        return {"providers": [{"slug": "nous", "models": [model]}]}

    monkeypatch.setattr(inventory, "build_models_payload", provider_inventory)

    from hermes_cli.web_server import app, _SESSION_HEADER_NAME, _SESSION_TOKEN

    dashboard = TestClient(app, raise_server_exceptions=False)
    dashboard.headers[_SESSION_HEADER_NAME] = _SESSION_TOKEN
    return dashboard


def test_nous_recommendation_reads_the_requested_profile(client):
    route = "/api/model/recommended-default"
    launch = client.get(route, params={"provider": "nous"})
    named = client.get(route, params={"provider": "nous", "profile": "work"})
    unknown = client.get(route, params={"provider": "nous", "profile": "no-such-profile"})

    assert launch.status_code == named.status_code == 200
    assert launch.json() == {"provider": "nous", "model": "vendor/default-model"}
    assert named.json() == {"provider": "nous", "model": "vendor/work-model"}
    assert unknown.status_code == 404, unknown.text
    assert "no-such-profile" in unknown.json()["detail"]
