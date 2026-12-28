"""``load_catalog`` memo: the desktop polls ``plugins.manage list``, whose ``catalog_rows_maps`` used to
re-read and re-validate every catalog YAML per call. Unchanged files must not be parsed again; any
change to the entry files (edit, touch, add, remove) must be seen on the next call."""

from __future__ import annotations

import os
import sys

import pytest

import hermes_yaml as yaml

from hermes_cli import plugin_catalog as pc
from hermes_cli import plugins_cmd_catalog as pcc

SHA = "38fe0fb53eff98d477f807432e965429e665ca33"


def _entry(name, **over):
    return {"name": name, "repo": "https://github.com/owner/repo", "sha": SHA, "description": "d",
            "maintainer": "owner", "tier": "community", **over}


@pytest.fixture
def catalog(tmp_path, monkeypatch):
    root = tmp_path / "plugin-catalog"
    root.mkdir()
    for name in ("alpha", "beta"):
        (root / f"{name}.yaml").write_text(yaml.safe_dump(_entry(name)))
    monkeypatch.setattr(pc, "get_catalog_dir", lambda: root)
    monkeypatch.setattr(pc, "LIVE_CATALOG_URL", None)
    return root


@pytest.fixture
def parses(monkeypatch):
    calls = {"yaml": 0, "entry": 0}
    read_yaml, from_mapping = pc._read_yaml, pc.entry_from_mapping

    def counted_yaml(path):
        calls["yaml"] += 1
        return read_yaml(path)

    def counted_entry(data, label):
        calls["entry"] += 1
        return from_mapping(data, label)
    monkeypatch.setattr(pc, "_read_yaml", counted_yaml)
    monkeypatch.setattr(pc, "entry_from_mapping", counted_entry)
    return calls


def _bump(path, seconds=10):
    st = path.stat()
    os.utime(path, ns=(st.st_atime_ns, st.st_mtime_ns + seconds * 1_000_000_000))


def test_repeat_list_with_unchanged_files_does_not_reparse(catalog, parses):
    first = pcc.catalog_rows_maps()
    assert first[0] == {"alpha": SHA, "beta": SHA}
    assert parses == {"yaml": 2, "entry": 2}
    assert pcc.catalog_rows_maps() == first
    assert [e.name for e in pc.load_catalog()] == ["alpha", "beta"]
    assert parses == {"yaml": 2, "entry": 2}


def test_each_call_gets_its_own_list(catalog):
    entries = pc.load_catalog()
    entries.clear()
    assert [e.name for e in pc.load_catalog()] == ["alpha", "beta"]


def test_edit_touch_add_and_remove_invalidate(catalog, parses):
    pc.load_catalog()
    new_sha = "a" * 40
    (catalog / "alpha.yaml").write_text(yaml.safe_dump(_entry("alpha", sha=new_sha)))
    _bump(catalog / "alpha.yaml")
    assert {e.name: e.sha for e in pc.load_catalog()}["alpha"] == new_sha
    assert parses["yaml"] == 4

    _bump(catalog / "beta.yaml", 20)  # touched, same bytes
    pc.load_catalog()
    assert parses["yaml"] == 6

    (catalog / "gamma.yaml").write_text(yaml.safe_dump(_entry("gamma")))
    assert [e.name for e in pc.load_catalog()] == ["alpha", "beta", "gamma"]

    (catalog / "beta.yaml").unlink()
    assert [e.name for e in pc.load_catalog()] == ["alpha", "gamma"]


def test_checking_an_unchanged_catalog_costs_a_few_calls_per_file(catalog, monkeypatch):
    """The desktop polls the list, and every Python call here holds the GIL against the gateway loop."""
    monkeypatch.setattr("utils.files.RACY_MTIME_WINDOW_NS", -10**12)  # settled files: stat only
    # Frames under tests/ are the suite's home-directory guard wrapping every stat, not the check.
    for i in range(300):
        (catalog / f"e{i:03}.yaml").write_text(yaml.safe_dump(_entry(f"e{i:03}")))
    pc.load_catalog()
    calls = []
    sys.setprofile(lambda _frame, event, _arg: calls.append(1) if event == "call" and "tests" not in _frame.f_code.co_filename else None)
    try:
        entries = pc.load_catalog()
    finally:
        sys.setprofile(None)
    assert [e.name for e in entries] == ["alpha", "beta"] + [f"e{i:03}" for i in range(300)]
    assert len(calls) < 40 * len(entries), f"{len(calls)} Python calls to check {len(entries)} unchanged files"


def test_removed_yaml_is_not_part_of_the_entry_signature(catalog, parses):
    pc.load_catalog()
    (catalog / "removed.yaml").write_text(yaml.safe_dump({"removed": [{"name": "old"}]}))
    pc.load_catalog()
    assert parses["entry"] == 2
    assert [r.name for r in pc.load_removed_list()] == ["old"]


def test_separate_catalog_dirs_do_not_share_entries(tmp_path):
    a, b = tmp_path / "a", tmp_path / "b"
    a.mkdir()
    b.mkdir()
    (a / "x.yaml").write_text(yaml.safe_dump(_entry("from-a")))
    (b / "x.yaml").write_text(yaml.safe_dump(_entry("from-b")))
    assert [e.name for e in pc.load_catalog(a)] == ["from-a"]
    assert [e.name for e in pc.load_catalog(b)] == ["from-b"]
