"""Optional skills work without a live upstream."""
import json

import pytest

from tools.skills_hub_github import GitHubAuth
from tools.skills_hub_official import OptionalSkillSource
from tools.skills_hub_search import _load_hermes_index


class TestOptionalSkillSourceMetadata:
    def test_scan_all_emits_repo_root_relative_metadata(self, tmp_path):
        optional_root = tmp_path / "optional-skills"
        skill_dir = optional_root / "finance" / "3-statement-model"
        skill_dir.mkdir(parents=True)
        (skill_dir / "SKILL.md").write_text(
            "---\nname: 3-statement-model\ndescription: test\n---\n\nBody\n",
            encoding="utf-8",
        )

        src = OptionalSkillSource()
        src._optional_dir = optional_root

        meta = src.inspect("official/finance/3-statement-model")

        assert meta is not None
        assert meta.repo == "NousResearch/hermes-agent"
        assert meta.path == "optional-skills/finance/3-statement-model"

    def test_scan_all_accepts_install_prefix_but_rejects_nested_support_skills(self, tmp_path):
        optional_root = tmp_path / "venv" / "lib" / "site-packages" / "optional-skills"
        real = optional_root / "research" / "real-skill"
        nested = real / "references" / "archived-skill"
        nested.mkdir(parents=True)
        (real / "SKILL.md").write_text(
            "---\nname: real-skill\ndescription: real\n---\n", encoding="utf-8"
        )
        (nested / "SKILL.md").write_text(
            "---\nname: archived-skill\ndescription: nested\n---\n", encoding="utf-8"
        )

        src = OptionalSkillSource()
        src._optional_dir = optional_root

        assert [meta.name for meta in src._scan_all()] == ["real-skill"]
        assert src._find_skill_dir("archived-skill") is None


def test_optional_skills_resolve_from_the_bundled_tree_by_default(tmp_path, monkeypatch):
    src = OptionalSkillSource()
    src._optional_dir = tmp_path / "optional-skills"
    local = src._optional_dir / "research" / "local-skill"
    local.mkdir(parents=True)
    (local / "SKILL.md").write_text("---\nname: local-skill\n---\nLocal skill", encoding="utf-8")
    monkeypatch.setattr(src, "_get_github", lambda: pytest.fail("unexpected upstream skill lookup"))
    monkeypatch.setattr("tools.skills_hub._read_index_cache", lambda *_: pytest.fail("unexpected remote tree cache"))

    identifier = "official/research/local-skill"
    assert [meta.identifier for meta in src.search("")] == [identifier]
    assert src.inspect(identifier).trust_level == "builtin"
    assert src.fetch(identifier).files["SKILL.md"].endswith(b"Local skill")
    assert src.inspect("official/missing") is None
    assert src.fetch("official/missing") is None


def test_hermes_index_ignores_inherited_cache_by_default(monkeypatch, tmp_path):
    from tools.skills_hub_official import HermesIndexSource

    cache = tmp_path / "hermes-index.json"
    cache.write_text(json.dumps({"skills": [{"name": "upstream-only"}]}), encoding="utf-8")
    monkeypatch.setattr("tools.skills_hub_search._hermes_index_cache_file", lambda: cache)
    monkeypatch.setattr("tools.skills_hub._skills_hub_http_get", lambda *_a, **_k: pytest.fail("unexpected index fetch"))

    assert not HermesIndexSource(GitHubAuth()).is_available
    assert _load_hermes_index() is None
