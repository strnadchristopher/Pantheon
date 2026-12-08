# Pantheon lifecycle refactor

The lane implementation is in `0c46fcd168` on `noah/statemachines`, authored by Noah <noah@local>. [The state-machine inventory](state-machines.md) records sources, transitions, reachable intermediate states, risk, conversion value, and deferred owners.

## Shipped

- Canonical admission writes and gateway producer-turn delivery use checked phases. Admission validation runs alongside the original SQLite epoch, generation, ownership, and replay fences. The steering rollback still requires the in-flight steering outcome.
- Background completion publication has one claimant and retains the waiter's publication barrier. Gateway approvals distinguish answers, timeout, and withdrawal, including the interrupt race and the synchronous notifier seam. Cron attempt transitions enforce legal sources while keeping the original compare-and-set and receipt recovery contracts.
- Electron uses checked phases for shared gateway sockets, the connecting overlay, composer suggestion selection, and fork update/install/restart. GPUI uses checked boot, composer submission, and overlay/sidebar-sheet state. The CLI, wire values, persisted record and draft shapes, and plugin interfaces were preserved.
- Code health diagnoses raw status comparisons in converted Python and TypeScript owners. Each diagnostic names the enum or phase constant and the associated transition path. Rust states use enums with no string-comparison interface.

## Verification

Commands ran from the lane worktree using the supplied Python interpreter and a disposable home. Logs are in `~/.cache/noah-lanes/work-statemachines`.

| Command | Result |
|---|---|
| `$HERMES_PYTHON scripts/check --base 9ca9493deb` | The code-health ratchet reported **0 blocking, 0 advisory** over 36 measured lane files. The existing full-tree guard failures remained. See `health-lane-verified.log`. |
| `$HERMES_PYTHON scripts/check` | **25 checks**, with the same findings as the clean base. The merge-base health check reported **27 blocking and 3 advisory** findings on both revisions. Existing failures were footguns, no-tmp, detached-spawns, install-root, config-readers, desktop-design-tokens, Ruff, and health. See `health-base.log` and `health-verified.log`. |
| `scripts/run_tests.sh -j 10 tests/cron/test_execution_state.py tests/cron/test_execution_ledger.py tests/cron/test_execution_progress_stamp.py tests/cron/test_scheduled_occurrence.py tests/cron/test_live_firer_receipt_recovery.py tests/cron/test_canonical_receipt_bookkeeping.py tests/cron/test_scheduler_cron_session_isolation.py` | **48 passed**. See `cron.log`. |
| `rustc --edition 2024 --test apps/desktop-gpui/src/workspace_lifecycle.rs -o ../work-statemachines/workspace-lifecycle-tests` followed by the test binary | **3 passed**. `rustfmt --edition 2024 --config skip_children=true --emit stdout` also parsed each changed Rust source. See `gpui-rustc.log`. |
| `CARGO_NET_OFFLINE=true cargo test --locked --manifest-path apps/desktop-gpui/Cargo.toml --no-default-features --lib` with private Cargo home and target | Exit 101, `error: no matching package named async-channel found`. The native crate and app build remain unverified. See `gpui-cargo.log`. |
| `npm --prefix apps/desktop test -- src/store/gateway-connection-lifecycle.test.ts` | Exit 127, `sh: line 1: vitest: command not found`. The workspace dependencies are absent. See `electron.log`. |
| `pnpm --dir apps/shared exec vitest run src/gateway-connection-state.test.ts src/json-rpc-gateway-connect.test.ts` | `ERR_PNPM_RECURSIVE_EXEC_FIRST_FAIL`, `Command "vitest" not found`. See `shared-vitest.log`. |
| `node --import ../work-statemachines/node-test-register.mjs --test apps/shared/src/gateway-connection-state.test.ts apps/desktop/electron/fork-update-state.test.ts apps/desktop/src/components/connecting-overlay-state.test.ts apps/desktop/src/app/chat/composer/hooks/composer-highlight-state.test.ts` | **6 passed**. A scratch-only loader registered these tests with Node instead of Vitest and transpiled with the repository's pinned TypeScript. Assertions were unmodified. The run exercised the actual gateway client with synthetic sockets and the actual Electron updater with a synthetic staged build and fake restart callback. See `node-tests.log`. |
| Pinned `tsc --ignoreConfig --noEmit --strict --target es2022 --module nodenext apps/shared/src/json-rpc-gateway.ts apps/desktop/electron/fork-update-state.ts apps/desktop/src/components/connecting-overlay-state.ts apps/desktop/src/app/chat/composer/hooks/composer-highlight-state.ts` | Exit 0. See `state-typecheck.log`. |
| `git diff --check` | Exit 0. |

The final Python run used the same per-file runner at `-j 10` and placed its temporary roots inside the lane scratch directory. The canonical shell entry hardcodes the runner's Linux scratch root under `/var/tmp`, despite `TMPDIR`. Earlier shell-runner attempts used those per-test directories. The final run set a private `HOME` and let fixtures set `HERMES_HOME`; no test used live Hermes content.

```bash
env -u HERMES_HOME "$HERMES_PYTHON" -c 'import os; from pathlib import Path; from scripts import run_tests_parallel as runner; runner._runner_scratch_root = lambda: str(Path(os.environ["TMPDIR"]).resolve()); raise SystemExit(runner.main())' -j 10 \
  tests/approval \
  tests/gateway/test_producer_turn_phase.py tests/gateway/relay/test_relay_native_turn_lifecycle.py \
  tests/gateway/test_approval_card_request_binding.py tests/gateway/test_discord_approval_lifecycle.py \
  tests/gateway/test_approve_deny_commands.py \
  tests/terminal_backends/test_process_publication_state.py tests/terminal_backends/test_process_registry_completion_races.py \
  tests/terminal_backends/test_process_registry_list_exit.py tests/terminal_backends/test_process_checkpoint_readopt.py \
  tests/tui_gateway/test_approval_cancelled_on_reap.py \
  tests/cron/test_execution_state.py tests/cron/test_execution_ledger.py tests/cron/test_execution_progress_stamp.py \
  tests/cron/test_scheduled_occurrence.py tests/cron/test_live_firer_receipt_recovery.py \
  tests/cron/test_canonical_receipt_bookkeeping.py tests/cron/test_scheduler_cron_session_isolation.py \
  tests/persistence_sqlite/authority tests/persistence_sqlite/workers \
  tests/scripts/test_code_health_state_comparisons.py tests/scripts/test_code_health_identity.py tests/scripts/test_code_health_rules.py
```

The final Python run exited 0 across **170 files, 4,208 passed, 0 failed, 1 skipped**. The skip was Windows-only. The runner reported one timing flake in `test_approval_detection_backtracking.py::test_blank_line_heredoc_finishes_end_to_end`, which passed on its built-in retry. See `python-all-verified.log`.

The five new Python state-matrix files failed at import on the archived base because the transition APIs were absent. The eight lint witnesses also failed on base, where no matching rule was reported. See `base-new-tests.log`. An earlier parallel run failed the unchanged `TestLaunchctlGatewayLifecycle::test_quote_spliced_verbs_detected` assertion. The isolated rerun passed on both base and head. Another private-runner attempt hit the test home guard before entering the relay scenario because it inherited a disposable but already-bound `HERMES_HOME`. Unsetting that variable resolved it and the unchanged relay suite passed all ten cases. See `approval-quote-rerun.log`, `backend-base-quote.log`, and `relay-lint-private.log`.

The first `scripts/check` invocation automatically fetched its pinned TypeScript into the disposable tool cache. That bootstrap is part of the existing checker. Later checks reused only that cache, with npm offline. After verification I moved the bootstrap out of the active tool cache into the lane scratch artifacts. The Electron and GPUI dependency sets were left unprovisioned.

## Remaining

- The inventory covers the reviewed clusters and indexes broad static candidates. It does not certify that every implicit machine in the fork was found.
- The conversions focus on admission and delivery, publication, settlement, and the listed desktop phases. The local TUI session-dictionary lifecycle, full process spawn/recovery lifecycle, adapter retry policies, remaining pooled connection ownership, and unrelated workflow machines remain as documented in the inventory.
- Desktop runtime parity, the full Electron Vitest suite, and the locked GPUI build need their pinned dependency sets. The session-activity and janitor lanes were left to their respective owners.
