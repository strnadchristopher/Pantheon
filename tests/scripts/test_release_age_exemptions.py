"""CA trust updates are the only exception to Hermes's dependency release-age buffer."""

from scripts.ci.check_release_age_exemptions import main


def test_only_the_ca_trust_store_can_bypass_release_age(tmp_path, capsys):
    config = tmp_path / "pyproject.toml"
    config.write_text("[tool.uv]\nexclude-newer-package = { certifi = false }\n", encoding="utf-8")
    assert main(config) == 0
    assert not capsys.readouterr().out

    config.write_text("[tool.uv]\nexclude-newer-package = { certifi = false, httpx = false }\n", encoding="utf-8")
    assert main(config) == 1
    out = capsys.readouterr().out
    assert "Remove httpx from [tool.uv] exclude-newer-package" in out
    assert "pantheon pm lock" in out
