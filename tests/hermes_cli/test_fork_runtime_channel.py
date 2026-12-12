"""The backend's release channel: Settings' saved choice picks the feed it reads."""
import json

from hermes_cli import fork_runtime_release as fork


def _save(home, settings):
    (home / "desktop").mkdir(parents=True, exist_ok=True)
    (home / "desktop" / "ui-settings.json").write_text(json.dumps({"settings": settings, "revision": 1}))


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
        "beta": fork.Release("20261212.0130-aaaaaaaaaaaa", "a" * 40),
    }
    monkeypatch.setattr(fork, "latest", lambda name=None: asked.append(name) or releases[name])
    assert fork._advertised_release() == releases["stable"]
    assert fork._advertised_release() == releases["stable"]
    _save(tmp_path, {"backendUpdateChannel": "beta"})
    assert fork._advertised_release() == releases["beta"]
    assert asked == ["stable", "beta"]
    assert fork.FEEDS["beta"].endswith("/releases/download/channel-beta/latest.json")
