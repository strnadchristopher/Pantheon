"""A Webapp without a usable prebuilt bundle is reported unavailable, with how to supply one.

Pantheon builds no Webapp renderer (it was the removed Electron client's); the gateway serves a
prebuilt bundle (``HERMES_WEBAPP_DIST`` or ``hermes_cli/webapp_dist``). Until that bundle has its
``index.html`` the gateway reports the Webapp unavailable, names ``HERMES_WEBAPP_DIST``, mints no
launch link and answers ``/`` with that instruction rather than the dashboard's build command. The
listener picks a bundle up as soon as it appears, without a restart. A bundle marked out of date is
reported the same way until it is replaced. Every API and WebSocket route keeps working meanwhile.
The live cases run a real gateway listener in a child process (``fixtures/webapp_fallback_peer.py``).
"""
import pytest

from gateway import webapp_listener
from hermes_cli import webapp_launcher as launcher
from tests.gateway.fixtures.webapp_fallback_peer import free_port, run


@pytest.fixture(scope="module")
def unbuilt(tmp_path_factory):
    return run(tmp_path_factory.mktemp("unbuilt"), {"webapp": {"enabled": True, "port": free_port()},
                                                    "built": False})


def test_an_unbuilt_webapp_is_unavailable_and_says_how_to_supply_it(unbuilt):
    assert unbuilt["start_error"] is None, unbuilt.get("start_traceback")
    status = unbuilt["status"]
    assert (status["state"], status["url"]) == ("unavailable", None)
    assert "HERMES_WEBAPP_DIST" in status["reason"] and "index.html" in status["reason"]


def test_an_unbuilt_webapp_mints_no_launch_link(unbuilt):
    assert "HERMES_WEBAPP_DIST" in unbuilt["launch"]["refused"]


def test_an_unbuilt_webapp_page_names_the_webapps_build(unbuilt):
    assert unbuilt["index"]["status"] == 404
    assert "HERMES_WEBAPP_DIST" in unbuilt["index"]["body"]
    assert "npm run build" not in unbuilt["index"]["body"]


def test_the_webapp_is_served_once_built_without_a_restart(unbuilt):
    assert unbuilt["status_once_built"]["state"] == "serving"
    assert unbuilt["index_once_built"] == {"status": 200, "is_webapp": True}


@pytest.fixture(scope="module")
def stale(tmp_path_factory):
    return run(tmp_path_factory.mktemp("stale"), {"webapp": {"enabled": True, "port": free_port()},
                                                  "stale": True})


def test_a_bundle_marked_out_of_date_is_unavailable_and_says_how_to_replace_it(stale):
    """A bundle carrying the stale marker was built for older code. The gateway reports the Webapp
    unavailable rather than serving it as current: no launch link, and ``/`` answers with the
    instruction instead of the old page."""
    assert stale["start_error"] is None, stale.get("start_traceback")
    status = stale["status"]
    assert (status["state"], status["url"]) == ("unavailable", None)
    assert status["reason"].startswith(webapp_listener.NOT_BUILT) and "HERMES_WEBAPP_DIST" in status["reason"]
    assert "HERMES_WEBAPP_DIST" in stale["launch"]["refused"]
    assert stale["index"]["status"] == 503
    assert "HERMES_WEBAPP_DIST" in stale["index"]["body"]
    assert "WEBAPP_BUNDLE" not in stale["index"]["body"]


def test_a_replaced_bundle_is_served_without_a_restart(stale):
    assert stale["status_once_built"]["state"] == "serving"
    assert stale["index_once_built"] == {"status": 200, "is_webapp": True}


def test_the_launcher_reports_an_unbuilt_webapp_without_asking_for_a_restart(monkeypatch, tmp_path, capsys):
    # Supplying it is enough: the running gateway serves the bundle once it exists.
    reason = webapp_listener.bundle_missing_reason(tmp_path / "dist-webapp")
    answer = {"ok": True, "result": {"state": "unavailable", "url": None, "reason": reason}}
    monkeypatch.setattr(launcher, "_control", lambda home, verb, params=None: answer)
    assert launcher._status(tmp_path) == 0
    out = capsys.readouterr().out
    assert reason in out
    assert launcher.RESTART_COMMAND not in out


def test_a_built_webapp_has_no_missing_bundle_reason(tmp_path):
    (tmp_path / "index.html").write_text("<!doctype html>", encoding="utf-8")
    assert webapp_listener.bundle_missing_reason(tmp_path) is None
