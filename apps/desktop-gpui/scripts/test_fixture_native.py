"""The synthetic fixture speaks the live wire shapes the native client must handle."""
import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest import mock

import fixture

FIXTURES = Path(__file__).resolve().parents[1] / "tests" / "fixtures"


class NativeFixture(unittest.TestCase):
    def make(self, **env):
        base = {"PARITY_NATIVE_PLUGIN_FIXTURES": str(FIXTURES)}
        with mock.patch.dict(os.environ, {**base, **env}, clear=True):
            return fixture.Fixture(first_run=False)

    def test_empty_navigation_sessions_are_opt_in_visible_and_hydrate_real_guards(self):
        self.assertNotIn("navigation-empty", self.make().sessions)
        state = self.make(PARITY_EMPTY_TAB_ONLY="1", PARITY_SESSION_ROWS="96")
        visible = {row["session_id"] for row in state.stored_list({"limit": 20})["sessions"]}
        self.assertTrue({"navigation-empty", "navigation-history", "navigation-running", "navigation-loading"} <= visible)
        for sid in ("navigation-empty", "navigation-loading", "navigation-running"):
            self.assertEqual(state.snapshot(sid)["messages"], [])
        self.assertFalse(state.snapshot("navigation-empty")["running"])
        self.assertTrue(state.snapshot("navigation-running")["running"])
        self.assertEqual(state.snapshot("navigation-history")["messages"][0]["content"], "Keep my existing history")

    def test_voice_fixture_can_keep_an_owned_turn_running_through_stream_replacement(self):
        with tempfile.TemporaryDirectory() as directory, mock.patch.object(fixture, "write"):
            log = Path(directory) / "quota.json"
            state = self.make(PARITY_NATIVE_QUOTA_LOG=str(log), PARITY_PRAXIS_VOICE="1", PARITY_SESSION_ROWS="96")
            self.assertIn("native-live-voice-engines-v1", state.request("runtime.describe", {})["capabilities"])
            sid = "synthetic-096"
            state.snapshot(sid)
            voice = state.voice
            frame = {"voice_live": "open", "session_id": sid, "subscription_id": sid + "-subscription",
                     "engine": "gemini-live", "history": []}
            voice.request(dict(frame, stream=1), state.subscriptions)
            state.submit(sid, {"input_id": "fixture-owned", "text": "Fixture continuity", "surface": "voice-live"})
            generation = state.sessions[sid]["generation"]
            for op in ("interrupt", "close"):
                voice.request({"voice_live": op, "stream": 1}, state.subscriptions)
            voice.request(dict(frame, stream=2), state.subscriptions)
            self.assertTrue(state.sessions[sid]["running"])
            steer = {"session_id": sid, "execution_generation": generation, "text": "Actually, use the preview."}
            self.assertEqual(state.composer_request("session.steer", steer)["status"], "queued")
            log.with_name("voice-finish-task").touch()
            state.release_voice_task()
            self.assertFalse(state.sessions[sid]["running"])
            self.assertEqual(state.sessions[sid]["messages"][-1]["text"], fixture.CONTINUITY_RESULT)

    def test_inventory_rows_use_the_live_plugins_manage_shape(self):
        rows = {row["install_dir"].rsplit("/", 1)[-1]: row
                for row in self.make().plugin_inventory({"action": "list"})["plugins"]}
        quota = rows["quota"]
        self.assertNotIn("enabled", quota, "the live list reports status strings only")
        self.assertEqual(quota["status"], "enabled")
        self.assertNotEqual(quota["name"], "quota", "the quota package must exercise the install-folder join")

    def test_toggle_accepts_the_rows_own_key(self):
        state = self.make()
        quota_key = state.plugin_row("quota", True)["key"]
        reply = state.plugin_inventory({"action": "toggle", "key": quota_key, "enable": False})
        row = next(r for r in reply["plugins"] if r["key"] == quota_key)
        self.assertEqual(row["status"], "disabled")
        with self.assertRaises(ValueError):
            state.native_plugin({"plugin": "quota", "scope": {"profile": fixture.PROFILE},
                                 "route": {"kind": "quota", "refresh": False}})

    def test_quota_reply_is_the_cli_exec_envelope_and_logs_refreshes(self):
        with tempfile.TemporaryDirectory() as directory:
            log = Path(directory) / "quota.json"
            state = self.make(PARITY_NATIVE_QUOTA_LOG=str(log))
            for refresh in (False, True, False):
                reply = state.native_plugin({"plugin": "quota", "scope": {"profile": fixture.PROFILE},
                                             "route": {"kind": "quota", "refresh": refresh}})
                self.assertEqual((reply["blocked"], reply["code"]), (False, 0))
                diagnostic, payload = reply["output"].split("\n", 1)
                self.assertTrue(diagnostic and "providers" in json.loads(payload))
            self.assertEqual(json.loads(log.read_text()), ["cached", "refresh", "cached"])

    def test_session_canvas_fixture_is_opt_in_and_scoped(self):
        with tempfile.TemporaryDirectory() as directory:
            log = Path(directory) / "quota.json"
            self.assertNotIn(fixture.CANVAS_CHAT, self.make(PARITY_NATIVE_QUOTA_LOG=str(log)).sessions)
            state = self.make(PARITY_NATIVE_QUOTA_LOG=str(log), PARITY_SESSION_CANVAS="1")
            self.assertTrue(state.snapshot(fixture.CANVAS_BOT)["info"]["canonical_bot_chat"])
            self.assertFalse(state.snapshot(fixture.CANVAS_CHAT)["info"]["canonical_bot_chat"])
            req = {"session_id": fixture.CANVAS_CHAT, "path": fixture.CANVAS_MEDIA}
            self.assertTrue(state.http_get("/api/fs/read-data-url", req)["dataUrl"].startswith("data:image/png;"))
            with self.assertRaises(ValueError):
                state.http_get("/api/fs/read-data-url", {**req, "session_id": fixture.CANVAS_BOT})
            with self.assertRaisesRegex(ValueError, "^http_403$"):
                state.http_get("/api/fs/read-data-url", {**req, "path": fixture.CANVAS_DENIED})

    def test_plugin_list_stall_holds_counts_and_releases(self):
        list_request = {"method": "plugins.manage", "params": {"action": "list"}}
        with tempfile.TemporaryDirectory() as directory:
            log = Path(directory) / "quota.json"
            stats = log.with_name("plugins-list.json")
            gate = log.with_name("plugins-list-hold")
            state = self.make(PARITY_NATIVE_QUOTA_LOG=str(log))
            self.assertFalse(state.held_plugin_list({**list_request, "id": 1}))
            gate.write_text("hold")
            self.assertTrue(state.held_plugin_list({**list_request, "id": 2}))
            self.assertFalse(state.held_plugin_list({"method": "session.list", "params": {}, "id": 3}))
            self.assertTrue(state.held_plugin_list({**list_request, "id": 4}))
            self.assertEqual(json.loads(stats.read_text()), {"lists": 3, "held": 2, "max_in_flight": 2})
            gate.unlink()
            with mock.patch.object(fixture, "write") as written:
                self.assertFalse(state.held_plugin_list({"method": "session.list", "params": {}, "id": 5}))
            self.assertEqual([call.args[0]["id"] for call in written.call_args_list], [2, 4])
            self.assertEqual(state.held_lists, [])

    def test_session_list_pages_synthetic_history(self):
        state = self.make(PARITY_SESSION_ROWS="96")
        first = state.request("session.list", {"scope": "stored", "limit": 80})
        self.assertEqual(len(first["sessions"]), 80)
        self.assertEqual(first["next_cursor"], "80")
        second = state.request("session.list", {"scope": "stored", "limit": 80, "cursor": first["next_cursor"]})
        self.assertIsNone(second["next_cursor"])
        ids = [row["session_id"] for row in first["sessions"] + second["sessions"]]
        self.assertEqual(len(ids), len(set(ids)))
        self.assertEqual(sum(sid.startswith("synthetic-") for sid in ids), 96)
        titles = [row["title"] for row in first["sessions"]]
        self.assertTrue(any(len(title) > 80 for title in titles), "no long titles to truncate")
        matches = state.request("session.list", {
            "scope": "stored", "picker": True, "chats_only": True, "query": "brass sundial",
        })
        self.assertEqual([row["session_id"] for row in matches["sessions"]], ["synthetic-001"])


if __name__ == "__main__":
    unittest.main()
