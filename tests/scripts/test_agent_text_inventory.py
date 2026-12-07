"""Exercise the inventory and byte budgets in real Git trees."""

import subprocess
import sys
from pathlib import Path

SCRIPT = Path(__file__).resolve().parents[2] / "scripts" / "ci" / "agent_text_inventory.py"


def _repo(repo, files):
    support = {
        ".gitignore": "ignored/\n",
        "agent/subdirectory_hints.py": "_MAX_HINT_CHARS = 32_000\n",
    }
    for rel, content in (support | files).items():
        path = repo / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(content.encode("utf-8"))
    subprocess.run(["git", "init", "-q"], cwd=repo, check=True)
    subprocess.run(["git", "add", ".", ":!untracked"], cwd=repo, check=True)
    return repo


def _check(repo):
    return subprocess.run(
        [sys.executable, str(SCRIPT), str(repo)], capture_output=True, text=True, check=False,
    )


def test_lists_only_scoped_text_and_accepts_inclusive_byte_limits(tmp_path):
    repo = _repo(tmp_path, {
        "AGENTS.md": "é" * 2000,
        "app/AGENTS.md": "é" * 3000,
        "CONTRIBUTING.md": "é",
        "website/docs/developer-guide/sub/topic.md": "abc",
        "website/docs/developer-guide/_category_.json": "{}",
        "website/docs/user-guide/topic.md": "outside",
        "skills/topic/SKILL.md": "outside",
        "ignored/AGENTS.md": "x" * 7000,
        "untracked/AGENTS.md": "new",
    })
    result = _check(repo)
    assert result.returncode == 0, result.stderr + result.stdout
    assert result.stdout.splitlines() == [
        "AGENTS.md: 4000 bytes",
        "CONTRIBUTING.md: 2 bytes",
        "app/AGENTS.md: 6000 bytes",
        "untracked/AGENTS.md: 3 bytes",
        "website/docs/developer-guide/_category_.json: 2 bytes",
        "website/docs/developer-guide/sub/topic.md: 3 bytes",
    ]


def test_reports_all_over_budget_files_with_a_remedy(tmp_path):
    result = _check(_repo(tmp_path, {
        "AGENTS.md": "é" * 2000 + "x",
        "app/src/AGENTS.md": "é" * 3000 + "x",
    }))
    assert result.returncode == 1, result.stderr
    assert "AGENTS.md: 4001 bytes > 4000 byte cap" in result.stdout
    assert "app/src/AGENTS.md: 6001 bytes > 6000 byte cap" in result.stdout
    assert "Trim AGENTS.md" in result.stdout


def test_individually_valid_files_can_exceed_chain_budget(tmp_path):
    areas = {f"{'/'.join(['sub'] * depth)}/AGENTS.md": "a" * 6000 for depth in range(1, 6)}
    result = _check(_repo(tmp_path, {"AGENTS.md": "a" * 4000, **areas}))
    assert result.returncode == 1, result.stderr
    assert "34000 chars > 30600 chain cap" in result.stdout


def test_a_chain_at_its_budget_loads_without_truncation(tmp_path):
    from agent.prompt_builder import _load_agents_md

    area = "a/a/a/a/a"
    areas = {f"{'/'.join(['a'] * depth)}/AGENTS.md": "a" * 6000 for depth in range(1, 5)}
    repo = _repo(tmp_path, {"AGENTS.md": "a" * 4000, **areas, f"{area}/AGENTS.md": "a" * 2600})
    result = _check(repo)
    assert result.returncode == 0, result.stdout
    assert "[...truncated" not in _load_agents_md(repo / area, context_length=128_000)

def test_a_tighter_runtime_hint_budget_still_applies(tmp_path):
    repo = _repo(tmp_path, {"app/AGENTS.md": "123456"})
    source = repo / "agent/subdirectory_hints.py"
    source.write_text("_MAX_HINT_CHARS = 5\n", encoding="utf-8")
    result = _check(repo)
    assert result.returncode == 1, result.stderr
    assert "app/AGENTS.md: 6 chars > 5 hint cap" in result.stdout
