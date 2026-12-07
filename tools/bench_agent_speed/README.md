# Hermes local terminal latency

fastsh waits on the Windows process handle and gives the output readers a separate grace period. Hermes adapts the process wait to Linux using a pidfd for the process it already started, alongside the existing periodic checks for interrupts, timeouts and yield requests. The normal terminal handler still runs native Bash with its startup and snapshot scripts. Hermes uses the existing polling wait if pidfds are unavailable or denied. If the process exits during a polling interval, the hard drain cutoff remains two seconds after the scheduled poll. EOF and the existing idle cutoff can finish the drain sooner. [Pinned fastsh Windows runner](https://github.com/QwinkleTee/fastsh/blob/57e79e390f929c9c7e908726b9a6d6493b14c919/src/runner_win.rs#L894-L941)

fastsh also avoids shell startup for built-in commands, batches independent requests, and applies a 150 ms grace period to orphaned pipes. Its published microbenchmarks report roughly 0.1 ms for a tiny built-in on Windows and 198 ms for a workload with an orphaned pipe. Those measurements use different workloads and include mechanisms outside the scope of this change. This implementation uses Python and Linux readiness APIs. It incorporates no upstream source code. [Pinned fastsh README](https://github.com/QwinkleTee/fastsh/blob/57e79e390f929c9c7e908726b9a6d6493b14c919/README.md) · [Upstream benchmarks](https://github.com/QwinkleTee/fastsh/blob/57e79e390f929c9c7e908726b9a6d6493b14c919/BENCHMARKS.md) · [MIT license](https://github.com/QwinkleTee/fastsh/blob/57e79e390f929c9c7e908726b9a6d6493b14c919/LICENSE)

## Reproduction

From the repository root on Linux, set `BENCH_PYTHON` to a Python interpreter with this checkout’s dependencies already available. Run the commands sequentially. The script creates a temporary HOME, Hermes home, and workspace, and validates every returned exit code and output. `--force-poll` disables the pidfd capability inside this benchmark process and exercises the production fallback.

```sh
bench_python="${BENCH_PYTHON:-python3}"
env -i PATH=/usr/bin:/bin LANG=C.UTF-8 TZ=UTC PYTHONDONTWRITEBYTECODE=1 \
  "$bench_python" -m tools.bench_agent_speed.terminal_latency --rounds 8
env -i PATH=/usr/bin:/bin LANG=C.UTF-8 TZ=UTC PYTHONDONTWRITEBYTECODE=1 \
  "$bench_python" -m tools.bench_agent_speed.terminal_latency --rounds 8 --force-poll
```

The benchmark reports the wait mode for each completed call. A pidfd run fails if a completed command fell back to polling or if none of the waits woke on exit notification. `pidfd_without_wakeup` means the pidfd was available and the process was already observed to have exited by the next poll. To compare with base `195ce514c23500da04e239b8308a16d678d699d5`, retain this benchmark script and run the second command with the base backend files.

The timer surrounds the registered `terminal` handler dispatch. Cold means the first dispatch in a fresh process after the terminal module has loaded, with a new local session. Warm calls reuse that session and launch a fresh Bash per call. The independent file reads are separate sequential tool calls. The paced process has a controlled 260 ms pause to expose polling delay. One inherited-pipe case holds stdout open silently for 800 ms. The active-pipe parent is ready after 260 ms. The benchmark releases it to fork and exit at the start of a polling interval of at least 100 ms, then checks every 10 ms line through the sentinel at 2.04 s. The release makes the sentinel fall inside the original cutoff under normal scheduling. With a free-running parent, an exit near the end of a polling interval may put that sentinel outside the cutoff even on base. All files and commands are local. The timings measure terminal dispatch only.

## Results

Linux x86_64, kernel 6.12.117, Python 3.11.15. The eight-round comparison ran base, corrected pidfd, and corrected forced polling in that order. Warm cells show median and p95 in milliseconds.

| Workload | Calls per run | Base polling | Corrected pidfd | Corrected forced polling |
| --- | ---: | ---: | ---: | ---: |
| First dispatch | 1 | 1567.30 | 1585.78 | 1466.36 |
| Short Bash `printf` | 32 | 26.65 / 33.93 | 22.92 / 30.64 | 23.36 / 30.41 |
| Independent file reads | 32 | 28.57 / 37.77 | 24.61 / 32.00 | 25.48 / 31.78 |
| Nonzero exit and recovery | 16 | 23.36 / 35.89 | 22.30 / 30.13 | 22.72 / 32.06 |
| Paced process | 8 | 412.50 / 416.23 | 295.59 / 308.01 | 408.81 / 410.31 |
| Silent inherited pipe | 8 | 352.51 / 359.33 | 353.84 / 359.71 | 345.23 / 352.65 |
| Active inherited pipe | 8 | 2452.73 / 2461.28 | 2345.47 / 2461.90 | 2453.16 / 2458.94 |
| Warm total including active pipes | 104 | 27.88 s | 26.17 s | 27.59 s |
| Warm total excluding active pipes | 96 | 8.35 s | 7.18 s | 7.96 s |

All three modes returned every expected byte of tool output through all eight active-pipe sentinels. The pidfd run recorded 106 exit notifications, including cold session bootstrap. Each polling run had 106 polling waits. Invoking the benchmark in pidfd mode against the base was rejected when the first call reported polling.

The paced workload isolates the gain from waking before the next poll. The active-pipe timings include the synchronization delay before fork and the descendant’s 2.04 s runtime. Cold startup and short calls vary with host load, and the silent inherited pipe still spends about 300 ms in the idle drain. These results describe this Linux fixture mix and terminal dispatch.
