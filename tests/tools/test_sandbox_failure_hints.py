"""Tests for execute_code sandbox failure hints."""

import json


from tools.code_execution_tool import _sandbox_failure_hint, execute_code, fresh_kernel_hint


class TestSandboxFailureHint:
    def test_unavailable_tool_import_lists_available(self):
        err = ("Traceback (most recent call last):\n  File \"script.py\", line 1\n"
               "ImportError: cannot import name 'browser_navigate' from 'hermes_tools'")
        h = _sandbox_failure_hint(err, enabled_tools={"terminal", "read_file"})
        assert "browser_navigate" in h
        assert "read_file" in h and "terminal" in h




    def test_tool_called_without_its_import_gets_the_import_line(self):
        h = _sandbox_failure_hint("NameError: name 'read_file' is not defined", enabled_tools={"read_file"})
        assert h == "Import read_file before calling it: from hermes_tools import read_file"

    def test_helper_called_without_its_import_still_gets_the_import_line(self):
        h = _sandbox_failure_hint("NameError: name 'json_parse' is not defined", enabled_tools=set())
        assert "from hermes_tools import json_parse" in h

    def test_an_undefined_name_that_is_no_tool_gets_no_import_hint(self):
        assert _sandbox_failure_hint("NameError: name 'rows' is not defined", enabled_tools={"read_file"}) is None

    def test_name_error_in_a_new_kernel_says_the_state_is_gone(self):
        trace = "NameError: name 'rows' is not defined"
        assert "NEW kernel" in fresh_kernel_hint(trace, reused=False)
        assert fresh_kernel_hint(trace, reused=True) is None
        assert fresh_kernel_hint("ZeroDivisionError: division by zero", reused=False) is None

    def test_unknown_failure_no_hint(self):
        assert _sandbox_failure_hint("ZeroDivisionError: division by zero") is None

    def test_empty_stderr_no_hint(self):
        assert _sandbox_failure_hint("") is None


class TestLiveSandboxHint:
    def test_bad_import_produces_hint_field(self, tmp_path, monkeypatch):
        monkeypatch.setenv("HERMES_HOME", str(tmp_path / ".hermes"))
        r = json.loads(execute_code(
            "from hermes_tools import totally_fake_tool\nprint('unreachable')",
            task_id="t-sbhint",
        ))
        assert r["status"] == "error"
        assert "hint" in r
        assert "totally_fake_tool" in r["hint"]


    def test_successful_script_has_no_hint(self, tmp_path, monkeypatch):
        monkeypatch.setenv("HERMES_HOME", str(tmp_path / ".hermes"))
        r = json.loads(execute_code("print('fine')", task_id="t-sbhint"))
        assert r["status"] == "success"
        assert "hint" not in r
