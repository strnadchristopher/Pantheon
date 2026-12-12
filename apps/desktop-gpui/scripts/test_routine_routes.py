"""The private pipe must scope both read and write to the connected owner."""
import json
import unittest

from workflow_routes import workflow_request


class RoutineRoutes(unittest.TestCase):
    def test_profile_cannot_be_selected_by_action_or_query(self):
        get = {"http_get": "/api/routines", "params": {"profile": "other"}}
        self.assertEqual(workflow_request(get, "my home"), ("GET", "/api/routines?profile=my+home", None))
        post = {"http_post": "/api/routines/action", "params": {
            "id": "weekly", "action": "pause", "profile": "other"}}
        method, url, data = workflow_request(post, "my home")
        self.assertEqual((method, url), ("POST", "/api/routines/action?profile=my+home"))
        self.assertEqual(json.loads(data), {"id": "weekly", "action": "pause"})

    def test_modern_creation_uses_bound_home_instead_of_named_current(self):
        frame = {"http_post": "/api/cron/jobs", "params": {"routine_lifetime": "review"}}
        self.assertEqual(workflow_request(frame, "current")[1], "/api/routines/create?profile=current")
        frame["params"] = {}
        self.assertEqual(workflow_request(frame, "current")[1], "/api/cron/jobs?profile=current")

    def test_wrong_method_or_suffix_is_not_a_workflow(self):
        for key, path in [("http_post", "/api/routines"), ("http_get", "/api/routines/action"),
                          ("http_post", "/api/routines/action/extra")]:
            with self.assertRaises(ValueError):
                workflow_request({key: path, "params": {}}, "owner")
