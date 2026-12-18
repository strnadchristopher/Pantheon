"""The synthetic board speaks the exact `projects.board.*` contract the native client uses."""
import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest import mock

import fixture

CARD_KEYS = {"id", "project_id", "session_id", "title", "body", "status", "revision", "detail", "model", "pr",
             "created_at", "moved_at", "dismissed_at"}


class ProjectBoardFixture(unittest.TestCase):
    def test_session_name_is_projected_without_changing_the_saved_task(self):
        state = self.make()
        lane = state.board
        card = next(c for c in lane.cards.values() if c["session_id"] == "board-login")
        body, revision = card["body"], card["revision"]
        for name in ("Investigate login", "Repair login timeout"):
            state.sessions["board-login"]["title"] = name
            shown = lane.request("projects.board.list", {"project_id": "p_gimme"})["cards"]
            current = next(c for c in shown if c["id"] == card["id"])
            self.assertEqual((current["title"], current["body"], current["revision"]), (name, body, revision))
        stopped = lane.request("projects.board.act", {"project_id": "p_gimme", "id": card["id"],
                                                     "revision": revision, "action": "shelve"})["card"]
        self.assertEqual((stopped["title"], stopped["body"]), (body, body))

    def test_delete_takes_only_to_do_and_unshelves_the_chat(self):
        state = self.make()
        lane = state.board
        card = next(c for c in lane.cards.values() if c["session_id"] == "board-login")
        stopped = lane.request("projects.board.act", {"project_id": "p_gimme", "id": card["id"],
                                                     "revision": card["revision"], "action": "shelve"})["card"]
        self.assertTrue(state.sessions["board-login"].get("board_shelved"))
        busy = next(c for c in lane.cards.values() if c["status"] != "todo")
        with self.assertRaises(ValueError):
            lane.request("projects.board.delete", {"project_id": "p_gimme", "id": busy["id"]})
        gone = {"project_id": "p_gimme", "id": stopped["id"]}
        self.assertEqual(lane.request("projects.board.delete", gone), {"deleted": True})
        self.assertEqual(lane.request("projects.board.delete", gone), {"deleted": False})
        self.assertNotIn("board_shelved", state.sessions["board-login"])
        shown = lane.request("projects.board.list", {"project_id": "p_gimme"})["cards"]
        self.assertNotIn(stopped["id"], [c["id"] for c in shown])

    def make(self, seeded=True, directory=None):
        if directory is None:
            self.directory = tempfile.TemporaryDirectory()
            self.addCleanup(self.directory.cleanup)
            directory = self.directory.name
        env = {"PARITY_SESSION_ROWS": "6"}
        if seeded:
            env["PARITY_PROJECT_BOARD_ONLY"] = "1"
        with mock.patch.dict(os.environ, env, clear=True):
            state = fixture.Fixture(first_run=False)
            state.quota_log_path = Path(directory) / "quota-calls.json"
            state.board = fixture.ProjectBoardLane(state)
        state.desktop = True
        state.event = mock.Mock()
        return state

    def cards(self, state, project="p_gimme"):
        return {card["title"]: card for card in state.request("projects.board.list", {"project_id": project})["cards"]}

    def test_cards_have_exactly_the_contract_fields(self):
        state = self.make()
        cards = self.cards(state)
        self.assertEqual({card["status"] for card in cards.values()},
                         {"todo", "running", "needs_you", "pr_open", "done"})
        for card in cards.values():
            expected = CARD_KEYS | {"activity"} if card["status"] == "running" else CARD_KEYS
            self.assertEqual(set(card), expected)
            if "activity" in card:
                self.assertTrue(card["activity"].strip())
        pr = cards["Add dark theme tokens"]["pr"]
        self.assertEqual(set(pr), {"number", "url", "repo", "base", "head_sha", "mergeable", "detail"})
        self.assertEqual(self.cards(state)["Fix the login timeout"]["revision"], cards["Fix the login timeout"]["revision"],
                         "a no-op read keeps revisions")

    def test_done_work_is_dismissed_off_the_board_and_reopen_brings_it_back(self):
        state = self.make()
        done = self.cards(state)["Set up CI"]
        self.assertLess(done["moved_at"], done["created_at"] + 86_400 + 1)
        self.assertIsNone(done["dismissed_at"])
        running = self.cards(state)["Fix the login timeout"]
        with self.assertRaisesRegex(ValueError, "invalid_transition"):
            state.request("projects.board.act", {"project_id": "p_gimme", "id": running["id"],
                                                 "revision": running["revision"], "action": "dismiss"})
        gone = state.request("projects.board.act", {"project_id": "p_gimme", "id": done["id"],
                                                    "revision": done["revision"], "action": "dismiss"})["card"]
        self.assertTrue(gone["dismissed_at"])
        self.assertNotIn("Set up CI", self.cards(state))
        self.assertIn("board-ci", state.sessions, "the chat is kept")
        back = state.request("projects.board.act", {"project_id": "p_gimme", "id": done["id"],
                                                    "revision": gone["revision"], "action": "reopen"})["card"]
        self.assertIsNone(back["dismissed_at"])
        self.assertGreater(back["moved_at"], done["moved_at"])

    def test_create_edit_and_stale_save(self):
        state = self.make()
        created = state.request("projects.board.save", {"project_id": "p_gimme", "id": "todo-1", "body": "Ship it\nsoon"})["card"]
        self.assertEqual((created["title"], created["status"], created["revision"]), ("Ship it", "todo", 1))
        # A retried create of the same text is the same card.
        self.assertEqual(state.request("projects.board.save", {"project_id": "p_gimme", "id": "todo-1", "body": "Ship it\nsoon"})["card"], created)
        edited = state.request("projects.board.save", {"project_id": "p_gimme", "id": "todo-1", "body": "Ship it today", "revision": 1})["card"]
        self.assertEqual(edited["revision"], 2)
        with self.assertRaisesRegex(ValueError, "stale_revision"):
            state.request("projects.board.save", {"project_id": "p_gimme", "id": "todo-1", "body": "late", "revision": 1})
        running = self.cards(state)["Fix the login timeout"]
        with self.assertRaisesRegex(ValueError, "not_editable"):
            state.request("projects.board.save", {"project_id": "p_gimme", "id": running["id"], "body": "x",
                                                  "revision": running["revision"]})

    def test_triage_starts_a_chat_that_settles_into_a_pull_request(self):
        state = self.make()
        card = state.request("projects.board.save", {"project_id": "p_gimme", "id": "todo-2", "body": "Tidy the settings page"})["card"]
        card = state.request("projects.board.act", {"project_id": "p_gimme", "id": "todo-2", "revision": card["revision"],
                                                    "action": "triage"})["card"]
        self.assertEqual(card["status"], "triage")
        running = self.cards(state)["Tidy the settings page"]
        self.assertEqual(running["status"], "running")
        self.assertIn(running["session_id"], state.sessions)
        opened = self.cards(state)["Tidy the settings page"]
        self.assertEqual(opened["status"], "pr_open")
        self.assertEqual((opened["pr"]["repo"], opened["pr"]["base"]), ("acme/gimme", "main"))

    def test_off_edits_directly_and_the_result_waits_until_marked_done(self):
        state = self.make()
        state.request("projects.board.configure", {"project_id": "p_gimme", "pr_mode": "off"})
        card = state.request("projects.board.save", {"project_id": "p_gimme", "id": "todo-3", "body": "Rename a label"})["card"]
        state.request("projects.board.act", {"project_id": "p_gimme", "id": "todo-3", "revision": card["revision"], "action": "triage"})
        self.cards(state)
        finished = self.cards(state)["Rename a label"]
        self.assertEqual((finished["status"], finished["detail"]), ("needs_you", "Edited directly: Rename a label"))
        self.assertEqual(self.cards(state)["Rename a label"]["revision"], finished["revision"], "it stays put")
        done = state.request("projects.board.act", {"project_id": "p_gimme", "id": "todo-3",
                                                    "revision": finished["revision"], "action": "complete"})["card"]
        self.assertEqual(done["status"], "done")
        self.assertEqual(self.cards(state)["Rename a label"]["status"], "done")

    def test_mark_done_is_only_for_finished_needs_you_work(self):
        state = self.make()
        cards = self.cards(state)
        research = cards["Research icon licensing"]
        self.assertEqual(self.cards(state)["Research icon licensing"]["status"], "needs_you", "a result is not settled")
        for title, reason in (("Choose the icon set", "session_busy"), ("Set up CI", "invalid_transition")):
            with self.assertRaisesRegex(ValueError, reason):
                state.request("projects.board.act", {"project_id": "p_gimme", "id": cards[title]["id"],
                                                     "revision": cards[title]["revision"], "action": "complete"})
        done = state.request("projects.board.act", {"project_id": "p_gimme", "id": research["id"],
                                                    "revision": research["revision"], "action": "complete"})["card"]
        self.assertEqual(done["status"], "done")

    def test_shelve_stops_the_run_keeps_the_chat_and_hides_it(self):
        state = self.make()
        login = self.cards(state)["Fix the login timeout"]
        shelved = state.request("projects.board.act", {"project_id": "p_gimme", "id": login["id"],
                                                       "revision": login["revision"], "action": "shelve"})["card"]
        self.assertEqual((shelved["status"], shelved["session_id"]), ("todo", "board-login"))
        self.assertFalse(state.sessions["board-login"]["running"])
        listed = {row["session_id"] for row in state.request("session.list", {"scope": "stored"})["sessions"]}
        self.assertNotIn("board-login", listed)
        state.request("projects.board.act", {"project_id": "p_gimme", "id": login["id"],
                                             "revision": shelved["revision"], "action": "triage"})
        self.assertEqual(self.cards(state)["Fix the login timeout"]["session_id"], "board-login",
                         "the same chat continues")

    def test_merge_needs_the_exact_head_and_base(self):
        state = self.make()
        theme = self.cards(state)["Add dark theme tokens"]
        (Path(self.directory.name) / "board-pr-push").touch()
        pushed = self.cards(state)["Add dark theme tokens"]
        self.assertNotEqual(pushed["pr"]["head_sha"], theme["pr"]["head_sha"])
        with self.assertRaisesRegex(ValueError, "pull_request_changed"):
            state.request("projects.board.act", {"project_id": "p_gimme", "id": theme["id"], "revision": pushed["revision"],
                                                 "action": "merge", "expected_head_sha": theme["pr"]["head_sha"],
                                                 "expected_base": "main"})
        merged = state.request("projects.board.act", {"project_id": "p_gimme", "id": theme["id"], "revision": pushed["revision"],
                                                      "action": "merge", "expected_head_sha": pushed["pr"]["head_sha"],
                                                      "expected_base": "main"})["card"]
        self.assertEqual(merged["status"], "done")

    def test_external_merge_is_reflected(self):
        state = self.make()
        (Path(self.directory.name) / "board-external-merge").touch()
        self.assertEqual(self.cards(state)["Add dark theme tokens"]["status"], "done")

    def test_settings_global_and_project_with_clearing(self):
        state = self.make()
        self.assertEqual(state.request("projects.board.settings", {}),
                         {"open_prs": True, "repo": "", "base_branch": "", "pr_mode": "inherit", "quick_check": ""})
        self.assertEqual(state.request("projects.board.configure", {"open_prs": False})["open_prs"], False)
        project = state.request("projects.board.configure", {"project_id": "p_gimme", "repo": "", "pr_mode": "on"})
        self.assertEqual((project["repo"], project["base_branch"], project["pr_mode"]), ("", "main", "on"))
        with self.assertRaisesRegex(ValueError, "invalid_params"):
            state.request("projects.board.configure", {"project_id": "p_gimme", "repo": "not a repo"})

    def test_quick_check_round_trips_and_stays_one_line(self):
        state = self.make()
        project = state.request("projects.board.configure", {"project_id": "p_gimme", "quick_check": "just lint"})
        self.assertEqual(project["quick_check"], "just lint")
        self.assertEqual(state.request("projects.board.settings", {"project_id": "p_gimme"})["quick_check"],
                         "just lint")
        for bad in ("just lint\nrm -rf ~", "lint\u2028", "x" * 201):
            with self.assertRaisesRegex(ValueError, "invalid_params"):
                state.request("projects.board.configure", {"project_id": "p_gimme", "quick_check": bad})
        self.assertEqual(state.request("projects.board.settings", {"project_id": "p_gimme"})["quick_check"],
                         "just lint")

    def test_state_survives_a_relaunch(self):
        state = self.make()
        state.request("projects.board.save", {"project_id": "p_gimme", "id": "todo-4", "body": "Remember me"})
        again = self.make(directory=self.directory.name)
        self.assertIn("Remember me", self.cards(again))
        self.assertIn("board-login", again.sessions)
        calls = [json.loads(line)["method"] for line in
                 (Path(self.directory.name) / "project-board-calls.jsonl").read_text().splitlines()]
        self.assertEqual(calls[0], "projects.board.save")

    def test_unseeded_board_is_empty_and_other_lanes_are_unchanged(self):
        state = self.make(seeded=False)
        self.assertEqual(self.cards(state), {})
        self.assertNotIn("board-login", state.sessions)


if __name__ == "__main__":
    unittest.main()
