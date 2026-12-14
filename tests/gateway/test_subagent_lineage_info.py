"""A delegated child's session info names its parent, so a window on it can say whose subagent it is."""
from types import SimpleNamespace

from gateway.session_local import subagent_lineage
from tui_gateway.contracts.canonical import CanonicalSessionInfo
from tui_gateway.contracts.canonical_sessions import CanonicalSnapshotInfo


def authority(*rows):
    by_id = {row.session_id: row for row in rows}
    return SimpleNamespace(persistence=SimpleNamespace(sessions=SimpleNamespace(get=by_id.get)))


def row(session_id, source, parent=None, title=None):
    return SimpleNamespace(session_id=session_id, source=source, parent_session_id=parent, title=title)


def test_a_subagent_names_its_parent_and_the_parents_title():
    owner = authority(row("parent", "gui", title="Release notes"), row("child", "subagent", "parent", "Audit"))
    assert subagent_lineage(owner, "child") == {
        "source": "subagent", "parent_session_id": "parent", "parent_title": "Release notes"}


def test_an_untitled_or_missing_parent_still_names_its_id():
    owner = authority(row("parent", "gui", title="  "), row("child", "subagent", "parent"),
                      row("orphan", "subagent", "gone"))
    assert subagent_lineage(owner, "child") == {"source": "subagent", "parent_session_id": "parent"}
    assert subagent_lineage(owner, "orphan") == {"source": "subagent", "parent_session_id": "gone"}


def test_other_sessions_and_unwritten_rows_carry_nothing():
    # A branch has a parent too; it is not a subagent.
    owner = authority(row("parent", "gui"), row("branch", "gui", "parent"))
    assert subagent_lineage(owner, "branch") == {}
    assert subagent_lineage(owner, "parent") == {}
    assert subagent_lineage(owner, "unwritten") == {}


def test_a_failing_store_never_blocks_the_session():
    def boom(_):
        raise RuntimeError("store unavailable")
    owner = SimpleNamespace(persistence=SimpleNamespace(sessions=SimpleNamespace(get=boom)))
    assert subagent_lineage(owner, "child") == {}


def test_the_contracts_accept_lineage_and_its_absence():
    lineage = {"parent_session_id": "parent", "parent_title": "Release notes"}
    snapshot = CanonicalSnapshotInfo.model_validate({"desktop_protocol": "hermes-gateway-v1", "source": "subagent",
                                                     **lineage})
    assert (snapshot.parent_session_id, snapshot.parent_title) == ("parent", "Release notes")
    older = CanonicalSnapshotInfo.model_validate({"desktop_protocol": "hermes-gateway-v1"})
    assert older.parent_session_id is None and older.parent_title is None
    assert {"parent_session_id", "parent_title"} <= set(CanonicalSessionInfo.model_fields)
