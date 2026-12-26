"""Exercise the bundled arXiv helper's real CLI and Atom parser without network access."""
import io
import runpy
import sys
import urllib.request
from pathlib import Path

import pytest

SCRIPT = Path(__file__).resolve().parents[2] / "skills/research/arxiv/scripts/search_arxiv.py"


@pytest.mark.parametrize(("paper_id", "base", "version"), [
    ("solv-int/9901001v2", "solv-int/9901001", "v2"),  # the archive name itself contains a "v"
    ("solv-int/9901001", "solv-int/9901001", ""),
    ("1706.03762v7", "1706.03762", "v7"),
])
def test_links_drop_only_the_version_suffix(monkeypatch, capsys, paper_id, base, version):
    entry = (f"<entry><id>http://arxiv.org/abs/{paper_id}</id><title>T</title><summary>S</summary>"
             "<published>1999-01-01</published><updated>1999-01-02</updated>"
             "<author><name>First</name></author><category term='nlin.SI'/></entry>")
    feed = f'<feed xmlns="http://www.w3.org/2005/Atom">{entry}</feed>'.encode()
    monkeypatch.setattr(urllib.request, "urlopen", lambda request, timeout: io.BytesIO(feed))
    monkeypatch.setattr(sys, "argv", [str(SCRIPT), "--id", paper_id])
    runpy.run_path(str(SCRIPT), run_name="__main__")
    out = capsys.readouterr().out
    assert f"Links: https://arxiv.org/abs/{base} | https://arxiv.org/pdf/{base}\n" in out
    assert f"ID: {base}{version} |" in out
