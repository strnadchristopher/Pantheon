"""Routines read as plain titles everywhere; slugs stay for the CLI and details."""

import json

import pytest

from cron import jobs, plain_notice, routine_titles, routines

# The 22 routine names on the owner's machine (copied 2026-12-21; never read the live file in tests).
REAL_NAMES = [
    "watch-noah-email", "Plex metadata audit and correction", "Refresh inference caller attribution",
    "OutYet.ai watchdog", "OutYet weekly growth & revenue review", "qbittorrent-windscribe-port-guard",
    "hyper-stash-vault-backup-watch", "Inference switchboard network guard", "Gimme shadow health — script only",
    "X bookmarks → collector", "babadookbooks reels → Gimme", "Noah disk guard", "Office TV question writer",
    "Gimme completion — Love and Cameras in America (2008)", "Gimme pending retries", "X bookmarks daily digest",
    "Gimme completion — Dark (2017)", "gimme-watchdog-investigator", "Hermes release steal-list",
    "revive-1215 — verify Home and continue Pantheon recovery", "PR #18 live board verification",
    "Neon GTA VI: review and install round 4 (GPU)",
]


@pytest.mark.parametrize("name", REAL_NAMES)
def test_every_real_routine_gets_a_plain_title(name):
    title = routine_titles.title_for({"name": name})
    assert title and len(title) <= routine_titles.TITLE_LIMIT
    assert plain_notice.is_plain(title, "Open it."), plain_notice.problems(title, "Open it.")
    assert title[0].isupper() or title.split()[0] in routine_titles.BRANDS.values()
    assert "→" not in title and "script only" not in title.lower()


@pytest.mark.parametrize("name, title", [
    ("qbittorrent-windscribe-port-guard", "Keep the qBittorrent Windscribe port open"),
    ("hyper-stash-vault-backup-watch", "Check the Hyper-Stash vault backup"),
    ("watch-noah-email", "Watch Noah's email"),
    ("gimme-watchdog-investigator", "Investigate the Gimme watchdog"),
    ("X bookmarks → collector", "Collect X bookmarks"),
    ("babadookbooks reels → Gimme", "Send babadookbooks reels to Gimme"),
    ("Gimme shadow health — script only", "Gimme shadow health"),
    ("revive-1215 — verify Home and continue Pantheon recovery", "Verify Home and continue Pantheon recovery"),
    ("noah-disk-guard", "Keep Noah's disk from filling up"),
    ("plex_metadata_sync", "Sync Plex metadata"),
    ("x-bookmarks-digest", "Send the X bookmarks digest"),
    ("Office TV question writer", "Office TV question writer"),
])
def test_known_shapes(name, title):
    assert routine_titles.title_for({"name": name}) == title


def test_a_stored_title_wins_and_is_sentence_cased():
    assert routine_titles.title_for({"name": "port-guard", "title": "keep the port open"}) == "Keep the port open"


@pytest.fixture
def home(tmp_path, monkeypatch):
    home = tmp_path / "profile"
    (home / "scripts").mkdir(parents=True)
    monkeypatch.setenv("HERMES_HOME", str(home))
    return home


def test_new_routines_get_a_title_and_the_view_shows_it_with_the_slug_in_details(home):
    slug = jobs.create_job(prompt="check", name="qbittorrent-windscribe-port-guard", schedule="every 60m",
                           about="Checks every hour that the torrent port is reachable.")
    named = jobs.create_job(prompt="check", name="Morning news", schedule="every 60m", title="Read me the news")
    assert slug["title"] == "Keep the qBittorrent Windscribe port open"
    assert "title" not in jobs.create_job(prompt="x", name="Plain words here", schedule="every 60m")
    rows = {row["id"]: row for row in routines.snapshot(home, jobs.list_jobs(True), [])["routines"]}
    assert rows[slug["id"]]["name"] == "Keep the qBittorrent Windscribe port open"
    assert rows[slug["id"]]["slug"] == "qbittorrent-windscribe-port-guard"
    assert rows[slug["id"]]["about"] == "Checks every hour that the torrent port is reachable."
    assert rows[named["id"]]["name"] == "Read me the news"


def test_the_titles_command_is_a_dry_run_until_apply(home, capsys, tmp_path):
    from types import SimpleNamespace

    from hermes_cli.cron import cron_titles

    ids = {}
    for name in REAL_NAMES:
        job = jobs.create_job(prompt="x", name=name, schedule="every 60m")
        jobs.update_job(job["id"], {"title": None})  # as routines created before titles existed
        ids[name] = job["id"]
    args = SimpleNamespace(apply=False, titles_from=None, ai=False, json=True, all=False)
    assert cron_titles(args) == 0
    rows = json.loads(capsys.readouterr().out.split("\n\nDry run")[0])
    assert len(rows) == len([name for name in REAL_NAMES
                             if routine_titles.title_for({"name": name}) != name])
    assert all(job.get("title") is None for job in jobs.list_jobs(True))
    reviewed = tmp_path / "titles.json"
    reviewed.write_text(json.dumps({
        "qbittorrent-windscribe-port-guard": {"title": "Keep the qBittorrent port open",
                                              "about": "Checks the torrent port every hour."},
        ids["X bookmarks → collector"]: "Collect my X bookmarks"}), encoding="utf-8")
    assert cron_titles(SimpleNamespace(apply=True, titles_from=str(reviewed), ai=False, json=False, all=False)) == 0
    stored = {job["name"]: job for job in jobs.list_jobs(True)}
    assert stored["qbittorrent-windscribe-port-guard"]["title"] == "Keep the qBittorrent port open"
    assert stored["qbittorrent-windscribe-port-guard"]["about"] == "Checks the torrent port every hour."
    assert stored["X bookmarks → collector"]["title"] == "Collect my X bookmarks"
    assert stored["hyper-stash-vault-backup-watch"]["title"] == "Check the Hyper-Stash vault backup"
