#!/usr/bin/env python3
"""Run the recurring-failure eval on a Claude subscription, and compare two runs.

    run.py --tree CHECKOUT --plugin DIR --python VENV_PYTHON --out DIR [--env DIR] [--split tune|heldout|all]
           [--case ID ...] [--reps N] [--jobs N] [--model ID] [--effort LEVEL]
    run.py --report DIR [DIR ...]

Each run is one Linux bubblewrap sandbox: the operator's home, SSH keys and system buses are hidden,
paid API keys are dropped, and only the Claude Code login directory is writable. A usage limit stops
the batch until the window resets; it never switches to another provider. Existing results are kept, so
rerunning the same command resumes.
"""
import argparse
import collections
import concurrent.futures
import json
import math
import os
import shutil
import subprocess
import sys
import threading
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from cases import CASES, split

LIMIT = ("session limit", "usage limit", "hit your limit", "rate_limit", "429", "overloaded", "plan limit")
hold = threading.Event()
hold.set()


def sandbox(args, scratch: Path):
    home = Path.home()
    claude = Path(shutil.which("claude") or home / ".local/bin/claude").resolve()
    login = Path(args.login).expanduser().resolve()
    venv = Path(args.python).absolute().parent.parent
    real_python = Path(args.python).resolve()
    base = real_python.parent.parent
    site = next(venv.glob("lib/python*/site-packages"))
    cmd = ["bwrap", "--die-with-parent", "--unshare-pid", "--unshare-ipc", "--unshare-uts", "--hostname", "homebox", "--ro-bind", "/", "/",
           "--dev", "/dev", "--proc", "/proc"]
    for hidden in ("/home", "/root", "/run", "/tmp", "/mnt", "/media", "/srv", "/var/tmp", "/usr/local/bin"):
        if Path(hidden).is_dir():
            cmd += ["--tmpfs", hidden]
    resolv = Path("/etc/resolv.conf").resolve()
    if str(resolv).startswith("/run/"):
        cmd += ["--ro-bind", str(resolv), str(resolv)]
    for path in {base, venv, claude}:
        cmd += ["--ro-bind", str(path), str(path)]
    cmd += ["--bind", str(login), "/var/tmp/login", "--ro-bind", str(HERE), "/run/eval", "--ro-bind", str(Path(args.tree).resolve()), "/run/tree",
            "--ro-bind", str(Path(args.env).resolve()), "/run/env", "--ro-bind", str(Path(args.plugin).resolve()), "/run/plugin",
            "--bind", str(scratch), "/run/out", "--dir", "/home/user", "--chdir", "/home/user", "--clearenv"]
    for key, value in {
        "HOME": "/home/user", "USER": "user", "PATH": "/usr/local/bin:/usr/bin:/bin", "LANG": "C.UTF-8", "TERM": "dumb",
        "HERMES_HOME": "/home/user/.hermes", "CLAUDE_CONFIG_DIR": "/var/tmp/login", "PYTHONDONTWRITEBYTECODE": "1",
        "PYTHONPATH": str(site),
        "CLAUDE_SUBSCRIPTION_DIRECTSDK_COMMAND": str(claude), "EVAL_MODEL": args.model, "EVAL_EFFORT": args.effort,
    }.items():
        cmd += ["--setenv", key, value]
    return cmd + [str(real_python)]


def run_one(args, case_id, rep):
    out = Path(args.out) / f"{case_id}.{rep}.json"
    if out.exists():
        return
    for attempt in range(6):
        hold.wait()
        scratch = Path(args.out) / f".{case_id}.{rep}"
        shutil.rmtree(scratch, ignore_errors=True)
        scratch.mkdir(parents=True)
        try:
            proc = subprocess.run([*sandbox(args, scratch), "/run/eval/worker.py", case_id, "/run/out/r.json"],
                                  capture_output=True, text=True, timeout=args.timeout, check=False)
            log = proc.stdout[-3000:] + proc.stderr[-6000:]
        except subprocess.TimeoutExpired:
            log = "timeout"
        result = scratch / "r.json"
        record = json.loads(result.read_text()) if result.exists() else {
            "case": case_id, "passed": False, "checks": {}, "error": "timeout" if log == "timeout" else "worker died", "log": log}
        shutil.rmtree(scratch, ignore_errors=True)
        limited = record["error"] and any(s in (record["error"] + record.get("log", "")).lower() for s in LIMIT)
        if limited:
            if hold.is_set():
                hold.clear()
                wait = min(60 * 2 ** attempt, 900)
                print(f"subscription limit, pausing {wait}s: {record['error'][:160]}", flush=True)
                time.sleep(wait)
                hold.set()
            continue
        out.write_text(json.dumps(record, indent=1))
        return
    print(f"{case_id}.{rep}: still limited, left for a later resume", flush=True)


def wilson(passed, total):
    if not total:
        return 0.0, 0.0
    z, p = 1.96, passed / total
    mid, half = p + z * z / (2 * total), z * math.sqrt(p * (1 - p) / total + z * z / (4 * total * total))
    return (mid - half) / (1 + z * z / total), (mid + half) / (1 + z * z / total)


def load(directory):
    return [json.loads(p.read_text()) for p in sorted(Path(directory).glob("*.json"))]


def report(directories, hide_heldout):
    for directory in directories:
        rows = load(directory)
        print(f"\n## {directory}")
        for name in ("tune", "heldout"):
            part = [r for r in rows if split(r["case"]) == name]
            if not part:
                continue
            passed = sum(r["passed"] for r in part)
            low, high = wilson(passed, len(part))
            print(f"{name}: {passed}/{len(part)} = {passed / len(part):.0%} (95% {low:.0%}-{high:.0%}), "
                  f"errors {sum(bool(r['error']) for r in part)}, "
                  f"median {sorted(r.get('seconds', 0) for r in part)[len(part) // 2]:.0f}s")
            if name == "heldout" and hide_heldout:
                continue
            by_case = collections.defaultdict(list)
            for r in part:
                by_case[r["case"]].append(r)
            for case_id, runs in sorted(by_case.items()):
                missed = collections.Counter(k for r in runs for k, ok in r["checks"].items() if not ok)
                missed.update(f"ERROR {r['error'][:60]}" for r in runs if r["error"])
                print(f"  {sum(r['passed'] for r in runs)}/{len(runs)} {case_id} [{CASES[case_id]['category']}] "
                      + ", ".join(f"{k} x{n}" for k, n in missed.items()))


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--report", nargs="+")
    ap.add_argument("--show-heldout", action="store_true", help="print held-out results per case; only after tuning is over")
    ap.add_argument("--tree")
    ap.add_argument("--plugin")
    ap.add_argument("--python")
    ap.add_argument("--out")
    ap.add_argument("--env", default=str(HERE / "env"))
    ap.add_argument("--login", default="~/.claude")
    ap.add_argument("--split", choices=("tune", "heldout", "all"), default="tune")
    ap.add_argument("--case", action="append")
    ap.add_argument("--reps", type=int, default=3)
    ap.add_argument("--jobs", type=int, default=6)
    ap.add_argument("--timeout", type=int, default=900)
    ap.add_argument("--model", default="claude-opus-5-6")
    ap.add_argument("--effort", default="medium")
    args = ap.parse_args()
    if args.report:
        return report(args.report, not args.show_heldout)
    if not (args.tree and args.plugin and args.python and args.out):
        ap.error("--tree, --plugin, --python and --out are required")
    os.makedirs(args.out, exist_ok=True)
    ids = args.case or [c for c in CASES if args.split == "all" or split(c) == args.split]
    work = [(c, r) for r in range(args.reps) for c in ids]
    with concurrent.futures.ThreadPoolExecutor(args.jobs) as pool:
        for future in [pool.submit(run_one, args, *w) for w in work]:
            future.result()
    report([args.out], not args.show_heldout)
    if any(r["error"] for r in load(args.out)):
        sys.exit("some runs errored: fix the cause, delete their files and rerun")


if __name__ == "__main__":
    main()
