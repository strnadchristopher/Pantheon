"""Small, in-memory gateway contract for the studio journey."""
import os
from unittest import TestCase, main, mock

import fixture


class Studio(TestCase):
    def setUp(self):
        with mock.patch.dict(os.environ, {"PARITY_STUDIO_ONLY": "1"}, clear=True):
            self.owner = fixture.Fixture(first_run=False)
        self.owner.desktop = True
        self.owner.event = mock.Mock()
        self.call = self.owner.request

    def test_subscription_identity_and_restriction(self):
        accounts = self.call("fork.subscriptions", {})["accounts"]
        self.assertEqual(len({a["label"] for a in accounts}), 1)
        self.assertEqual([a["id"] for a in accounts], ["claude-max", "claude-1", "claude-2"])
        with self.assertRaises(ValueError):
            self.call("session.create", dict(source="gui", request_id="c0", model="claude-opus-5-5",
                                             provider="claude-2"))

    def test_fenced_switch_preserves_model_and_effort(self):
        choice = dict(model="claude-opus-5-5", provider="claude-1", reasoning="xhigh")
        session = self.call("session.create", dict(source="gui", request_id="c1", **choice))
        sid = session["session_id"]
        self.assertEqual(self.owner.sessions[sid]["provider"], "claude-1")
        switch = dict(session_id=sid, request_id="m1", operation="model", expected_generation=0,
                      expected_revision=0, payload=dict(choice, provider="claude-max"))
        self.call("session.mutate", switch)
        with self.assertRaises(ValueError):
            self.call("session.mutate", dict(switch, request_id="m2"))
        receipt = self.call("prompt.submit", dict(session_id=sid, input_id="i1", text="studio"))
        self.assertEqual(receipt["status"], "started")
        row = self.owner.sessions[sid]
        self.assertEqual((row["provider"], row["model"], row["effort"]),
                         ("claude-max", choice["model"], "xhigh"))


if __name__ == "__main__":
    main()
