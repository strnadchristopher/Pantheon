"""The exact ``projects.list`` result a client without compact wire receives (no ``if_none_match``).

The GPUI desktop decodes this into ``ProjectPage``/``Project`` (apps/desktop-gpui/src/pantheon_state.rs);
its decode test carries the same JSON, so the two sides cannot drift apart unseen.
"""

from __future__ import annotations

from tui_gateway import server


def _call(method, params=None):
    resp = server._methods[method](1, params or {})
    assert "error" not in resp, resp.get("error")
    return resp["result"]


def test_non_compact_list_is_the_shape_the_desktop_decodes(tmp_path):
    folder = tmp_path / "repo"
    folder.mkdir()
    # A folder project keeps the old shape: no palette colour, so ``color`` is NULL in the store.
    created = _call("projects.create", {"name": "Plain", "folders": [str(folder)]})["project"]

    listing = _call("projects.list")

    assert set(listing) == {"projects", "active_id"}  # no etag / not_modified without if_none_match
    (project,) = listing["projects"]
    assert set(project) == {
        "id", "slug", "name", "description", "icon", "color", "board_slug", "primary_path", "instructions",
        "auto_created", "archived", "created_at", "folders", "manager_name"}
    assert project["id"] == created["id"]
    assert project["color"] is None  # explicit null on the wire, not an absent key
    assert project["instructions"] == "" and project["auto_created"] is False
    (listed,) = project["folders"]
    assert listed["path"] == str(folder) and listed["is_primary"] is True


def test_compact_list_adds_only_an_etag(tmp_path):
    folder = tmp_path / "repo"
    folder.mkdir()
    _call("projects.create", {"name": "Plain", "folders": [str(folder)]})
    plain = _call("projects.list")
    compact = _call("projects.list", {"if_none_match": ""})
    assert {k: v for k, v in compact.items() if k != "etag"} == plain
    assert len(compact["etag"]) == 16
