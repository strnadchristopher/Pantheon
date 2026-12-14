"""The activity acceptance fixture speaks the real event and snapshot contracts."""
import os
from pathlib import Path
import tempfile
import unittest
from unittest import mock

import fixture


class ActivityFixture(unittest.TestCase):
    def make(self):
        with mock.patch.dict(os.environ, {}, clear=True):
            state = fixture.Fixture(first_run=False)
        state.event = mock.Mock()
        state.start_activity(fixture.SEED)
        return state

    def test_live_stack_can_be_recovered_without_replaying_start_events(self):
        state = self.make()
        snapshot = state.snapshot(fixture.SEED)
        self.assertEqual(len(snapshot["todo_state"]["todos"]), 7)
        request = {"session_id": fixture.SEED}
        children = state.activity_request("subagent.list", request)["subagents"]
        self.assertEqual({child["subagent_id"] for child in children}, {"reader", "tester"})
        # Every worker names its own stored session, which its card opens.
        for child in children:
            self.assertIn(child["child_session_id"], state.sessions)
            self.assertTrue(state.sessions[child["child_session_id"]]["messages"])
        self.assertEqual({child["subagent_id"]: child["title"] for child in children},
                         {"reader": "Lifecycle review", "tester": None})
        self.assertTrue({child["child_session_id"] for child in children}.isdisjoint(
            row["session_id"] for row in state.stored_list({"chats_only": True})["sessions"]))
        self.assertEqual(len(state.activity_request("process.list", request)["processes"]), 1)
        emitted = {call.args[1] for call in state.event.call_args_list}
        self.assertTrue({"subagent.start", "subagent.tool", "tool.generating", "tool.start", "todo.updated", "agent.terminal.output"} <= emitted)

    def test_workers_name_their_parent_and_phrasable_calls(self):
        state = self.make()
        info = state.snapshot_info("activity-tester")
        self.assertEqual((info["source"], info["parent_session_id"]), ("subagent", fixture.SEED))
        self.assertEqual(info.get("parent_title"), state.sessions[fixture.SEED]["title"] or None)
        self.assertNotIn("parent_session_id", state.snapshot_info(fixture.SEED))
        tools = [call.args[2] for call in state.event.call_args_list if call.args[1] == "subagent.tool"]
        self.assertEqual({tool["subagent_id"]: tool["tool_args"] for tool in tools},
                         {"reader": {"path": "apps/desktop-gpui/src/ui.rs"},
                          "tester": {"command": "ssh archie journalctl -u hermes-gateway -n 50"}})

    def test_stages_produce_durable_tools_and_a_machine_authored_report(self):
        state = self.make()
        with tempfile.TemporaryDirectory() as directory:
            stage = Path(directory) / "stage"
            state.activity_stage = stage
            for name in ("three", "tools-done", "finished"):
                stage.write_text(name)
                state.activity_tick()
        rows = state.snapshot(fixture.SEED)["display_messages"]
        self.assertEqual(sum(row["role"] == "tool" for row in rows), 2)
        notice = next(row for row in rows if row.get("display_kind") == "async_delegation_complete")
        self.assertEqual(notice["display_metadata"]["duration_seconds"], 42)
        self.assertIn("Session recovery", notice["content"])
        self.assertFalse(state.sessions[fixture.SEED]["running"])


if __name__ == "__main__":
    unittest.main()
