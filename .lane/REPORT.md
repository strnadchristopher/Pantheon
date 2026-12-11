# Round 5: the release candidate against the repository's pre-push check

Branch `noah/r5`, from `01baa1fbd02`. (The previous `.lane/REPORT.md`, the integration report, is in history at
`231de220cd1`.) An earlier run of this task stopped before it committed or changed anything, so this run started
fresh.

## Result

`scripts/check --base origin/main` on Archie for the final code commit `19177f2e55d`:

```
code health: 30 files vs 483c163161a2: 0 blocking, 1 advisory (10.2s)

scripts/check: 26 checks, ok
```

At the start it ended with `26 checks, FAILED: ty, ruff, health`: 35 new ty errors, 2 ruff errors, and 23 blocking
plus 2 advisory health findings.

Commits:

- `9919d67e399` test(gateway): the session assist tests wait for the turn to settle, not the clock
- `016516b18e6` fix: round 5 passes the pre-push type, lint and health gates
- `19177f2e55d` refactor(gpui): fixture sub-handlers dispatch through one loop

## The enhancer test failure: a timing dependence in the test; the product code was right

`test_enhancer_passes_through_rewrites_and_fails_open` sends `i1` and then, at once, `i2` (`fix that crash…`) with
`enhance=True`. In the test owner, admitting `i1` starts a turn that fails almost at once (the owner has no live
route), but for a moment the admission is `started`, so the session's `execution_state` is `running`.
`gateway/session_assist._prepare` reads that state after a few thread hops. If it catches the moment, it passes
`running=True` to the enhancer. `prompt_enhancer.skip_reason` then returns `"steering"`: a prompt sent while a turn
runs is a follow-up that queues or steers, and goes as typed. In that case the helper is never called.

Proof: a temporary probe (not committed) recorded the `running` argument the enhancer got for `i2`, over 15 runs on
Noah. In 4 of them it was `True` and the sent text was the typed text, which is exactly the Archie failure. In the
other 11 it was `False` and the rewrite went through.

**Product code:** I found no case where a rewrite that arrived in time is dropped.

- In real use, a prompt sent while the previous turn runs really is a follow-up, and sending it as typed is the
  documented design.
- The deadline loop in `helper_model.complete` returns any answer that `concurrent.futures.wait` reports before the
  deadline.

Nothing in the product changed for this.

Possible issue, not changed: helper calls share one 4-worker pool. A route that hangs (for example the Claude CLI)
holds its worker until the call returns. If four calls hang, a later call queues and can reach its deadline without
having run. The old test fakes also left `time.sleep(3)` threads in that pool for following tests. The new fakes
release their threads at teardown.

**Test fix (`tests/gateway/test_session_assist.py`):**

- `submit()` waits until the session has no pending admissions (`async_wait_until`) before it returns, so every
  prompt is one typed after the previous turn finished, which is what these tests mean.
- The two `asyncio.sleep(0.2)` calls now wait for `session_assist._RECHECKS` (the project re-check task) to empty.
- The two `asyncio.sleep(0.05)` calls in the unread test now wait until the wall clock has passed the read
  watermark. `last_active > last_read_at` compares wall-clock stamps, so that is the real condition.
- The slow fake helper blocks on a `threading.Event` that the fixture sets at teardown. It no longer uses
  `time.sleep(3)`.

**Test fix (`tests/agent/test_session_assist_parts.py`):** the hedging test's slow route and the deadline test's
late route block on Events, released in `finally`. The hedging test no longer asserts `ms < 900`: the stuck route
never answers, so a `claude-1` answer already proves the hedge.

With the fix, the enhancer test passed 20 of 20 repetitions (temporary parametrized file, not committed). Before
the fix it failed about 1 run in 4.

## Each class of finding, and its fix

| Gate | Findings | Fix |
| --- | --- | --- |
| ty | `agent/auto_route.py` 174–177 (verdict `project` may be `None`) | Narrowed with `isinstance`; an unknown `match` reads `"none"` as before. |
| ty | `agent/helper_model.py:196` (`create_client` may return `None`) | Raises `HelperUnavailable`, so the next route is tried. |
| ty | `gateway/session_assist.py:330` (`get_project` may return `None`) | A project gone right after creation resolves to "no project". |
| ty | `hermes_cli/session_assist_db.py:59` (initializer returned a Cursor) | A named `_initialize(conn) -> None`. |
| ty | `tui_gateway/methods_helper.py` (6), `methods_projects.py:114`: `_ok`, `_err`, `_load_cfg`, `_write_config_keys` | These modules are rebound onto `server.py`'s globals at install (`bind_module`). Each line takes the repo's existing suppression, `# ty: ignore[unresolved-reference]  # rebound onto server.py globals`, as in `methods_vault.py` and `methods_config_set.py`. |
| ty | `real_pair_acceptance.py` pipes, `Journey.window`; `real_pair_bridge.py` pipes and regex match; `r5_acceptance.py` flag directory | Pipes are held as checked locals; asserts state the invariant (`restart()` follows `launch()`, `journey()` sets the flag directory); the bridge exits with a message if the bootstrap names no fixture size. |
| ty | `real_pair_backend.py`: `log_message` override, 7 monkeypatched subscription edges | `log_message(self, format, *args)` matches the base class. The fakes are installed with `setattr` from one table: they are deliberate stand-ins, not same-typed implementations. |
| ruff | `capture_output`, unused `b` | Fixed as suggested. |
| health CC | `Fixture.r5_request` 35 > 20 (new code) | A method → (handler, needs-row) table, one small method per verb. The largest is `r5_mutate` (CC 9). |
| health CC | `Fixture.request` 40 > 39 (its value on main) | The stored `session.list` branch became `stored_list()`. The three "try a sub-handler" early returns (composer, shell, round 5) became one loop, back to 39. The order is unchanged except that `client.capabilities` is now checked after `r5_request`, which never handles it. |
| health FILE_LINES | `hermes_cli/config_defaults.py` 2957 > 2953 | `auxiliary.title_generation` (existing code) moved to the existing topic module `config_defaults_auxiliary.py` as `_title_generation()`, now at 2943 lines. I checked that `DEFAULT_CONFIG` equals main's apart from the new `auxiliary.helper`, with the same key order. |
| health HX013 | 6 wall-clock sleeps in the two test files | See above. Also one sleep the detector missed: `__import__('time').sleep(2)` in the deadline test. |
| health HX005 | `real_pair_backend.py` and `real_pair_bridge.py` read argv or env at import | The backend resolves `control_dir()` and `hermes_home()` at call time. Its "home is under the control directory" guard now runs first in `main()`, and is a `SystemExit` rather than an `assert`. The bridge became `drop_fixture()`, `log_frames()` and `main()`. |
| health HX006 | `Backend.stop` reaps without a timeout; bridge `child.wait()` | `wait(timeout=10)` after SIGKILL. The bridge waits 30 s for its child after EOF, then kills it and reaps. |
| health BLE001/S110 | `r5_acceptance.session_list`; `real_pair_acceptance` `soft_wait`, `helper_setting`, the step loop, and the failure-shot `pass` | Narrowed: `Unavailable` (re-raised as an AssertionError `from` it); `soft_wait` catches `(Unavailable, LookupError, TypeError)`, a timeout or a frame without the shape a predicate reads; the driver failures `(RuntimeError, AssertionError, OSError, SubprocessError)`, with the failure-shot error now printed instead of passed over. The step loop keeps a catch-all, with an allow-comment (below). |
| health F841 | unused `b` | Removed. |
| health HX012 (advisory) | raw `threading.Thread` | `real_pair_backend.py` uses `spawn_context_thread` for the fake-model server. Not changed: `real_pair_acceptance.Gateway` reads a pipe in a process that does not import the tree. Advisory only. |

## Allow-comments I added

One:

- `apps/desktop-gpui/scripts/real_pair_acceptance.py` (step loop in `main`):
  `# health: allow BLE001 -- the journey's step boundary: any failure is a failed check, its traceback goes to
  fail-<step>.txt, and the next step runs`.
  - Why: this is the journey's deliberate catch-all boundary. A step that dies of anything is recorded as a failed
    check, with its full traceback written to `fail-<step>.txt`, and the next step runs. The rule asks a catch-all
    to re-raise or log the traceback; this one writes it to a file the detector does not recognise.

Also, not health allows: the seven `ty: ignore[unresolved-reference]` lines for names rebound onto `server.py`
globals, in the form the repository already uses.

The other five allow-comments in the check's list were there before this run (round 5 code, unchanged).

## Tests

Three local runs in a row (Noah) of the round's tests plus the touched aux-config tests:
`tests/gateway/test_session_assist.py tests/agent/test_session_assist_parts.py
tests/gateway/test_stored_picker_open_chats.py tests/tui_gateway/contracts apps/desktop-gpui/scripts/test_r5_fixture.py
tests/hermes_cli/test_aux_config.py`. Each run: 9 files, 118 passed, 0 failed.

Three runs in a row on Archie (`acheck --tests`, the same files, 24 workers, committed `19177f2e55d`):

```
=== Summary: 9 files, 118 tests passed, 0 failed (100% complete) in 13.2s (24 workers) ===
=== Summary: 9 files, 118 tests passed, 0 failed (100% complete) in 13.1s (24 workers) ===
=== Summary: 9 files, 118 tests passed, 0 failed (100% complete) in 12.7s (24 workers) ===
```

The real-pair and fixture scripts changed, so both journeys ran on Archie (through `ax`, from this worktree at
`19177f2e55d`). Gateway behaviour did not change.

- Real-pair journey (`run-real-pair`): `SUMMARY 90 passed, 0 failed`. Artifacts:
  `/home/christopher/.cache/pantheon-r5/integ/real-pair.6ah8gHkk`.
- Fixture journey (`bash $LANE_DIR/acc`): `Gamescope shell acceptance passed`. Artifacts:
  `/home/christopher/.cache/pantheon-r5/integ/acceptance.KKYuPYvY`.
- Rust: no Rust changed in this run, so the cargo tests were not rerun. The release build was rebuilt
  incrementally for the real-pair run.

## Still failing

Nothing that I know of. HX012 for `real_pair_acceptance.Gateway` stays as an advisory.
