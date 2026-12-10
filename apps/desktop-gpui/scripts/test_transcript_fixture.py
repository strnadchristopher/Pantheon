"""Real fixture events persist reasoning instead of manufacturing a UI-only state."""
import os
import unittest
from unittest import mock

import fixture
from transcript_fixture import seed_transcript_details, stream_transcript_thinking, release_transcript_thinking


class TranscriptFixture(unittest.TestCase):
    def make(self):
        with mock.patch.dict(os.environ, {}, clear=True):
            state = fixture.Fixture(first_run=False)
        state.event = mock.Mock()
        return state

    def test_specimens_keep_typed_arguments_and_explicit_terminal_states(self):
        state = self.make()
        seed_transcript_details(state)
        for name in ("terminal", "file", "search", "generic", "failed", "running"):
            call = state.snapshot("transcript-" + name)["messages"][1]
            self.assertEqual(call["role"], "tool")
            self.assertIsInstance(call["args"], dict)
        self.assertEqual(state.sessions["transcript-failed"]["messages"][1]["tool_status"], "failed")
        self.assertEqual(state.sessions["transcript-running"]["messages"][1]["tool_status"], "running")

    def test_live_reasoning_is_recoverable_from_history(self):
        state = self.make()
        stream_transcript_thinking(state, fixture.SEED)
        self.assertEqual(state.event.call_args.args[1], "reasoning.delta")
        self.assertTrue(release_transcript_thinking(state))
        message = state.snapshot(fixture.SEED)["messages"][-1]
        self.assertIn("The checks agree", message["reasoning"])
        self.assertEqual(message["thinking_duration_s"], 12)
        self.assertFalse(state.sessions[fixture.SEED]["running"])
        self.assertFalse(release_transcript_thinking(state))


if __name__ == "__main__":
    unittest.main()
