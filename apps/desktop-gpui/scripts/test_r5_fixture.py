"""The round 5 fixture speaks CONTRACT.md: projects, read state, routing, enhancement, refusals."""
import os
from pathlib import Path
import tempfile
import unittest
from unittest import mock

import fixture


class RoundFiveFixture(unittest.TestCase):
    def make(self, rows=6):
        self.directory = tempfile.TemporaryDirectory()
        self.addCleanup(self.directory.cleanup)
        with mock.patch.dict(os.environ, {"PARITY_SESSION_ROWS": str(rows)}, clear=True):
            state = fixture.Fixture(first_run=False)
        state.quota_log_path = Path(self.directory.name) / "quota-calls.json"
        state.desktop = True
        state.event = mock.Mock()
        return state

    def flag(self, name):
        (Path(self.directory.name) / name).touch()

    def rows(self, state):
        return state.request("session.list", {"scope": "stored"})["sessions"]

    def test_rows_carry_project_and_unread_and_legacy_hides_them(self):
        state = self.make()
        described = state.request("runtime.describe", {})
        self.assertIn("pantheon-r5-v1", described["capabilities"])
        rows = {row["session_id"]: row for row in self.rows(state)}
        self.assertEqual(rows["synthetic-006"]["project"]["name"], "Gimme")
        self.assertTrue(rows["synthetic-004"]["unread"])
        self.assertNotIn("Gimme", rows["synthetic-006"]["title"])
        self.flag("r5-legacy")
        state.request("runtime.describe", {})
        self.assertNotIn("project", self.rows(state)[0])
        with self.assertRaises(ValueError):
            state.request("projects.list", {})

    def test_projects_and_membership_round_trip(self):
        state = self.make()
        created = state.request("projects.create", {"name": "Finances 2"})["project"]
        self.assertTrue(created["color"].startswith("#"))
        state.request("projects.update", {"id": created["id"], "instructions": "Use the staging data."})
        moved = state.request("session.set_project", {"session_id": "synthetic-001", "project_id": created["id"]})
        self.assertEqual(moved["project"]["name"], "Finances 2")
        state.request("projects.delete", {"id": created["id"]})
        rows = {row["session_id"]: row for row in self.rows(state)}
        self.assertIsNone(rows["synthetic-001"]["project"])
        self.assertIsNone(state.request("session.set_project", {"session_id": "synthetic-002", "project_id": None})["project"])
        self.assertEqual(len(state.request("projects.palette", {})["colors"]), 10)

    def test_read_rename_pin_and_refusal(self):
        state = self.make()
        state.request("session.read", {"session_id": "synthetic-004"})
        rows = {row["session_id"]: row for row in self.rows(state)}
        self.assertFalse(rows["synthetic-004"]["unread"])
        # As the real gateway: a chat not attached here still answers, with the mutation fence.
        closed = state.request("session.info", {"session_id": "synthetic-004"})
        self.assertIsInstance(closed["revision"], int)
        snapshot = state.request("session.resume", {"session_id": "synthetic-004"})
        self.assertIsNone(snapshot["info"]["session_project"])
        state.request("session.mutate", {"session_id": "synthetic-004", "request_id": "r1", "operation": "rename",
                                         "expected_revision": snapshot["revision"], "payload": {"title": "Renamed"}})
        info = state.request("session.info", {"session_id": "synthetic-004"})
        self.assertEqual(info["title"], "Renamed")
        state.request("session.mutate", {"session_id": "synthetic-004", "request_id": "r2", "operation": "sidebar",
                                         "expected_revision": info["revision"], "payload": {"pinned": True}})
        self.assertTrue({row["session_id"]: row for row in self.rows(state)}["synthetic-004"]["pinned"])
        self.flag("r5-refuse")
        with self.assertRaisesRegex(ValueError, "refused_by_fixture"):
            state.request("session.set_project", {"session_id": "synthetic-004", "project_id": None})

    def test_live_submit_routes_detects_and_enhances(self):
        state = self.make()
        self.flag("r5-live")
        snapshot = state.request("session.create", {"source": "gui", "request_id": "c1"})
        sid = snapshot["session_id"]
        state.request("prompt.submit", {"session_id": sid, "input_id": "i1", "enhance": True,
                                        "text": "fix the crash in the gimme app"})
        kinds = [call.args[1] for call in state.event.call_args_list]
        self.assertLess(kinds.index("session.updated"), kinds.index("message.start"))
        updated = next(call.args[2] for call in state.event.call_args_list if call.args[1] == "session.updated")
        self.assertTrue(updated["auto_routed"] and updated["project"]["name"] == "Gimme")
        enhanced = next(call.args[2] for call in state.event.call_args_list if call.args[1] == "prompt.enhanced")
        self.assertEqual(enhanced["original_text"], "fix the crash in the gimme app")
        user = state.snapshot(sid)["messages"][0]
        self.assertTrue(user["enhanced"])
        self.assertEqual(user["original_text"], "fix the crash in the gimme app")
        self.assertTrue(state.snapshot(sid)["info"]["auto_routed"])


if __name__ == "__main__":
    unittest.main()
