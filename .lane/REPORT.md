# Pantheon session liveness

## Shipped

- The profile-local activity journal records typed model and tool call boundaries, process evidence, file writes, Git changes, and continuation flags. Authenticated `session.activity` reads the current state and recent evidence across a session’s compression lineage. `session.active_list` supplies live sidebar summaries.
- The final-reply guard checks existing completion notifications, live subagent ownership, cron records, standing heartbeats, and active goals before treating a promise as unbacked. It appends one system nudge without rewriting the prompt prefix. Repeated promises leave a stalled flag and visible diagnostic. Both the generic conversation loop and native Codex use the guard.
- The terminal registry’s heartbeat samples output timestamps, CPU deltas, and available write counters. A quiet job with no CPU progress is marked stalled and routed through its owning session’s existing process notification path. Model and tool deadlines use the shared scheduler, and process handoffs move the activity receipt with the job.
- Electron and GPUI show a status pill, activity age, evidence popover, and live session-list dot. Classic CLI and Ink expose liveness in the status line. Classic CLI also shows it in `/status`.

`agent.turn_liveness.false_continuation` defaults to `true`. The background stall window defaults to 300 seconds. The model watchdog uses the smaller of the provider request bound and 600 seconds. The tool watchdog uses the executor budget, with a 900-second fallback. `process_stall_s`, `model_bound_s`, and `tool_bound_s` override the three windows. Zero disables the corresponding watchdog. Existing notification preferences still control process-driven wakes.

## Verified

All Python runs used the lane’s `venv-ci/bin/python`, a private home and temp directory, and synthetic sessions, model responses, repositories, and jobs.

```sh
scripts/run_tests.sh -j 10 tests/agent/test_session_liveness.py tests/agent/test_codex_app_server_integration.py \
  tests/agent/test_codex_app_server_event_bridge.py tests/agent/test_reasoning_only_stop_persistence.py \
  tests/terminal_backends/test_process_liveness.py tests/tools/test_process_registry.py \
  tests/tools/test_process_heartbeat.py tests/gateway/test_session_activity.py \
  tests/gateway/test_authority_active_list.py tests/tui_gateway/contracts/test_generated.py
```

220 passed and four Windows-only tests skipped. The suite includes the one-retry cap, a legitimate notifying job, a real SIGSTOP freeze, Git files and commits, and authenticated reads across two private profiles.

```sh
scripts/run_tests.sh -j 10 tests/agent/test_activity_baseline_fixture.py \
  tests/tools/test_process_checkpoint_worker_handoff.py tests/tools/test_subagent_process_handoff.py
```

Five passed on the branch. The two compatibility-only regression cases were also run against a source archive of `9ca9493deb`. Both failed there as expected. The fake model made one request where two were required, and the stopped job still reported `status: running`. The temporary compatibility fixture and logs are in the lane work directory.

```sh
scripts/run_tests.sh -j 10 tests/hermes_cli/test_cli_status_bar.py tests/hermes_cli/test_cli_status_bar_goal.py \
  tests/gateway/test_session_process_lineage.py tests/tools/test_file_tools.py \
  tests/terminal_backends/test_process_liveness.py
```

79 passed and two Windows-only tests skipped. The prior tool-heartbeat and contract regression run passed 112 tests. `$HERMES_PYTHON scripts/check` ran 25 checks. The final failed check set matched the base run, and the normalized code-health finding comparison had no additions. The inherited failures were `footguns`, `no-tmp`, `detached-spawns`, `install-root`, `config-readers`, `desktop-design-tokens`, `ruff`, and `health`. `git diff --check` passed.

## Remaining verification and limits

- `npm --prefix apps/desktop run typecheck` and `npm --prefix ui-tui run typecheck` stopped with `tsc: command not found`. `npm --prefix apps/desktop test -- --run src/app/chat/sidebar/virtual-session-list.test.tsx` stopped with `vitest: command not found`.
- `cargo test --locked --manifest-path apps/desktop-gpui/Cargo.toml --no-default-features --lib` stopped in the private offline cache with `no matching package named 'async-channel' found`. Rustfmt parsed the modified Rust sources and checked the new view module. Desktop rendering and interaction still need runtime verification with dependencies available.
- Freeze classification requires trustworthy host CPU counters. Jobs without those counters still carry available output evidence. Git receipts cover observed changes in the local session worktree at turn boundaries. The API returns a bounded recent view of the append-only journal.
