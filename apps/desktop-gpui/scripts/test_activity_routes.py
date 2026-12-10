"""Read-only Git activity routes retain the attached profile and worktree."""
import unittest
from urllib.parse import parse_qs, urlsplit
from workflow_routes import workflow_request


class ActivityRoutes(unittest.TestCase):
    def test_git_activity_reads_use_the_owning_profile_and_exact_worktree(self):
        for route in ("/api/git/status", "/api/git/review/list"):
            with self.subTest(route=route):
                verb, path, body = workflow_request({"http_get": route,
                    "params": {"path": "/work/tree & one", "profile": "foreign", "scope": "uncommitted"}}, "owner")
                self.assertEqual(verb, "GET")
                self.assertIsNone(body)
                self.assertEqual(urlsplit(path).path, route)
                self.assertEqual(parse_qs(urlsplit(path).query), {
                    "path": ["/work/tree & one"], "profile": ["owner"], "scope": ["uncommitted"]})

    def test_git_mutations_are_not_added_to_the_activity_bridge(self):
        for frame in ({"http_get": "/api/git/review/stage", "params": {}},
                      {"http_post": "/api/git/status", "params": {}}):
            with self.subTest(frame=frame), self.assertRaises(ValueError):
                workflow_request(frame, "owner")


if __name__ == "__main__":
    unittest.main()
