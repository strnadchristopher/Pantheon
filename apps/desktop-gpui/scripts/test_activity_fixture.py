"""The activity acceptance fixture speaks the real event and snapshot contracts."""
import os
from pathlib import Path
import tempfile
import unittest
from unittest import mock

import activity_fixture
import fixture


class ActivityFixture(unittest.TestCase):
    def make(self):
        with mock.patch.dict(os.environ, {}, clear=True):
            state = fixture.Fixture(first_run=False)
        state.event = mock.Mock()
        activity_fixture.start_activity(state, fixture.SEED)
        return state

    def test_live_stack_can_be_recovered_without_replaying_start_events(self):
        state = self.make()
        snapshot = state.snapshot(fixture.SEED)
        self.assertEqual(len(snapshot["todo_state"]["todos"]), 7)
        request = {"session_id": fixture.SEED}
        children = activity_fixture.activity_request(state, "subagent.list", request)["subagents"]
        self.assertEqual({child["subagent_id"] for child in children}, {"reader", "tester"})
        # Every worker names its own stored session, which its card opens.
        for child in children:
            self.assertIn(child["child_session_id"], state.sessions)
            self.assertTrue(state.sessions[child["child_session_id"]]["messages"])
        self.assertEqual({child["subagent_id"]: child["title"] for child in children},
                         {"reader": "Lifecycle review", "tester": None})
        self.assertTrue({child["child_session_id"] for child in children}.isdisjoint(
            row["session_id"] for row in state.stored_list({"chats_only": True})["sessions"]))
        self.assertEqual(len(activity_fixture.activity_request(state, "process.list", request)["processes"]), 1)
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
                activity_fixture.activity_tick(state)
        rows = state.snapshot(fixture.SEED)["display_messages"]
        self.assertEqual(sum(row["role"] == "tool" for row in rows), 2)
        notice = next(row for row in rows if row.get("display_kind") == "async_delegation_complete")
        self.assertEqual(notice["display_metadata"]["duration_seconds"], 42)
        self.assertIn("Session recovery", notice["content"])
        self.assertFalse(state.sessions[fixture.SEED]["running"])

    def test_child_tracker_routes_page_and_steer_under_the_parent(self):
        state = self.make()
        activity_fixture.start_session_tracker(state, fixture.SEED)
        state.subscriptions.add(fixture.SEED)
        roster = activity_fixture.activity_request(state, "subagent.list", {"session_id": fixture.SEED})["subagents"]
        self.assertEqual(len(roster), 18)
        self.assertNotIn("done", {child["subagent_id"] for child in roster})
        params = {"session_id": fixture.SEED, "subagent_id": "worker-18"}

        def call(method, values):
            with mock.patch.object(fixture, "write") as write:
                fixture.dispatch(state, {"method": method, "params": values, "id": 13})
            return write.call_args.args[0]

        denied = call("session.resume", {"session_id": "activity-worker-18"})
        self.assertEqual(denied["error"]["message"], "active_subagent")
        first = call("session.transcript", params)["result"]
        self.assertTrue(first["available"])
        self.assertTrue(first["running"])
        self.assertEqual(first["child_session_id"], "activity-worker-18")
        self.assertEqual([row["text"] for row in first["rows"]], ["Inspect sample 18"])
        second = call("session.transcript", {**params, "cursor": first["next_cursor"]})["result"]
        self.assertEqual([row["text"] for row in second["rows"]], ["Working on it."])
        other = call("session.transcript", {**params, "subagent_id": "worker-17", "cursor": first["next_cursor"]})
        self.assertIn("error", other)

        state.subscriptions.add("unrelated")
        other = {**params, "session_id": "unrelated"}
        self.assertFalse(call("session.transcript", other)["result"]["available"])
        self.assertEqual(call("subagent.steer", {**other, "text": "Sample"})["result"]["status"], "rejected")
        parent_messages = list(state.sessions[fixture.SEED]["messages"])
        sent = call("subagent.steer", {**params, "text": "Sample"})["result"]
        self.assertEqual(sent["status"], "queued")
        self.assertEqual(state.sessions["activity-worker-18"]["messages"][-2]["text"], "Sample")
        self.assertEqual(len(state.sessions["activity-worker-17"]["messages"]), 2)
        self.assertEqual(state.sessions[fixture.SEED]["messages"], parent_messages)

        state.activity["children"]["worker-18"]["status"] = "completed"
        self.assertEqual(call("subagent.steer", {**params, "text": "After completion"})["result"]["status"], "rejected")
        final = call("session.transcript", params)["result"]
        self.assertTrue(final["available"])
        self.assertFalse(final["running"])

    def test_continued_tracker_child_keeps_its_cursor_and_can_become_read_only(self):
        state = self.make()
        parent = fixture.SEED
        activity_fixture.start_session_tracker(state, parent)
        state.subscriptions.add(parent)
        params = {"session_id": parent, "subagent_id": "worker-18"}
        child = state.activity["children"]["worker-18"]
        initial_start = child["started_at"]
        activity_fixture.finish_target(state, parent)
        page = activity_fixture.activity_request(state, "session.transcript", {
            **params, "cursor": f"{parent}/worker-18/2",
        })
        self.assertFalse(page["running"])

        activity_fixture.continue_target(state, parent)
        event = state.event.call_args.args
        self.assertEqual(event[:2], (parent, "subagent.start"))
        self.assertGreater(event[2]["started_at"], initial_start)
        resumed = activity_fixture.activity_request(state, "session.transcript", {
            **params, "cursor": page["next_cursor"],
        })
        self.assertTrue(resumed["running"])
        self.assertFalse(resumed["reset"])
        self.assertEqual(resumed["child_session_id"], page["child_session_id"])
        self.assertEqual([row["text"] for row in resumed["rows"]], ["Inspect one more sample."])

        activity_fixture.make_target_read_only(state, parent)
        roster = activity_fixture.activity_request(state, "subagent.list", {"session_id": parent})
        worker = next(row for row in roster["subagents"] if row["subagent_id"] == "worker-18")
        self.assertFalse(worker["accepting_steer"])
        receipt = activity_fixture.activity_request(state, "subagent.steer", {**params, "text": "No delivery"})
        self.assertEqual(receipt["status"], "rejected")


if __name__ == "__main__":
    unittest.main()
