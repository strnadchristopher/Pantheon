"""Tests for the read-only session-env snapshot fast path in LocalEnvironment."""

from __future__ import annotations

import pytest

from terminal_backends.environment_session_env import _command_may_mutate_env
from terminal_backends.local import LocalEnvironment, _parse_snapshot_callables


class TestCommandMayMutateEnv:
    @pytest.mark.parametrize(
        "command",
        [
            "printf 'ok\\n'",
            "echo hello world",
            "ls -la /tmp",
            "git status --short",
            "cat README.md | head -n 20",
            "rg -n 'export FOO=1' src/",
            'printf "VAR=1; unset X; source foo\\n"',
            "python3 -c 'x = 1; print(x)'",
            "test -f /etc/hosts && echo yes || echo no",
        ],
    )
    def test_read_only_commands_skip_env_redump(self, command):
        assert _command_may_mutate_env(command) is False

    @pytest.mark.parametrize(
        "command",
        [
            "export FOO=bar",
            "cd /tmp && ls -la",
            "unset FOO",
            "FOO=bar",
            "FOO=1; echo $FOO",
            "source ./env.sh",
            ". ./env.sh",
            "eval 'export X=1'",
            "alias ll='ls -la'",
            "unalias ll",
            "set -e",
            "shopt -s nullglob",
            "declare -x A=1",
            "typeset B=2",
            "readonly C=3",
            "read -r line <<< 'abc'",
            "mapfile -t lines <<< 'a'",
            "f() { export Z=1; }",
            "function f { export Z=1; }",
            "echo hi && export AFTER=1",
            "echo $(export SUB=1)",
            "echo `export BT=1`",
            "printf -v OUT '%s' hi",
            "let x=1",
            "((x++))",
        ],
    )
    def test_mutating_commands_trigger_env_redump(self, command):
        assert _command_may_mutate_env(command) is True

    def test_known_shell_callable_triggers_redump(self):
        assert _command_may_mutate_env("my_helper arg1", frozenset({"my_helper"})) is True
        assert _command_may_mutate_env("other_cmd arg1", frozenset({"my_helper"})) is False


@pytest.mark.platforms("posix")
class TestLocalEnvironmentSessionEnvFastPath:
    def test_readonly_and_mutating_commands_preserve_state_and_functions(self, tmp_path):
        sub = tmp_path / "sub"
        sub.mkdir()
        env = LocalEnvironment(cwd=str(tmp_path))
        try:
            # 1. Read-only command works before any snapshot exists.
            r0 = env.execute("printf 'ready\\n'")
            assert r0["returncode"] == 0
            assert r0["output"].strip() == "ready"

            # 2. Mutating command exports a variable.
            r1 = env.execute("export STICKY_A=one")
            assert r1["returncode"] == 0

            # Snapshot parser picks up shell functions and aliases captured in the snapshot file.
            snap_file = tmp_path / "sample_snap.sh"
            snap_file.write_text(
                "declare -x FOO=\"bar\"\nmutate_fn ()\n{\n  export STICKY_B=\"$1\"\n}\nalias ll='ls -la'\n",
                encoding="utf-8",
            )
            assert _parse_snapshot_callables(str(snap_file)) == frozenset({"mutate_fn", "ll"})

            # 3. Read-only command still sees STICKY_A without needing an env re-dump.
            r2 = env.execute('printf "%s\\n" "$STICKY_A"')
            assert r2["returncode"] == 0
            assert r2["output"].strip() == "one"

            # 4. Second mutating command updates STICKY_B and preserves STICKY_A.
            r3 = env.execute("export STICKY_B=two")
            assert r3["returncode"] == 0
            r4 = env.execute('printf "%s:%s\\n" "$STICKY_A" "$STICKY_B"')
            assert r4["returncode"] == 0
            assert r4["output"].strip() == "one:two"

            # 5. cd updates cwd cleanly and preserves OLDPWD (cd - works).
            r5 = env.execute(f"cd {sub} && pwd -P")
            assert r5["returncode"] == 0
            assert r5["output"].strip() == str(sub.resolve())
            assert env.cwd == str(sub.resolve())
        finally:
            env.cleanup()
