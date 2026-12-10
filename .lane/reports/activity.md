# Activity lane report

Implemented on `7d3bf598d3`. No Electron source was edited, no agents were launched, and nothing was pushed or installed into the running desktop.

Implementation: `68b39b2cf7` (`feat(gpui): add session activity stack and expandable activity rows`).
Acceptance fixtures: `38d4b0f53b` (`test(gpui): cover live activity and reopened session snapshots`).

## Items

| Item | Status | Commit | Verification / screenshots |
| --- | --- | --- | --- |
| 1. Subagent bars | done | `68b39b2cf7` | Two individual bars; automatic summary above two workers; expandable trace and bounded `subagent.tail`; confirmed `subagent.interrupt`; per-worker 180ms entry/exit; session-owned `subagent.list` snapshot on attach and periodic refresh. `terminal_subagent_cannot_be_revived_and_patches_keep_identity`, `nullable_legacy_snapshot_and_hidden_tool_carriers_are_safe`. `activity-two-subagents.png`, `activity-three-subagents.png`, `activity-three-expanded.png`, `activity-expanded-subagent.png`, `activity-subagent-stopped.png`, `activity-reopened-subagents.png`. |
| 2. Background result rows | done | `68b39b2cf7` | Machine notices route before user-bubble rendering, including live automation headers. Collapsed report with duration and expandable Markdown. Recognizes Electron's eight machine-notice kinds, legacy string metadata, and failed-count metadata. `persisted_machine_notices_and_tool_arguments_survive_hydration`. `activity-result-collapsed.png`, `activity-result-expanded.png`, `activity-glass-result-expanded.png`. |
| 3. Tool rows | done | `68b39b2cf7` | Live generating/start/complete handling; running indicator, status and known duration; argument summary; bounded, scrollable args/results. Completed adjacent calls group, including across hidden argument carriers. Earlier groups stay collapsed during another turn. Tool events arriving before admission wait behind the submitted user row. `a_new_turn_keeps_earlier_tool_groups_collapsed`, `persisted_machine_notices_and_tool_arguments_survive_hydration`, acceptance's admission-order and expansion-height assertions. `activity-tools-running.png`, `activity-tools-done.png`, `activity-tools-grouped.png`, `activity-tools-expanded.png`. |
| 4. Todo shelf | done | `68b39b2cf7` | Revision-ordered `todo.updated`, `tool.complete` todo snapshots, and resume `todo_state`; progress and expandable capped checklist. `todo_snapshot_is_revision_ordered`, `test_live_stack_can_be_recovered_without_replaying_start_events`. `activity-todo-shelf.png`, `activity-reopened-subagents.png`. |
| 5. Background processes | done | `68b39b2cf7` | Session-scoped `process.list`, terminal output/close events, bounded output tail, and confirmed `process.kill`. Stop failure retains work with retry feedback. `test_live_stack_can_be_recovered_without_replaying_start_events`, acceptance checks running-process count reaches zero. `activity-background-process.png`, `activity-process-stopped.png`. |
| 6. Made changes / worktree | done | `68b39b2cf7` | Branch, changed-file count and total +/−; expandable review with worktree path and per-file +/−. Added only `/api/git/status` and `/api/git/review/list` GETs to the existing private HTTP bridge; profile and exact cwd remain bound to the read. Rejects stale reads after cwd changes. `test_git_activity_reads_use_the_owning_profile_and_exact_worktree`, `test_git_mutations_are_not_added_to_the_activity_bridge`. `activity-made-changes.png`. Full diff viewer is not implemented (stretch goal). |
| 7. Older backend degradation | done | `68b39b2cf7` | Optional read errors do not create global banners; unavailable subagent/process/Git snapshot reads are suppressed until reconnection (expanded transcript tails may retry). Nullable legacy fields and absent metadata are accepted; unknown events are ignored. Event-fed work remains usable when an optional snapshot route is absent. Controls retain explicit failure feedback. Legacy wire coverage is in the activity-state tests; missing-route behavior was reviewed in `finish_status_stack`. |

## Integration contract

The exact stable transcript hook is in `apps/desktop-gpui/src/activity_rows.rs`:

```rust
pub fn render_background_result(
    msg: &hermes_desktop_gpui::wire::Message,
    palette: &crate::theme::Palette,
    cx: &mut gpui::Context<crate::workspace::Workspace>,
) -> gpui::AnyElement
```

Call it for `hermes_desktop_gpui::activity_state::machine_notice(msg)`. The local `ui.rs` hook already does this. `render_md_block` became `pub(crate)` to share the actual Markdown renderer. `render_tool_rows` is the companion tool renderer; `visible_indices` suppresses only represented group siblings and hidden scaffolding. Keep these projections together when merging transcript changes.

New modules: `activity_state.rs` (library wire models/projections/tests), `status_stack_state.rs` (workspace transport and state hooks), `status_stack_ui.rs` (composer shelf), and `activity_rows.rs` (transcript activity). `composer_ui.rs` has one additive stack call. `wire.rs` adds optional metadata, tool fields and todo snapshots. No shared `UiSettings` contract changes.

Subagent/process events retain profile, session, authority and replay checks, but bypass the parent-turn generation check: child work can finish after the parent begins another turn. Terminal child identities cannot revive from late progress.

## Validation

- `cargo test --locked --manifest-path apps/desktop-gpui/Cargo.toml --no-default-features --lib`: **114 passed**.
- `cargo test --locked --manifest-path apps/desktop-gpui/Cargo.toml --bin hermes-desktop-gpui`: **6 passed**.
- `scripts/run_tests.sh apps/desktop-gpui/scripts/test_activity_routes.py apps/desktop-gpui/scripts/test_activity_fixture.py apps/desktop-gpui/scripts/test_fixture_native.py`: **8 passed**.
- `python scripts/check`: **26 checks passed**, including typing and the code-health ratchet.
- Locked release build and `--features full-shell` binary check: **passed**. Five existing MVP warnings remain; the new modules add none.
- `git diff --check`: **passed**.
- New modules pass standalone `rustfmt --check`. Ran the requested `cargo fmt`, then restored its unrelated changes to respect the lane's shared-file constraints. Whole-crate `cargo fmt --check` still fails on pre-existing formatting drift (first failure: untouched `frontend_switch.rs`). An isolated copy of that file from `7d3bf598d3` also fails the same formatter. This quality-bar limitation remains unresolved.
- The Git-route regression test was run against main's original `workflow_routes.py`: it fails with `unsupported_request` for both new reads; it passes with the implementation.
- Rendered acceptance **passed**, including close/reopen while workers run, real expansion assertions for reports/tool groups/arguments, both stop controls, and the required final `shell-quota-refreshed.png`.

Final artifact directory:

`/home/christopher/.cache/pantheon-polish/lanes/activity/acceptance.BBlSXBWs`

Dark and Archie Glass were exercised with a synthetic palette inside the disposable fixture HOME. Screenshots were opened and inspected; the early title truncation, admission ordering, stale click positions and clipped review capture were corrected. No real wallpaper, private conversations, installed backend, or live model was used. Actual wallpaper composition / blur quality across arbitrary real wallpapers and deployment against an older installed backend remain unverified.

The supplied `recon.out.md` was absent; `recon.md` contained the recon assignment rather than its results. The Electron implementations and gateway contracts were read directly. The acceptance shell also needed its pre-MVP rail assertions adapted to the deliberately hidden MVP surfaces; those features remain hidden.
