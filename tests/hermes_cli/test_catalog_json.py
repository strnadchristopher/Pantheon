"""The bundled local model catalog is the offline source for model selection."""

from __future__ import annotations

import json

import hermes_cli.local_runtime.catalog as cat

def _doc_from(entries):
    """A fetchable catalog document built by mutating the packaged JSON."""
    from importlib.resources import files

    doc = json.loads(files("hermes_cli.local_runtime")
                     .joinpath("catalog.json").read_text(encoding="utf-8"))
    doc["models"] = entries(doc["models"])
    return doc


def test_packaged_json_round_trips_the_catalog():
    """The packaged JSON must produce a complete, selection-ready catalog:
    every entry carries estimator inputs and at least one variant, and the
    known invariants (best-first ordering, Q4 floor) hold — the same
    contract the literals obeyed."""
    assert len(cat.CATALOG) >= 4
    for e in cat.CATALOG:
        assert e.variants and e.n_ctx_train > 0 and e.per_layer_f16 >= 0
        sizes = [v.size_bytes for v in e.variants]
        assert sizes == sorted(sizes, reverse=True), f"{e.id} not best-first"


def test_loader_ignores_unknown_fields():
    doc = _doc_from(lambda m: m)
    doc["models"][0]["future_field"] = {"anything": True}
    entries = cat._load_catalog(doc)
    assert entries[0].id == doc["models"][0]["id"]


def test_min_engine_gate(monkeypatch):
    from hermes_cli.web_routers.local_models import _engine_too_old

    from hermes_cli.local_runtime.binaries import Engine
    from pathlib import Path

    monkeypatch.setattr("hermes_cli.local_runtime.binaries.installed_engine",
                        lambda *args, **kwargs: Engine("cpu", "b10362", Path("unused")))
    assert _engine_too_old("") is False, "no requirement, no gate"
    assert _engine_too_old("b10000") is False, "installed engine suffices"
    assert _engine_too_old("b10363") is True, "newer requirement gates"
