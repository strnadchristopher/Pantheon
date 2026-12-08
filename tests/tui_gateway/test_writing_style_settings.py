"""Standalone settings and profile selection use the canonical style preference."""

from tests.tui_gateway.test_config_profile_scope import _bind_homes, _get, _homes, _read_yaml, _set


def test_style_preference_round_trips_under_the_selected_profile(tmp_path, monkeypatch):
    launch, selected = _homes(tmp_path)
    _bind_homes(monkeypatch, launch, selected)
    baseline = _read_yaml(launch)
    key = "agent.talk_like_me"
    default = _get({"key": key})
    assert default.get("result") == {"value": True, "prompt": ""}, default
    assert _get({"key": key, "profile": "code"})["result"] == {"value": True, "prompt": ""}

    saved = _set({"key": key, "value": False, "profile": "code"})
    assert saved.get("result") == {"key": key, "value": False, "prompt": ""}, saved
    assert _get({"key": key, "profile": "code"})["result"] == {"value": False, "prompt": ""}
    assert _get({"key": key})["result"] == {"value": True, "prompt": ""}
    assert _read_yaml(launch) == baseline
    assert _read_yaml(selected)["agent"]["talk_like_me"] is False
