"""The goal acceptance fixture speaks the real session-control snapshot shapes."""
import os
from pathlib import Path
import tempfile
import unittest
from unittest import mock

import fixture
from goal_fixture import GOAL_BLOCKER


class GoalFixture(unittest.TestCase):
    def make(self, directory):
        with mock.patch.dict(os.environ, {}, clear=True):
            state = fixture.Fixture(first_run=False)
        state.event = mock.Mock()
        state.goal.stage_path = Path(directory) / "goal-stage"
        return state

    def goal(self, state):
        return state.request("session.control.read", {"session_id": fixture.SEED})["control"]["goal"]

    def test_a_goal_waits_on_you_resumes_and_then_holds_after_three_checks(self):
        with tempfile.TemporaryDirectory() as directory:
            state = self.make(directory)
            self.assertIsNone(self.goal(state))
            self.assertTrue(state.goal.submit(fixture.SEED, "fixture goal"))
            self.assertEqual(self.goal(state)["paused_reason"], f"waiting on you: {GOAL_BLOCKER}")
            # The backend sends a needs-user verdict as "blocked" on the wire.
            self.assertEqual(self.goal(state)["last_verdict"], "blocked")
            # A reply while it waits is held open: the turn whose reply the judge checks.
            self.assertTrue(state.goal.submit(fixture.SEED, "done"))
            self.assertEqual(state.goal.held, fixture.SEED)
            for phase, status, turns in (("resume", "active", 3), ("next-turn", "active", 4), ("gave-up", "paused", 4)):
                state.goal.stage_path.write_text(phase)
                state.goal.tick()
                self.assertEqual((self.goal(state)["status"], self.goal(state)["turns_used"]), (status, turns))
            self.assertTrue(self.goal(state)["paused_reason"].startswith("still blocked after 3 checks: "))
            updates = [call.args[2]["control"] for call in state.event.call_args_list
                       if call.args[1] == "session.control.update"]
            self.assertEqual(len(updates), 4)
            self.assertTrue(all(update["revision"] for update in updates))

    def test_other_sessions_have_no_goal_and_unrelated_turns_are_not_held(self):
        with tempfile.TemporaryDirectory() as directory:
            state = self.make(directory)
            self.assertFalse(state.goal.submit(fixture.SEED, "hello"))
            self.assertEqual(state.request("session.control.read", {"session_id": "other"})["control"]["revision"], "")


if __name__ == "__main__":
    unittest.main()
