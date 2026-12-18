"""Remote Config binds the owning profile before invoking its legacy credential resolver."""
from __future__ import annotations

import threading
from pathlib import Path

import pytest

from agent.secret_scope import set_multiplex_active, set_secret_scope, reset_secret_scope
from plugins.config_backends.remote import credentials

STAGING = "https://portal.staging-nousresearch.com"
OTHER = "https://portal.other-nousresearch.com"


def _profile(home: Path, portal: str) -> Path:
    home.mkdir(parents=True, exist_ok=True)
    (home / ".env").write_text(f"HERMES_PORTAL_BASE_URL={portal}\n", encoding="utf-8")
    return home


@pytest.fixture
def launch_home(tmp_path, monkeypatch):
    home = _profile(tmp_path / "hermes", STAGING)
    monkeypatch.setenv("HERMES_HOME", str(home))
    monkeypatch.setenv("HERMES_SHARED_AUTH_DIR", str(tmp_path / "shared"))
    monkeypatch.delenv("HERMES_PORTAL_BASE_URL", raising=False)
    monkeypatch.delenv("NOUS_PORTAL_BASE_URL", raising=False)
    return home


@pytest.fixture
def resolutions(monkeypatch):
    from agent.secret_scope import get_secret
    from hermes_cli import auth
    from hermes_constants import get_hermes_home

    seen = []

    def resolve():
        home = get_hermes_home()
        portal = get_secret("HERMES_PORTAL_BASE_URL")
        seen.append((home, portal))
        return f"test-bearer-for-{home.name}"

    monkeypatch.setattr(auth, "resolve_nous_access_token", resolve)
    return seen


def _in_fresh_thread(fn):
    """Run ``fn`` on a bare thread, as the poller does: no ContextVar reaches it."""
    out: dict = {}

    def run():
        try:
            out["value"] = fn()
        except BaseException as exc:  # surfaced to the test below
            out["error"] = exc

    t = threading.Thread(target=run, daemon=True)
    t.start()
    t.join(30)
    assert not t.is_alive(), "token resolution hung"
    if "error" in out:
        raise out["error"]
    return out["value"]


def test_poller_thread_resolves_launch_profile_under_its_own_scope(launch_home, resolutions):
    set_multiplex_active(True)

    token = _in_fresh_thread(lambda: credentials.plane_token(launch_home))

    assert resolutions == [(launch_home, STAGING)]
    assert token == "test-bearer-for-hermes"


def test_poller_thread_resolves_secondary_profile_under_its_own_scope(launch_home, resolutions):
    secondary = _profile(launch_home / "profiles" / "work", OTHER)
    set_multiplex_active(True)

    token = _in_fresh_thread(lambda: credentials.plane_token(secondary))

    assert resolutions == [(secondary, OTHER)]
    assert token == "test-bearer-for-work"


def test_another_profiles_bound_scope_does_not_route_this_profiles_token(launch_home, resolutions):
    from agent.secret_scope import current_secret_scope_home

    secondary = _profile(launch_home / "profiles" / "work", OTHER)
    set_multiplex_active(True)

    bound = set_secret_scope({"HERMES_PORTAL_BASE_URL": STAGING}, profile_home=str(launch_home))
    try:
        credentials.plane_token(secondary)
        assert current_secret_scope_home() == str(launch_home)
    finally:
        reset_secret_scope(bound)

    assert resolutions == [(secondary, OTHER)]


def test_scope_is_reset_when_resolution_fails(launch_home, monkeypatch):
    from agent.secret_scope import current_secret_scope
    from hermes_cli import auth

    set_multiplex_active(True)

    def boom(**_kw):
        assert current_secret_scope() is not None  # bound during the resolution
        raise RuntimeError("network down")

    monkeypatch.setattr(auth, "resolve_nous_access_token", boom)

    def call():
        with pytest.raises(credentials.PlaneCredentialError):
            credentials.plane_token(launch_home)
        return current_secret_scope()

    assert _in_fresh_thread(call) is None


def test_home_and_scope_are_restored_when_the_scope_build_fails(launch_home, monkeypatch):
    from agent.secret_scope import current_secret_scope_home
    from hermes_constants import get_hermes_home_override, reset_hermes_home_override, set_hermes_home_override
    from tui_gateway import launch_profile_policy

    secondary = _profile(launch_home / "profiles" / "work", OTHER)
    set_multiplex_active(True)

    def boom(_home):
        raise RuntimeError("unreadable managed .env")

    monkeypatch.setattr(launch_profile_policy, "owner_secret_scope", boom)
    home_token = set_hermes_home_override(str(launch_home))
    scope_token = set_secret_scope({}, profile_home=str(launch_home))
    try:
        with pytest.raises(credentials.PlaneCredentialError):
            credentials.plane_token(secondary)
        assert get_hermes_home_override() == str(launch_home)
        assert current_secret_scope_home() == str(launch_home)
    finally:
        reset_secret_scope(scope_token)
        reset_hermes_home_override(home_token)


def test_launch_profile_keeps_its_env_only_override_frozen_at_activation(tmp_path, monkeypatch, resolutions):
    """A launch Portal override with no .env line (systemd / ``op run``) is the launch profile's
    own: it survives later live-env mutation because the launch scope reads the frozen env."""
    home = _profile(tmp_path / "hermes", STAGING)
    (home / ".env").write_text("", encoding="utf-8")
    monkeypatch.setenv("HERMES_HOME", str(home))
    monkeypatch.setenv("HERMES_SHARED_AUTH_DIR", str(tmp_path / "shared"))
    monkeypatch.setenv("HERMES_PORTAL_BASE_URL", STAGING)
    from tui_gateway.launch_profile_policy import activate_multi_profile_hosting
    activate_multi_profile_hosting()  # freezes the launch env
    monkeypatch.setenv("HERMES_PORTAL_BASE_URL", OTHER)  # poisoned afterwards

    _in_fresh_thread(lambda: credentials.plane_token(home))

    assert resolutions == [(home, STAGING)]


def test_secondary_never_borrows_the_launch_profiles_env_override(launch_home, monkeypatch, resolutions):
    """A secondary with no Portal override of its own routes on its stored (allowlisted) URL, never
    on the launch profile's process-env override."""
    secondary = _profile(launch_home / "profiles" / "work", "https://portal.nousresearch.com")
    (secondary / ".env").write_text("", encoding="utf-8")
    monkeypatch.setenv("HERMES_PORTAL_BASE_URL", STAGING)
    set_multiplex_active(True)

    _in_fresh_thread(lambda: credentials.plane_token(secondary))

    assert resolutions == [(secondary, None)]


def test_single_profile_binds_nothing(launch_home, resolutions, monkeypatch):
    """Not multiplexing: no scope is bound and the process env still routes (unchanged behaviour)."""
    from agent.secret_scope import current_secret_scope
    from hermes_cli import auth

    monkeypatch.setenv("HERMES_PORTAL_BASE_URL", OTHER)
    real = auth.resolve_nous_access_token
    scopes = []

    def spy(**kw):
        scopes.append(current_secret_scope())
        return real(**kw)

    monkeypatch.setattr(auth, "resolve_nous_access_token", spy)
    credentials.plane_token(launch_home)
    assert scopes == [None]
    assert resolutions == [(launch_home, OTHER)]
