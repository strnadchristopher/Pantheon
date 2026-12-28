"""Settings → Credentials carries API keys over four exact requests, bound to the connected profile."""
import json
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from workflow_routes import workflow_request


class CredentialRoutes(unittest.TestCase):
    def test_each_request_is_bound_to_the_connected_profile(self):
        self.assertEqual(workflow_request({"http_get": "/api/env", "params": {}}, "my home"),
                         ("GET", "/api/env?profile=my+home", None))
        for verb, route, params in (("http_put", "/api/env", {"key": "FAKE_KEY", "value": "fake"}),
                                    ("http_delete", "/api/env", {"key": "FAKE_KEY"}),
                                    ("http_post", "/api/env/reveal", {"key": "FAKE_KEY"})):
            method, path, body = workflow_request({verb: route, "params": params}, "work")
            self.assertEqual((method, path), (verb[5:].upper(), f"{route}?profile=work"))
            self.assertEqual(json.loads(body), params)

    def test_nothing_else_rides_them(self):
        for frame in ({"http_get": "/api/env", "params": {"profile": "other"}},
                      {"http_get": "/api/env/reveal", "params": {"key": "FAKE_KEY"}},
                      {"http_put": "/api/env", "params": {"key": "FAKE_KEY", "value": 1}},
                      {"http_put": "/api/env", "params": {"key": "FAKE_KEY", "value": "x", "profile": "other"}},
                      {"http_delete": "/api/sessions", "params": {"key": "FAKE_KEY"}}):
            with self.assertRaises(ValueError, msg=frame):
                workflow_request(frame, "owner")


if __name__ == "__main__":
    unittest.main()
