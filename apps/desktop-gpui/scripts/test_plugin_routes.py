"""Synthetic plugin requests exercise the exact embedded transport boundary."""
import unittest
from plugin_routes import native_plugin_request


def request(path="/blocks/7f3a09bc", plugin="hermes-genui", verb="GET"):
    return {"id": 9, "native_plugin": {"plugin": plugin,
        "scope": {"connection": "fixture", "profile": "/fixture/home", "epoch": 1},
        "route": {"kind": "rest", "verb": verb, "path": path, "body": {"state": {"0": [1]}}}}}


class PluginRoutes(unittest.TestCase):
    def route(self, frame):
        return native_plugin_request(frame, "work", "/fixture/home")

    def test_reads_and_state_write_are_plugin_and_profile_scoped(self):
        method, path, body = self.route(request())
        self.assertEqual((method, path, body), ("GET", "/api/plugins/hermes-genui/blocks/7f3a09bc?profile=work", None))
        method, path, body = self.route(request("/blocks/7f3a09bc/state", verb="PUT"))
        self.assertEqual(method, "PUT")
        self.assertTrue(path.endswith("/state?profile=work"))
        self.assertEqual(body, b'{"state": {"0": [1]}}')

    def test_url_parser_cannot_escape_namespace_or_scope(self):
        for path in ("//evil", "/../config", "/%2e%2e/config", "/%252e%252e", "/%2fconfig", "/%5cconfig",
                     "/a\\b", "/a#fragment", "/%xx", "/a?profile=foreign", "/a?%70rofile=foreign", "/a?connectionId=other"):
            with self.subTest(path=path), self.assertRaises(ValueError):
                self.route(request(path))

    def test_owning_profile_checked_before_any_request(self):
        frame = request()
        frame["native_plugin"]["scope"]["profile"] = "/other"
        with self.assertRaisesRegex(ValueError, "scope_mismatch"):
            self.route(frame)

    def test_quota_only_fixed_argv_and_scoped_profile(self):
        frame = request(plugin="quota")
        frame["native_plugin"]["route"] = {"kind": "quota", "refresh": False}
        rpc = self.route(frame)
        self.assertEqual(rpc, {"jsonrpc": "2.0", "id": 9, "method": "cli.exec",
                              "params": {"argv": ["--profile", "work", "quota", "status", "--json", "--cached"],
                                         "timeout": 30}})
        frame["native_plugin"]["route"]["refresh"] = True
        frame["native_plugin"]["timeout_secs"] = 120
        self.assertEqual(self.route(frame), {"jsonrpc": "2.0", "id": 9, "method": "cli.exec",
                                             "params": {"argv": ["--profile", "work", "quota", "refresh"],
                                                        "timeout": 120}})
        frame["native_plugin"]["plugin"] = "hermes-memory-ui"
        with self.assertRaisesRegex(ValueError, "capability_denied"):
            self.route(frame)

    def test_python_protocol_has_one_fixed_endpoint_and_never_takes_a_client_path(self):
        frame = request(plugin="native-ui-example")
        frame["native_plugin"]["route"] = {"kind": "python", "body": {"version": 1, "operation": "load"},
                                             "path": "/api/config", "verb": "DELETE"}
        method, path, body = self.route(frame)
        self.assertEqual((method, path), ("POST", "/api/native-plugins/native-ui-example/call?profile=work"))
        self.assertEqual(body, b'{"version": 1, "operation": "load"}')
        frame["native_plugin"]["route"]["body"] = 'x' * (512 * 1024)
        with self.assertRaisesRegex(ValueError, "too_large"):
            self.route(frame)

    def test_plugin_timeouts_are_bounded(self):
        for seconds in (0, 181, -1, "120", True):
            frame = request()
            frame["native_plugin"]["timeout_secs"] = seconds
            with self.subTest(seconds=seconds), self.assertRaises(ValueError):
                self.route(frame)
        frame = request()
        frame["native_plugin"]["timeout_secs"] = 180
        self.assertEqual(self.route(frame)[0], "GET")

    def test_invalid_plugin_ids_and_verbs_and_large_bodies(self):
        for plugin in ("../quota", "a/b", "a..b", "", "x" * 129):
            with self.subTest(plugin=plugin), self.assertRaises(ValueError):
                self.route(request(plugin=plugin))
        with self.assertRaises(ValueError):
            self.route(request(verb="CONNECT"))
        frame = request(verb="PUT")
        frame["native_plugin"]["route"]["body"] = "x" * 40000
        with self.assertRaisesRegex(ValueError, "too_large"):
            self.route(frame)


if __name__ == "__main__":
    unittest.main()
