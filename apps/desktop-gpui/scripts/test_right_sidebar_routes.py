"""The native pipe only exposes reviewed, profile-bound sidebar endpoints."""
import json
import unittest
from urllib.parse import parse_qs, urlsplit

from workflow_routes import workflow_request


class RightSidebarRoutes(unittest.TestCase):
    def test_sidebar_reads_keep_profile_session_and_escaped_paths(self):
        for route in ("/api/git/status", "/api/git/review/list", "/api/git/review/diff",
                      "/api/fs/read-text", "/api/fs/read-data-url"):
            method, path, body = workflow_request({"http_get": route, "params": {
                "path": "/a folder/a&b.rs", "session_id": "s/1", "profile": "foreign"}}, "owner")
            self.assertEqual(method, "GET")
            self.assertIsNone(body)
            query = parse_qs(urlsplit(path).query)
            self.assertEqual(query["profile"], ["owner"])
            self.assertEqual(query["session_id"], ["s/1"])
            self.assertEqual(query["path"], ["/a folder/a&b.rs"])

    def test_only_explicit_git_mutations_are_exposed(self):
        for action in ("stage", "revert", "commit"):
            method, path, body = workflow_request({"http_post": f"/api/git/review/{action}",
                "params": {"path": "/project", "file": "src/a.rs"}}, "owner")
            self.assertEqual((method, parse_qs(urlsplit(path).query)), ("POST", {"profile": ["owner"]}))
            self.assertEqual(json.loads(body)["path"], "/project")
        for route in ("/api/git/review/push", "/api/git/worktree/remove", "https://other/api/git/status"):
            with self.assertRaisesRegex(ValueError, "unsupported_request"):
                workflow_request({"http_post": route, "params": {}}, "owner")


if __name__ == "__main__":
    unittest.main()
