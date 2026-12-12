"""The Webapp renderer is served prebuilt only: Pantheon builds none (it was the Electron client's)."""

import pytest

from hermes_cli import webapp


@pytest.fixture
def root(tmp_path, monkeypatch):
    monkeypatch.delenv(webapp.DIST_ENV, raising=False)
    return tmp_path


def test_default_bundle_location_is_inside_the_backend(root):
    assert webapp.webapp_dist_dir(root) == root / "hermes_cli" / "webapp_dist"


def test_missing_bundle_is_an_error_that_names_the_env_var(root):
    with pytest.raises(webapp.WebappBuildError, match=webapp.DIST_ENV):
        webapp.prepare_webapp_renderer(root, explicit=True)


def test_prebuilt_bundle_is_returned_and_never_rebuilt(root, monkeypatch, tmp_path_factory):
    dist = tmp_path_factory.mktemp("dist")
    (dist / "index.html").write_text("<!doctype html>", encoding="utf-8")
    monkeypatch.setenv(webapp.DIST_ENV, str(dist))
    assert webapp.prepare_webapp_renderer(root) == dist
    assert webapp.prepare_webapp_renderer(root, skip_build=True) == dist
    with pytest.raises(webapp.WebappBuildError, match="cannot be rebuilt"):
        webapp.prepare_webapp_renderer(root, force=True)


def test_bundle_marked_out_of_date_is_refused(root):
    dist = webapp.webapp_dist_dir(root)
    dist.mkdir(parents=True)
    (dist / "index.html").write_text("<!doctype html>", encoding="utf-8")
    (dist / webapp.STALE_MARKER).write_text("old\n", encoding="utf-8")
    assert webapp.webapp_bundle_stale(dist)
    with pytest.raises(webapp.WebappBuildError, match="out of date"):
        webapp.prepare_webapp_renderer(root)
