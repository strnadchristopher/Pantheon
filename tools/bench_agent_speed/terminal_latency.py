"""Time real terminal registry calls with synthetic files and no provider traffic."""

import argparse
import json
import os
import shlex
import statistics
import sys
import tempfile
import time
from collections import Counter
from contextlib import nullcontext
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch


_ACTIVE_PIPE = r"""
import os
import time
from pathlib import Path

time.sleep(.26)
Path("active-pipe-ready").touch()
deadline = time.monotonic() + 5
while not Path("active-pipe-release").exists():
    if time.monotonic() >= deadline:
        raise SystemExit("active pipe parent never released")
    time.sleep(.001)
if os.fork() == 0:
    start = time.monotonic()
    for step in range(1, 205):
        time.sleep(max(0, start + step * .01 - time.monotonic()))
        line = b"active-tail-sentinel\n" if step == 204 else b"tick\n"
        try:
            os.write(1, line)
        except BrokenPipeError:
            os._exit(1)
    os._exit(0)
"""


def measure(root, rounds, force_poll):
    workspace = root / "workspace"
    workspace.mkdir()
    (workspace / "one.txt").write_text("alpha\nneedle\n", encoding="utf-8")
    (workspace / "two.txt").write_text("beta\ngamma\n", encoding="utf-8")
    (workspace / "active_pipe.py").write_text(_ACTIVE_PIPE, encoding="utf-8")
    os.environ.update(
        HOME=str(root), HERMES_HOME=str(root / "hermes"),
        HERMES_RUNTIME_DIR=str(root / "runtime"), HERMES_DISABLE_LAZY_INSTALLS="1",
        TERMINAL_ENV="local", TERMINAL_CWD=str(workspace),
    )
    # Hermes reads HERMES_HOME and friends at import time, so import only after the env above is set.
    from terminal_backends import environment  # health: allow PLC0415 -- env must be set before import
    from tools import terminal_tool  # health: allow PLC0415 -- registers the real handler after env setup
    from tools.registry import registry  # health: allow PLC0415 -- env must be set before import

    completed_waits = []
    original_wait = environment.BaseEnvironment._wait_for_process
    ready = workspace / "active-pipe-ready"
    release = workspace / "active-pipe-release"
    gate_armed = False

    def release_active_parent(timeout):
        # Make the 2.04 s sentinel land within the legacy cutoff regardless of
        # which poll the shell would otherwise exit in.
        if gate_armed and timeout >= .1 and ready.exists() and not release.exists():
            release.touch()

    def observe_sleep(timeout):
        release_active_parent(timeout)
        time.sleep(timeout)

    observed_clock = SimpleNamespace(monotonic=time.monotonic, sleep=observe_sleep)

    def observe_wait(env, *args, **kwargs):
        wait_for_exit = kwargs.get("wait_for_exit")
        mode = "polling" if wait_for_exit is None else "pidfd_without_wakeup"

        def observe_notification(timeout):
            nonlocal mode
            release_active_parent(timeout)
            notified = wait_for_exit(timeout)
            if notified is None:
                mode = "pidfd_wait_fallback"
            elif notified and mode != "pidfd_wait_fallback":
                mode = "pidfd_wakeup"
            return notified

        if wait_for_exit is not None:
            kwargs["wait_for_exit"] = observe_notification
        result = original_wait(env, *args, **kwargs)
        completed_waits.append(mode)
        return result

    def dispatch(command, status, output):
        if gate_armed:
            ready.unlink(missing_ok=True)
            release.unlink(missing_ok=True)
        start_wait = len(completed_waits)
        start = time.perf_counter()
        returned = registry.dispatch("terminal", {"command": command}, task_id="terminal-latency")
        elapsed_ms = (time.perf_counter() - start) * 1000
        result = json.loads(returned) if isinstance(returned, str) else returned
        actual = result.get("output", "")
        if result.get("exit_code") != status or actual != output:
            raise AssertionError(
                f"{command!r}: exit {result.get('exit_code')} and {len(actual)} output characters "
                f"starting with {actual[:40]!r} and ending in {actual[-100:]!r}; expected exit {status} "
                f"and {len(output)} characters ending in {output[-100:]!r}"
            )
        modes = completed_waits[start_wait:]
        expected_modes = {"polling"} if force_poll else {"pidfd_wakeup", "pidfd_without_wakeup"}
        if not modes or set(modes) - expected_modes:
            raise AssertionError(f"Completed {command!r} with {modes}; expected {sorted(expected_modes)}")
        return elapsed_ms, modes[-1]

    def sample(cases, repeats):
        timings, modes = zip(*(dispatch(*case) for _ in range(repeats) for case in cases))
        return {"calls": len(timings), "total_ms": round(sum(timings), 2),
                "median_ms": round(statistics.median(timings), 2),
                "p95_ms": round(statistics.quantiles(timings, n=20, method="inclusive")[18], 2),
                "wait_modes": dict(Counter(modes))}

    short = ("printf 'ready\\n'", 0, "ready")
    reads = [("head -n 1 one.txt", 0, "alpha"), ("tail -n 1 two.txt", 0, "gamma"),
             ("grep -n needle one.txt", 0, "2:needle"), ("cat two.txt", 0, "beta\ngamma")]
    failure_recovery = [("printf 'failed\\n' >&2; exit 7", 7, "failed"), short]
    # A controlled developer-script duration makes polling quantization observable.
    python = shlex.quote(sys.executable)
    pacing = [(f"{python} -c 'import time; time.sleep(.26); print(42)'", 0, "42")]
    inherited_pipe = [
        (f"{python} -c 'import subprocess; subprocess.Popen([\"sleep\", \"0.8\"]); print(\"started\")'",
         0, "started")
    ]
    active_pipe = [(f"{python} active_pipe.py", 0, "tick\n" * 203 + "active-tail-sentinel")]
    # Simulate a Python without pidfd support without touching tool policy.
    fallback = patch.object(os, "pidfd_open", None, create=True) if force_poll else nullcontext()
    with fallback, patch.object(environment.BaseEnvironment, "_wait_for_process", observe_wait):
        cold, cold_mode = dispatch(*short)
        results = {
            "cold_first_call_ms": round(cold, 2),
            "cold_first_call_wait_mode": cold_mode,
            "warm_short": sample([short], rounds * 4),
            "warm_independent_reads": sample(reads, rounds),
            "warm_failure_recovery": sample(failure_recovery, rounds),
            "warm_paced_process": sample(pacing, rounds),
            "warm_inherited_pipe": sample(inherited_pipe, rounds),
        }
        gate_armed = True
        with patch.object(environment, "time", observed_clock):
            results["warm_active_pipe"] = sample(active_pipe, rounds)
    if not force_poll and "pidfd_wakeup" not in completed_waits:
        raise AssertionError("No completed wait was woken by a pidfd")
    results["all_completed_waits"] = dict(Counter(completed_waits))
    return results


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--rounds", type=int, default=15)
    parser.add_argument("--force-poll", action="store_true")
    args = parser.parse_args()
    if args.rounds < 2:
        parser.error("--rounds must be at least 2")
    with tempfile.TemporaryDirectory(prefix="hermes-terminal-latency-") as directory:
        print(json.dumps(measure(Path(directory), args.rounds, args.force_poll), indent=2))


if __name__ == "__main__":
    main()
