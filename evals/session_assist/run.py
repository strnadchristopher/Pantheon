"""Live eval for the desktop prompt enhancer and Auto router (``agent/prompt_enhancer.py``, ``agent/auto_route.py``).

Runs ``cases.json`` against the real helper model on the profile's subscription routes (read through the
normal config loader; nothing is written to the profile). Every live call is counted and capped:
``--max-calls`` per run, and ``results/calls.json`` keeps the running total across runs.

    scripts/run-in-hermes-env python evals/session_assist/run.py --max-calls 25 [--only enhancer|router]

Per-case checks:
* enhancer: ``expect: keep`` means the prompt must go through unchanged; ``must_contain`` groups
  (``A|B`` = either) must survive; ``must_not_contain`` words (scope, opinions, translations the user
  did not ask for) must not appear unless the user wrote them; the result is at most 3x the
  original length; the call returns inside the 4 s budget (plus 0.5 s slack).
* router: the tier is one of the accepted ``tiers``; ``project`` (when given) is the name the helper
  proposes or matches (``null`` = none).
"""
from __future__ import annotations

import argparse
import json
import sys
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
sys.path.insert(0, str(ROOT))

from agent import auto_route, helper_model, prompt_enhancer

REPOS = ["Gimme", "hermes-agent", "Pantheon"]
TITLES = ["Push day plan", "Workouts: leg day", "Workouts deload week", "Gimme login bug", "Gimme release notes"]


class Budget:
    def __init__(self, cap: int):
        self.cap, self.used = cap, 0

    def wrap(self, backend):
        def call(*args, **kwargs):
            if self.used >= self.cap:
                raise RuntimeError("eval live-call budget spent")
            self.used += 1
            return backend(*args, **kwargs)
        return call


def _groups_present(text: str, groups: list[str]) -> list[str]:
    return [g for g in groups if not any(alt in text for alt in g.split("|"))]


def run_enhancer(config, cases) -> list[dict]:
    out = []
    for case in cases:
        started = time.monotonic()
        result = prompt_enhancer.enhance(config, case["text"], history=case.get("history") or [])
        elapsed = time.monotonic() - started
        text, original = result.text, case["text"]
        problems = []
        if case["expect"] == "keep" and text != original:
            problems.append("should have passed through")
        if case["expect"] == "rewrite" and text == original:
            problems.append(f"should have rewritten ({result.skipped})")
        if missing := _groups_present(text, case.get("must_contain") or []):
            problems.append(f"constraint dropped: {missing}")
        added = [w for w in case.get("must_not_contain") or [] if w.lower() in text.lower() and w.lower() not in original.lower()]
        if added:
            problems.append(f"scope/intent added: {added}")
        # Resolving a reference ("do the same there") has to name the thing, so short prompts get room.
        if len(text) > max(3 * len(original), len(original) + 300):
            problems.append("padded")
        if elapsed > prompt_enhancer.ENHANCE_TIMEOUT_S + 0.5:
            problems.append(f"slow: {elapsed:.1f}s")
        out.append({"id": case["id"], "ok": not problems, "problems": problems, "rewritten": result.enhanced,
                    "skipped": result.skipped, "helper": result.helper, "seconds": round(elapsed, 2),
                    "sent": text})
    return out


def run_router(config, cases) -> list[dict]:
    out = []
    for case in cases:
        started = time.monotonic()
        verdict = auto_route.assess(config, case["text"], projects=[], repos=REPOS, titles=TITLES)
        elapsed = time.monotonic() - started
        problems = []
        if verdict is None:
            problems.append("helper unavailable")
        else:
            if verdict.tier not in case["tiers"]:
                problems.append(f"tier {verdict.tier} not in {case['tiers']}")
            if "project" in case:
                want = case["project"]
                got = verdict.project_name if verdict.project_match != "none" else None
                if (want or "").casefold() != (got or "").casefold():
                    problems.append(f"project {got!r}, wanted {want!r}")
        out.append({"id": case["id"], "ok": not problems, "problems": problems, "seconds": round(elapsed, 2),
                    "tier": verdict.tier if verdict else None, "reason": verdict.reason if verdict else None,
                    "project": [verdict.project_match, verdict.project_name] if verdict else None,
                    "helper": verdict.helper if verdict else None})
    return out


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--max-calls", type=int, default=25)
    parser.add_argument("--only", choices=("enhancer", "router"))
    parser.add_argument("--case", action="append", default=[])
    parser.add_argument("--helper", help="route/model to pin the helper to, e.g. claude-max/claude-haiku-5-5[1m]")
    parser.add_argument("--timeout", type=float, help="override both deadlines (latency measurement only)")
    args = parser.parse_args()
    import logging
    logging.basicConfig(level=logging.WARNING, format="  log %(name)s: %(message)s")
    for name in ("agent.helper_model", "agent.auto_route", "agent.prompt_enhancer"):
        logging.getLogger(name).setLevel(logging.INFO)
    from hermes_cli.config import load_config_readonly
    config = load_config_readonly()  # never migrates or writes the profile
    if args.helper:
        route, model = args.helper.split("/", 1)
        config = {**config, "auxiliary": {**(config.get("auxiliary") or {}), "helper": {"provider": route, "model": model}}}
    if args.timeout:
        auto_route.HELPER_TIMEOUT_S = prompt_enhancer.ENHANCE_TIMEOUT_S = args.timeout
    cases = json.loads((HERE / "cases.json").read_text())
    budget = Budget(args.max_calls)
    helper_model.set_backend(budget.wrap(helper_model._call_route))
    helper_model._catalog_models(config, block=True)  # warm (no model call) so the first case is not penalized
    results = {}
    try:
        for kind, runner in (("enhancer", run_enhancer), ("router", run_router)):
            if args.only and args.only != kind:
                continue
            chosen = [c for c in cases[kind] if not args.case or c["id"] in args.case]
            results[kind] = runner(config, chosen)
    finally:
        helper_model.set_backend(None)
    results_dir = HERE / "results"
    results_dir.mkdir(exist_ok=True)
    ledger = results_dir / "calls.json"
    total = json.loads(ledger.read_text())["total"] if ledger.exists() else 0
    total += budget.used
    ledger.write_text(json.dumps({"total": total}) + "\n")
    stamp = time.strftime("%Y%m%dT%H%M%S")
    (results_dir / f"run-{stamp}.json").write_text(json.dumps(results, indent=2, ensure_ascii=False) + "\n")
    for kind, rows in results.items():
        passed = sum(r["ok"] for r in rows)
        print(f"{kind}: {passed}/{len(rows)} passed")
        for r in rows:
            mark = "ok " if r["ok"] else "BAD"
            detail = "; ".join(r["problems"])
            extra = (f"tier={r['tier']} project={r['project']}" if kind == "router"
                     else f"{'rewrite' if r['rewritten'] else r['skipped'] or 'kept'}")
            print(f"  {mark} {r['id']:<18} {r['seconds']:>5}s {extra} {detail}")
    print(f"live helper calls this run: {budget.used} (running total {total})")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
