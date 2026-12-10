"""Tests for desktop.ui_settings.get and desktop.ui_settings.set gateway RPCs."""

from __future__ import annotations

import os
from pathlib import Path

from tui_gateway import server


def _bind_home(monkeypatch, home: Path, *, extra_profiles: dict[str, Path] | None = None) -> None:
    home.mkdir(parents=True, exist_ok=True)
    monkeypatch.setenv("HERMES_HOME", str(home))
    monkeypatch.setattr(server, "_hermes_home", home)
    if extra_profiles is not None:
        monkeypatch.setattr(
            server,
            "_profile_home",
            lambda name: extra_profiles.get((name or "").strip()),
        )


def _call(method: str, **params) -> dict:
    return server.dispatch({"id": 1, "method": method, "params": params})


def test_get_on_empty_home_returns_empty_revision_zero(tmp_path, monkeypatch):
    _bind_home(monkeypatch, tmp_path / "home")
    resp = _call("desktop.ui_settings.get")
    assert resp["result"] == {"settings": {}, "revision": 0}, resp


def test_set_then_get_round_trips_and_increments_revision(tmp_path, monkeypatch):
    _bind_home(monkeypatch, tmp_path / "home")
    saved = _call("desktop.ui_settings.set", settings={"statusItems": ["quota"]})
    assert saved["result"] == {"settings": {"statusItems": ["quota"]}, "revision": 1}, saved
    loaded = _call("desktop.ui_settings.get")
    assert loaded["result"] == {"settings": {"statusItems": ["quota"]}, "revision": 1}, loaded


def test_set_with_stale_base_revision_returns_stored_doc_unchanged(tmp_path, monkeypatch):
    _bind_home(monkeypatch, tmp_path / "home")
    first = _call("desktop.ui_settings.set", settings={"statusItems": ["quota"]})
    assert first["result"]["revision"] == 1, first

    stale = _call(
        "desktop.ui_settings.set",
        settings={"statusItems": ["workspace"]},
        base_revision=0,
    )
    assert stale["result"] == {"settings": {"statusItems": ["quota"]}, "revision": 1}, stale
    loaded = _call("desktop.ui_settings.get")
    assert loaded["result"] == {"settings": {"statusItems": ["quota"]}, "revision": 1}, loaded


def test_set_rejects_oversized_payload_with_4002(tmp_path, monkeypatch):
    _bind_home(monkeypatch, tmp_path / "home")
    oversized = _call("desktop.ui_settings.set", settings={"blob": "x" * (70 * 1024)})
    assert oversized["error"]["code"] == 4002, oversized


def test_desktop_ui_settings_are_isolated_per_profile(tmp_path, monkeypatch):
    launch = tmp_path / "launch"
    secondary = tmp_path / "profiles" / "secondary"
    secondary.mkdir(parents=True)
    _bind_home(monkeypatch, launch, extra_profiles={"secondary": secondary})
    before_env = os.environ.get("HERMES_HOME")

    saved = _call(
        "desktop.ui_settings.set",
        profile="secondary",
        settings={"statusItems": ["plugins"]},
    )
    assert saved["result"] == {"settings": {"statusItems": ["plugins"]}, "revision": 1}, saved
    assert _call("desktop.ui_settings.get", profile="secondary")["result"] == {
        "settings": {"statusItems": ["plugins"]},
        "revision": 1,
    }
    assert _call("desktop.ui_settings.get")["result"] == {"settings": {}, "revision": 0}
    assert (secondary / "desktop" / "ui-settings.json").is_file()
    assert not (launch / "desktop" / "ui-settings.json").exists()
    assert os.environ.get("HERMES_HOME") == before_env
