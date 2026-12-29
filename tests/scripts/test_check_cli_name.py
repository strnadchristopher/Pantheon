"""The command is `pantheon`: new text that calls it by its old name fails, and names that are not the command pass."""

from __future__ import annotations

from pathlib import Path

import pytest

from scripts import check_cli_name

OLD = check_cli_name.OLD


@pytest.mark.parametrize("text", [
    f'print("Run {OLD} doctor to check the install")',
    f"Run `{OLD} some-new-command` next.",
    f"```bash\n{OLD}\n```",
    f"{OLD} -p work gateway start",
    f'f"{OLD} {{sub}} failed"',
    f"`{OLD} ${{name}}`",
    f"the `{OLD}` command",
    f"Examples:\n    {OLD}            Start interactive chat",
    f"{OLD} <command> --help",
    f'echo "Install complete. Run: {OLD}"',
    f'"then run `{OLD} "\n"doctor`"',
])
def test_text_that_calls_the_command_by_its_old_name_fails_and_fix_repairs_it(tmp_path: Path, text: str, capsys) -> None:
    (tmp_path / "a.md").write_text(text + "\n", encoding="utf-8")
    assert check_cli_name.main(["a.md"], tmp_path) == 1
    assert "a.md:" in capsys.readouterr().out
    check_cli_name.main(["--fix", "a.md"], tmp_path)
    assert (tmp_path / "a.md").read_text(encoding="utf-8") == text.replace(OLD, "pantheon") + "\n"
    assert check_cli_name.main(["a.md"], tmp_path) == 0


@pytest.mark.parametrize("text", [
    f"~/.{OLD} config", f"/opt/{OLD} gateway", f"{OLD}-gateway.service status", f"{OLD}_cli.main gateway",
    f"python -m {OLD}_cli.main status", f"HERMES_HOME=~/.{OLD} pantheon status", f"docker exec -u {OLD} box", f"docker exec {OLD} <cmd>",
    f"the `{OLD}` user owns /opt/data", f"https://{OLD}-agent.nousresearch.com/docs", "Hermes Agent gateway", f'"requires {OLD} {{spec}}"',
    f"{OLD} update  # {check_cli_name.WAIVER} -- documents the alias",
])
def test_paths_units_modules_users_links_and_waived_lines_pass(tmp_path: Path, text: str) -> None:
    (tmp_path / "a.md").write_text(text + "\n", encoding="utf-8")
    assert check_cli_name.main(["a.md"], tmp_path) == 0
