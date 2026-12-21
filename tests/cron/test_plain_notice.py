"""Notices a routine shows the person: plain words, no slugs, exit codes or raw output."""

import pytest

from cron import plain_notice


@pytest.mark.parametrize("subject, body", [
    ("Time for a new qBittorrent port", "Get one from Windscribe."),
    ("Log in to X again", "The bookmarks export needs a fresh sign-in."),
    ("Check the Hyper-Stash backup", "The last copy is two days old. Open Shiva to see why."),
])
def test_plain_copy_passes(subject, body):
    assert plain_notice.problems(subject, body) == []


@pytest.mark.parametrize("subject, body, why", [
    ("qbittorrent-windscribe-port-guard", "Get one from Windscribe.", "slug-like"),
    ("Bookmarks need you", "bookmark-pipeline: source_incomplete", "slug-like"),
    ("Backup check", "Script exited with code 1", "exit code"),
    ("Backup check", "It stopped with exit 2.", "exit code"),
    ("Backup check", 'Traceback (most recent call last):\n  File "x.py", line 3', "traceback"),
    ("Backup check", "ValueError: bad input", "traceback"),
    ("Routine failed", "Open it.", "'failed'"),
    ("Port guard is busted", "Look at it.", "'busted'"),
    ("Backup check", "An error happened.", "'error'"),
    ("Job 0123456789abcdef needs you", "Open it.", "slug-like"),
    ("", "Open it.", "subject is empty"),
])
def test_noise_is_caught(subject, body, why):
    found = plain_notice.problems(subject, body)
    assert any(why in problem for problem in found), found


def test_ensure_swaps_noise_for_a_plain_fallback_that_itself_passes():
    subject, body, plain = plain_notice.ensure("Cron 'x' failed", "Script exited with code 1", title="Back up photos")
    assert not plain and subject == "“Back up photos” needs a hand"
    assert plain_notice.is_plain(subject, body)
    subject, body, _ = plain_notice.ensure("x", "Script exited with code 1", title="hyper-stash-vault-backup-watch")
    assert subject == "A routine needs a hand" and plain_notice.is_plain(subject, body)
