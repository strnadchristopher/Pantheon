# Backend Polish Lane Report (`noah/polish-backend`)

Base commit: `origin/main` (`7d3bf598d3`).

> **Git commit status (`blocked` by sandbox)**: Running `git commit` inside this worktree fails with `fatal: Unable to create '/home/christopher/GitHub/hermes-agent/.git/worktrees/polish-backend/index.lock': File exists.` because the worktree's `.git` admin directory lives outside the sandbox. Per `.lane/BRIEF.md`, all changes are left uncommitted in the worktree for host-side commit/review.

---

## 1. Item Status Summary

| Item | Status | Summary |
|---|---|---|
| **Contract 1**: `session.list` `archived` filter (`exclude` \| `only` \| `include`) | **done** | Default `"exclude"` preserves existing behavior across `tui_gateway`, canonical gateway `AuthorityConnection.list_sessions`, and stored session listings; `"only"` and `"include"` wired end-to-end with cursor digest isolation. |
| **Contract 2**: `session.list` `picker: true` omits empty sessions in SQL | **done** | Added partial index `idx_messages_user_session` on `messages` (`role = 'user'`, visible, active or compacted) and lineage-aware `require_user_message` SQL filter + live-listing `has_user_message` check. |
| **Contract 3**: `session.create` (`source: "gui"`) leaves no visible empty row before first prompt | **done** | Keeps durable `request_id` admission/idempotency and Electron create flow untouched; excludes empty untitled `source="gui"` rows (no user message, no pending admission) from listings until a user turn arrives. |
| **Contract 4**: 24h inactive chat auto-archive sweep | **done** | `AUTO_ARCHIVE_INACTIVE_SECONDS = 86400` with test seam, gated on per-profile `desktop/ui-settings.json` `auto_archive_inactive` (default `true`), never archives pinned, cron/system, subagent children, running turns, compression locks, pending admissions, or open tabs; runs in gateway housekeeping and `tui_gateway` reaper. |
| **Contract 5**: Safe empty-untitled cull + `hermes sessions prune-empty` | **done** | Maintenance lister/pruner (`list_empty_untitled_sessions`, `prune_empty_untitled_sessions`), CLI subcommand (`hermes sessions prune-empty`, dry-run by default, `--yes` to delete, `--json`, live-owner routing), and gateway `session.prune` (`empty_untitled`). |
| **Subagent Pre-warm 1**: Opt-in phase timing + stub benchmark | **done** | Opt-in timing (`parent_agent._subagent_timing_enabled`, `HERMES_SUBAGENT_TIMING=1`, or `delegation.phase_timing: true`) logs at debug level and attaches `phase_timings` on child result entries; benchmark added at `scripts/bench_subagent_spawn.py`. |
| **Subagent Pre-warm 2**: Warm pool of 2 (`delegation.prewarm`) + `_last_resolved_tool_names` isolation | **done** | Per-`(profile, fingerprint)` pool of 2 (`delegation.prewarm: true`, `delegation.prewarm_count: 2`), exclusive lease, async background refill, multi-signal invalidation, safe non-secret/non-session precompute, workspace context-file `(cwd, mtime)` cache, and ContextVar isolation of `tools.schemas._last_resolved_tool_names`. |
| **Subagent Pre-warm 3**: Unit tests + AFTER benchmark | **done** | Added `tests/agent/test_subagent_prewarm.py`; captured BEFORE/AFTER benchmark numbers; re-ran all focused suites. |
| **Git commits** | **blocked** | Sandbox denies lock creation in main repo `.git/worktrees/polish-backend/index.lock`. |

---

## 2. Contracts for GPUI Lanes

### 2.1 `session.list`

Both RPC surfaces support `archived` and `picker`:

- **Canonical Authority (`tui_gateway/contracts/canonical_sessions.py` -> `CanonicalListParams`)**:
  - `scope`: `"live" | "stored"` (default `"live"`)
  - `limit`: `int` (default `200`)
  - `title`: `str | None = None`
  - `include_hidden`: `bool = False`
  - `workspace`: `str | None = None`
  - `picker`: `bool = False`
  - `chats_only`: `bool = False`
  - `query`: `str | None = None`
  - `cursor`: `str | None = None`
  - `archived`: `"exclude" | "only" | "include"` (default `"exclude"`)
  - **Response (`CanonicalListResult`)**: `{ "sessions": [CanonicalSessionListRow, ...], "total": int, "next_cursor": str | None, "has_more": bool }` (when `picker=true`, rows also populate `preview`, `last_reply`, `cwd`, `git_branch`, `workspace`, `last_active_at`, `pinned`, plus `archived`). Invalid `archived` values return `-32602` / invalid-params error. Non-default `archived` or `picker` values are included in the stored `cursor` digest.
- **TUI Gateway (`tui_gateway/contracts/sessions.py` -> `SessionListParams`)**:
  - `title`: `str | None = None`
  - `limit`: `int | None = None`
  - `include_hidden`: `bool = False`
  - `archived`: `"exclude" | "only" | "include"` (default `"exclude"`)
  - `picker`: `bool = False`
  - **Response (`SessionListResult`)**: `{ "sessions": [SessionListRow, ...] }`
- **Filtering semantics**:
  - `archived="exclude"` (default): excludes archived sessions (`archived=0`, matching historical behavior when omitted; gateway also preserves legacy `include_hidden=True` when `archived` is omitted).
  - `archived="only"`: returns only archived sessions.
  - `archived="include"`: returns both active and archived sessions.
  - `picker=true`: requires at least one visible `user` message in the session or its compression lineage (`idx_messages_user_session` partial index in SQL, `has_user_message` on live rows). Live-scope sessions with no user message yet are omitted when `picker=true`.

### 2.2 `session.create` (`source: "gui"`) Empty Draft Behavior & Rationale

- **Params (`CanonicalCreateParams`)**: Unchanged (`request_id`, `source="gui"`, etc.). `request_id` idempotency in `persistence/sqlite/authority/_local.py` and `gateway/session_local.py` is completely preserved.
- **Behavior & Choice Rationale**:
  Instead of creating `source="gui"` rows with `hidden=1` on insert (which broke existing tests in `tests/gateway/test_session_picker_fields.py` that seed `source="gui"` rows directly without `prompt.submit` before listing with `picker=False`, and interacts awkwardly with `Bot Chat` / `archived_only` filters), untitled `source="gui"` sessions with zero user messages and no pending prompt admission are excluded at listing time (when `include_hidden=False`):
  - Stored path: `persistence/sqlite/conversation/_store/sessions.py` (`_empty_gui_draft_exclusion_sql`) checks `NOT (s.source = 'gui' AND COALESCE(NULLIF(TRIM(s.title), ''), '') = '' AND NOT EXISTS <visible user message> AND NOT EXISTS (SELECT 1 FROM session_admissions a WHERE a.session_id = s.id AND a.status IN ('queued', 'started')))`.
  - Live path: `gateway/session_controls.py` omits live rows where `source == "gui"`, `not title`, `not has_user_message`, and `not entry.pending`.
  - Ref implementation mirrored in `tests/contracts/_reference/conversation/sessions_listing.py`.
  - Once a prompt is sent/queued (`session_admissions`) or a user message is stored (or a user sets a title), the session immediately becomes visible in listings without mutating schema or breaking Electron.

### 2.3 Auto-Archive Inactive Chats

- **Settings File**: Per-profile `<HERMES_HOME>/desktop/ui-settings.json`, key `auto_archive_inactive` (JSON boolean; defaults to **`true`** when absent, via `tui_gateway.methods_desktop_ui.auto_archive_inactive_enabled`).
  - Existing RPCs: `desktop.ui_settings.get` -> `{ "settings": {...}, "revision": int }`; `desktop.ui_settings.set` -> `{ "settings": {...}, "revision": int }`.
- **Threshold & Seam**: `session_retention.AUTO_ARCHIVE_INACTIVE_SECONDS = 86400` (24 hours), parameterized on `run_auto_archive_inactive(..., inactive_seconds=...)`.
- **Exclusions**: Archived sessions, compression parents (`compression_parent_id`), pinned sessions (`pinned=1` or pin-continuation lineage), Bot Chat, cron/kanban/tool/oneshot/subagent `source` and `created_source`, `_delegate_from` child metadata, active `session_turn_leases`, `compression_locks`, pending `session_admissions`, and live open tabs / running turn IDs passed via `exclude_ids`.
- **Scheduling**:
  - Gateway (`gateway/run.py`): `_housekeeping_auto_archive_inactive` runs every 5 housekeeping ticks.
  - Desktop TUI Gateway (`tui_gateway/session_reaper.py` + `tui_gateway/ws.py`): daemon sweeper thread `_start_auto_archive_inactive_sweeper` (interval `HERMES_AUTO_ARCHIVE_INACTIVE_SWEEP_S`, default `300` seconds) hooked into `_start_backend_liveness()`.

### 2.4 Empty Untitled Session Cull (`hermes sessions prune-empty`)

- **Maintenance API**:
  - `persistence.housekeeping.maintenance` / `persistence.sqlite.housekeeping.maintenance`: `list_empty_untitled_sessions()` and `prune_empty_untitled_sessions(media_root=...)`.
  - `session_retention.prune_empty_untitled_sessions(store, *, store_home, media_root, sessions_dir=None, dry_run=True)`.
  - Selects only sessions with `message_count = 0`, zero rows in `messages`, empty/null `title`, non-cron `source` / `created_source`, non-subagent (`parent_session_id IS NULL` and no `_delegate_from`), not pinned, not compression parent/child, and no active write guards (`_write_guards_reject`); retires cleanly via `retire_prunable`.
- **CLI (`hermes_cli/subcommands/sessions.py`, `hermes_cli/sessions_cmd.py`)**:
  - `hermes sessions prune-empty [--dry-run] [--yes | -y] [--force] [--json]`
  - Default is dry-run (`--dry-run` wins even if `--yes` is passed). Uses read-only store handle on dry-run and routes through `live_owner()` (`session.prune` with `empty_untitled: true`) when a gateway owns `state.db`.
- **Gateway RPC (`tui_gateway/contracts/canonical.py` -> `SessionPruneParams`)**:
  - Added `empty_untitled: bool | None = None`; regenerated `apps/shared/src/gateway-contract.generated.ts` and `apps/shared/src/gateway-contract.openrpc.json`.

---

## 3. Subagent Pre-warm & Benchmark

### 3.1 Architecture & Invariants (`agent/subagents/prewarm.py`)

- **Config flags**: Registered in `hermes_cli/config_defaults.py` under `delegation`:
  - `"prewarm": True`
  - `"prewarm_count": 2`
  - `"phase_timing": False`
- **Triggers**:
  1. Primary `AIAgent` initialization (`agent/agent_init.py`) asynchronously schedules warming 2 slots when `not side_agent`, `"delegate_task" in agent.valid_tool_names`, and `delegation.prewarm` is enabled.
  2. Child acquisition in `agent/subagents/spawn.py` (`_build_child_agent`) leases 1 matching slot exclusively and schedules background refill back up to `prewarm_count` (`2`) slightly deferred (`50ms` timer, flushed immediately on `wait_for_idle_prewarm`) so background refill does not contend on the Python GIL during the child's 0–35ms spawn-to-first-request window.
- **Safe precompute vs lease-time binding**:
  - **Precomputed in idle slot (`PrewarmedChildSlot`)**: warmed lazy imports (`run_agent`, `agent.*`, `tools.*`, `hermes_cli.lifecycle`) + `environment_probe` + `discover_builtin_tools()`/`discover_plugins()`, cloned child tool schemas + `valid_tool_names`, scrubbed non-secret `agent_cfg` / `custom_providers`, offline cached/hardcoded model context length, pre-resolved SSL verify policy + keepalive HTTP factory, and `(profile, cwd, stat_sig)`-keyed workspace context-file prompt cache (`get_cached_context_files_prompt`).
  - **Bound only at lease time**: `goal`, `context`, `session_id`, `subagent_id`, `parent_agent`, callbacks, runtime credentials (`rt`), credential pool lease, `cwd`/worktree, and DB transcript reservation (`_reserve_child_transcript`). No phantom session rows or idle credential leases are ever held while idle.
- **Thread-safety & `_last_resolved_tool_names` coupling**:
  - `tools/schemas.py` adds `suppress_last_resolved_tool_names_update()` (`ContextVar`) and lock-guarded `_set_last_resolved_tool_names()`, so background prewarm schema builds never mutate global `_last_resolved_tool_names`. Warm slot hits in `agent_init._load_tools()` clone `slot.tools` without invoking `get_tool_definitions`.
- **Invalidation**:
  - Pool keyed by `(profile_home_key, fingerprint)` where `fingerprint` includes `enabled_toolsets`, `disabled_toolsets`, `effective_role`, depth/max depth, provider/model/base_url/api_mode, `registry._generation`, `registry.current_scope_key()`, `check_fn_cache_epoch()`, `config_version(config.yaml)`, scrubbed `delegation` config digest, `HERMES_KANBAN_TASK`, `hosted_scope`, `skip_memory`, `oneshot_ctx`, and `gateway_inline_ctx`. Explicitly invalidatable via `invalidate_prewarm_pool()`.

### 3.2 Benchmark Results (Stubbed OpenAI Provider, No Network)

Command (separate fresh subprocesses for cold vs warm so in-process module/schema caches stay independent, `N=10` sequential delegations with `AGENTS.md`, `config.yaml`, and real SQLite `open_persistence` transcript reservation):

```bash
PYTHONPATH=/home/christopher/.cache/polish-pytest /home/christopher/.hermes/hermes-agent/venv/bin/python scripts/bench_subagent_spawn.py --mode cold --runs 10 --json
PYTHONPATH=/home/christopher/.cache/polish-pytest /home/christopher/.hermes/hermes-agent/venv/bin/python scripts/bench_subagent_spawn.py --mode warm --runs 10 --json
```

**First delegation (`first_run`, cold process start vs parent-init prewarmed):**

| Phase / Metric | BEFORE (`prewarm=false`) | AFTER (`prewarm=true`, `prewarm_hit=true`) |
|---|---:|---:|
| `route_resolution_ms` | `0.097 ms` | `0.129 ms` |
| `prompt_setup_ms` | `2.664 ms` | `0.298 ms` (**~8.9x faster**) |
| `schema_tool_resolution_ms` | `11.902 ms` | `0.406 ms` (**~29.3x faster**) |
| `agent_construction_ms` | `21.600 ms` | `10.036 ms` (**~2.15x faster**) |
| `transcript_reservation_ms` | `1.104 ms` | `1.109 ms` |
| `time_to_first_request_ms` | **`600.270 ms`** | **`185.085 ms`** (**~3.24x faster**) |

**Steady-state medians across `N=10` delegations (`prewarm_hits=10/10` in AFTER):**

| Phase / Metric | BEFORE (`prewarm=false`) | AFTER (`prewarm=true`) |
|---|---:|---:|
| `route_resolution_ms` (median) | `0.077 ms` | `0.084 ms` |
| `prompt_setup_ms` (median) | `2.459 ms` | `0.294 ms` (**~8.4x faster**) |
| `schema_tool_resolution_ms` (median) | `0.512 ms` | `0.406 ms` |
| `agent_construction_ms` (median) | `8.572 ms` | `8.340 ms` |
| `transcript_reservation_ms` (median) | `0.409 ms` | `0.437 ms` |
| `time_to_first_request_ms` (median) | `29.239 ms` | `28.486 ms` |
| `delegate_wall_ms` (median) | `48.846 ms` | `46.475 ms` |

### 3.3 Where the Remaining Time Goes

1. **First-run ~185 ms `time_to_first_request_ms`**: Even after prewarming `system_prompt`, `environment_probe`, and `turn_facade`, the child turn thread's first invocation of `run_conversation` lazily imports and initializes first-call phase modules behind `lazy_forward` inside `turn_context`, `turn_request_builder`, `turn_preflight`, and `check_api_response`.
2. **Steady-state ~28.5 ms `time_to_first_request_ms` (`agent_construction_ms` ~8.3 ms + ~20 ms pre-request turn setup)**:
   - `agent_construction_ms` (~8.3 ms): Per-child `AIAgent` initialization must still create fresh instance state (`CheckpointManager`, `logs_dir.mkdir`, `TodoStore`, `ContextCompressor`, `OpenAI`/keepalive client wrapper bound to the task's API key, `_init_memory`, `PromptBuilder`).
   - Post-construction to `_perform_api_call` (~20 ms): Creating live transcript files/manifest (`create_live_transcripts`), spawning the child future in `DaemonThreadPoolExecutor`, starting `_Heartbeat` + registry registration + `seed_workspace`, and building the per-turn system prompt / API request inside `run_conversation` (`load_config()` deepcopies inside `build_system_prompt` and `build_turn_context`).

---

## 4. Verification & Checks Run

All focused pytest suites were run after the final code edit:

1. **Subagent prewarm & delegation suite**:
   `tests/agent/test_subagent_prewarm.py tests/tools/test_delegate_depth_prompt.py tests/agent/test_subagent_lifecycle.py tests/agent/test_interrupt_propagation.py tests/tools/test_delegate.py`
   -> **116 passed in 41.98s**
2. **Contracts 1–5 & generated contract parity suite**:
   `tests/gateway/test_session_list_polish_contracts.py tests/gateway/test_auto_archive_inactive.py tests/hermes_cli/test_sessions_prune_empty.py tests/tui_gateway/contracts/ tests/contracts/housekeeping/test_maintenance_contract.py`
   -> **137 passed in 14.52s**
3. **Static repo checks**:
   - `scripts/check_config_yaml_readers.py`: `OK (3121 files)`
   - `scripts/check_profile_scope_patterns.py`: `profile-scope patterns: 0 findings`
   - `scripts/check_no_tmp_literals.py`: exited 0
   - `scripts/check`: exited 2 because `ruff 0.15.22` is not installed in this offline environment (`scripts/check: code health needs ruff 0.15.22`).

---

## 5. Modified & Added Files

**Modified (`M`)**:
- `agent/agent_init.py`
- `agent/subagents/child_run.py`
- `agent/subagents/config.py`
- `agent/subagents/progress.py`
- `agent/subagents/spawn.py`
- `agent/turn_api_call.py`
- `apps/shared/src/gateway-contract.generated.ts`
- `apps/shared/src/gateway-contract.openrpc.json`
- `gateway/run.py`
- `gateway/session_controls.py`
- `gateway/session_listing.py`
- `gateway/session_prune.py`
- `hermes_cli/config_defaults.py`
- `hermes_cli/sessions_cmd.py`
- `hermes_cli/subcommands/sessions.py`
- `persistence/conversation/sessions.py`
- `persistence/housekeeping/maintenance.py`
- `persistence/sqlite/_schema_ddl.py`
- `persistence/sqlite/conversation/_store/sessions.py`
- `persistence/sqlite/conversation/sessions.py`
- `persistence/sqlite/housekeeping/maintenance.py`
- `session_retention.py`
- `tests/contracts/_reference/conversation/sessions_listing.py`
- `tests/contracts/_reference/housekeeping/maintenance.py`
- `tools/schemas.py`
- `tui_gateway/contracts/canonical.py`
- `tui_gateway/contracts/canonical_sessions.py`
- `tui_gateway/contracts/sessions.py`
- `tui_gateway/methods_desktop_ui.py`
- `tui_gateway/methods_session.py`
- `tui_gateway/session_reaper.py`
- `tui_gateway/ws.py`

**Added (`??`)**:
- `agent/subagents/prewarm.py`
- `scripts/bench_subagent_spawn.py`
- `tests/agent/test_subagent_prewarm.py`
- `tests/gateway/test_auto_archive_inactive.py`
- `tests/gateway/test_session_list_polish_contracts.py`
- `tests/hermes_cli/test_sessions_prune_empty.py`
- `.lane/REPORT.md` (report deliverable)

*(Neither `apps/desktop-gpui` nor `apps/desktop` was touched.)*

---

## 6. Risks & Caveats

1. **`git commit` / `ruff` not run**: Commits could not be created due to sandbox lock restrictions on the main repo `.git/worktrees/polish-backend/index.lock`; `scripts/check` full code-health/ruff pass requires installing/having `ruff 0.15.22`.
2. **Pre-warm config mocking in external tests**: Because `delegation.prewarm` defaults to `True`, parent `AIAgent` initialization schedules background warm-up threads. In tests or hosts where `config.yaml` is rapidly torn down immediately after `AIAgent(...)` init, `_run_fill_task` suppresses background exceptions safely, though calling `agent.subagents.prewarm.shutdown_prewarm_pool()` cleanly clears idle pools between isolated suites.
3. **Gateway `session.list(archived=...)` with legacy `include_hidden=True`**: When callers omit `archived` (`None` at the wire check before default) and pass `include_hidden=True` on live scope, existing behavior is preserved so legacy callers aren't surprised; passing `archived="exclude"` (the schema default) enforces non-archived filtering consistently.
4. **Live open tabs exclusion for auto-archive**: Both gateway and `tui_gateway` sweepers collect active tab/live session IDs known to the running server (`tui_gateway` connections and `active_authority`), so unpersisted or client-side-only tabs on disconnected processes are naturally excluded only if tracked by a live session/authority or recent user turn.

---

## 7. Round 1 Corrections

Addressed every finding in `.lane/REVIEW.md` and requirement in `.lane/CORRECTIONS.md` on top of commit `a4533173c87`:

### 7.1 Auto-Archive Scope, Existing Config Keys & Lineage/Txn Safety (Review #1, #2, #3)

- **Reverted new parallel sweep**: Restored `tui_gateway/methods_desktop_ui.py`, `tui_gateway/session_reaper.py`, and `tui_gateway/ws.py` to `origin/main`; removed `run_auto_archive_inactive`, `AUTO_ARCHIVE_INACTIVE_SECONDS`, `list_inactive_chat_archive_candidates`, `_housekeeping_auto_archive_inactive`, and `tests/gateway/test_auto_archive_inactive.py`.
- **Unified on `sessions.auto_archive` / `sessions.auto_archive_days`**:
  - GPUI reads and writes these settings over the existing `tui_gateway` WebSocket JSON-RPC backend (`tui_gateway/methods_config.py`, `tui_gateway/methods_config_set.py`, `tui_gateway/contracts/config_free_tier_control.py`, regenerated into `apps/shared/src/gateway-contract.*`):
    - **`config.get`**:
      - `params`: `{}` / `{"key": "full"}` (or `{"key": "sessions.auto_archive"}`, `{"key": "sessions.auto_archive_days"}`)
      - `result` for `"sessions.auto_archive"`: `{"config": ..., "key": "sessions.auto_archive", "value": <bool>, "configPath": ...}` (defaults to `true` per `sessions.auto_archive` config schema)
      - `result` for `"sessions.auto_archive_days"`: `{"config": ..., "key": "sessions.auto_archive_days", "value": <int | float>, "configPath": ...}` (default `3`, accepts `1` or fractional positive days, rejects booleans / non-finite / `<= 0`)
    - **`config.set`**:
      - `params`: `{"key": "sessions.auto_archive", "value": <bool>}` and `{"key": "sessions.auto_archive_days", "value": <int | float>}` (strictly validates boolean vs positive finite number, persists via `_write_config_key`)
      - `result`: `{"saved": true, "key": ..., "value": <bool | int | float>, "configPath": ..., "restartRequired": false}`
  - Desktop Electron continues to use `PUT /api/config` (`hermes_cli/web_routers/config_env.py`, `apps/desktop/src/app/settings/auto-archive.ts`) with `{ "config": { "sessions": { "auto_archive": <bool>, "auto_archive_days": <number> } } }`.
- **Fixed Review #2 (Full lineage protection)**:
  - `persistence/sqlite/housekeeping/maintenance.py` (`_protected_lineage_ids`, `_active_archive_guard_seed_ids`) and `tests/contracts/_reference/housekeeping/maintenance.py` (`_protected_archive_lineage_ids`) expand protected seed IDs (caller `exclude_ids`, active `session_turn_leases`, non-closed-parent `compression_locks`, and non-terminal `session_admissions`) across BOTH compression ancestors and descendants via `_CONTINUATION_EDGE_SQL`. Excluding closed compression parents (`s.ended_at IS NOT NULL AND end_reason = 'compression'`) from the `compression_locks` guard avoids blocking finished compressed lineages whose test/legacy lock row outlived `publish_compression_child`.
  - `gateway/run.py` (`_collect_live_session_exclude_ids`) passes live/active/in-flight session IDs from `runner` to `session_retention.run_auto_archive(..., exclude_ids=...)`.
- **Fixed Review #3 (Atomic transaction recheck)**:
  - `persistence/sqlite/housekeeping/maintenance.py` (`auto_archive_lineage(..., cutoff=..., exclude_pinned=..., exclude_ids=...)`) and `tests/contracts/_reference/housekeeping/maintenance.py` re-verify tip eligibility, full `_LINEAGE_CTE_SQL` pin status, `exclude_ids`, and live leases/locks/admissions inside the write transaction (`BEGIN IMMEDIATE`), returning `False` cleanly if state changed between discovery and archive (`run_auto_archive` counts only `True` returns).
- **Evidence**: `tests/gateway/test_auto_archive_safety.py`, `tests/contracts/housekeeping/test_maintenance_contract.py`, `tests/contracts/housekeeping/test_session_retention.py`, `tests/persistence_sqlite/conversation_store/test_auto_archived_lineage_reactivation.py`.

### 7.2 Empty GUI Draft Hiding & `prune-empty` Guards (Review #8, #9)

- **Empty GUI drafts (Review #8)**: Tightened hiding on both stored (`_empty_gui_draft_exclusion_sql` in `persistence/sqlite/conversation/_store/sessions.py`) and live (`LiveListingRow` / `live_listing_facts` in `persistence/conversation/sessions.py`, `persistence/sqlite/conversation/sessions.py`, `tests/contracts/_reference/conversation/sessions_listing.py`, `gateway/session_controls.py`) paths to require ALL of: `source == "gui"`, untitled, zero messages of ANY role (`message_count == 0` and no `messages` rows), AND zero rows of ANY status in `session_admissions`.
- **`prune-empty` safety (Review #9)**: `list_empty_untitled_sessions` and `prune_empty_untitled_sessions` in `persistence/sqlite/housekeeping/maintenance.py` and `tests/contracts/_reference/housekeeping/maintenance.py` now exclude sessions referenced by ANY `session_admissions` row (including `terminal`, preserving `payload_json`) or ANY `worker_executions` row (preserving `result_json`).
- **Evidence**: `tests/gateway/test_session_list_polish_contracts.py` (assistant-only draft & failed first submission with terminal admission now remain visible), `tests/hermes_cli/test_sessions_prune_empty.py`.

### 7.3 Canonical & TUI `archived` Flag + Regenerated Schema Contracts (Review #11)

- Declared `archived: bool = False` on `CanonicalSessionListRow` (`tui_gateway/contracts/canonical_sessions.py`) and `SessionListRow` (`tui_gateway/contracts/sessions.py`).
- Populated `archived` on canonical list rows (`gateway/session_listing.py`, `gateway/session_controls.py`) and TUI list rows (`tui_gateway/methods_session.py`).
- Regenerated `apps/shared/src/gateway-contract.generated.ts` and `apps/shared/src/gateway-contract.openrpc.json` via `scripts/gen_gateway_contracts.py`.
- **Evidence**: `tests/tui_gateway/contracts/`, `tests/gateway/test_session_list_polish_contracts.py`.

### 7.4 Subagent Prewarm Pool Simplification & Isolation (Review #4, #5, #6, #7, #10)

- **Slot contents (Review #4 & #5)**: `PrewarmedChildSlot` in `agent/subagents/prewarm.py` now holds ONLY `(slot_id, profile_home_key, fingerprint, created_at, pool_epoch, registry_generation, check_fn_epoch, config_sig, verdict_deadline)`. Reverted pre-resolved schema/tool-set installation and scrubbed-config passing in `agent/agent_init.py` and `agent/subagents/spawn.py`; leased children build their own `agent_tool_surface` (including `current_build_device()`) and load full runtime config (preserving custom `Authorization` headers and credentials) while reusing warmed module imports, discovery state, expiry-aware `tools.schemas` `_tool_defs_cache`, and context-file prompt cache.
- **`ContextVar` & profile propagation (Review #6)**: Replaced shared-context submission with per-task `ctx = contextvars.copy_context()` and `ctx.copy().run(...)` across both executor workers and `_schedule_deferred_refill` timers, scoped pool inflight/future tracking by `epoch`, synchronized `_DISCOVERED_PROFILES_LOCK` around `discover_plugins()`, and wrapped background warm/discovery inside full `delegated_profile_scope` via `_bound_full_profile_scope`.
- **Context-file cache key & verdict expiry (Review #7 & #10)**: `get_cached_context_files_prompt` now keys by `(profile_home_key, resolved_context_root, context_files_sig, cfg_sig, max_chars_cap)` (capturing `context_file_max_chars` & `config.yaml` policy changes); `_build_slot` warms schemas inside `check_fn_verdict_window()` and records `verdict_deadline` so `_is_slot_fresh` expires stale verdict slots cleanly.
- **Evidence**: `tests/agent/test_subagent_prewarm.py` (10 passed), `tests/tools/test_delegate_depth_prompt.py`, `tests/agent/test_subagent_lifecycle.py`, `tests/agent/test_interrupt_propagation.py`, `tests/tools/test_delegate.py`.

### 7.5 Round 1 Verification & Re-Run Benchmark

- **Lint & repo guards**:
  - `ruff check` on all modified and added `.py` files: `All checks passed!`
  - `scripts/check_config_yaml_readers.py`: `OK (3121 files)`
  - `scripts/check_profile_scope_patterns.py`: `0 findings`
- **Focused & regression pytest suite (`363 passed in 84.26s`, 0 failed, 0 skipped)**:
  - Covered: `tests/gateway/test_auto_archive_safety.py`, `tests/gateway/test_session_list_polish_contracts.py`, `tests/hermes_cli/test_sessions_prune_empty.py`, `tests/tui_gateway/contracts/`, `tests/tui_gateway/test_desktop_ui_settings.py`, `tests/tui_gateway/test_config*.py`, `tests/contracts/housekeeping/test_maintenance_contract.py`, `tests/contracts/housekeeping/test_session_retention.py`, `tests/gateway/test_housekeeping_profile_scope.py`, `tests/persistence_sqlite/conversation_store/test_session_archive_pin.py`, `tests/persistence_sqlite/conversation_store/test_auto_archived_lineage_reactivation.py`, `tests/agent/test_subagent_prewarm.py`, `tests/tools/test_delegate_depth_prompt.py`, `tests/agent/test_subagent_lifecycle.py`, `tests/agent/test_interrupt_propagation.py`, `tests/tools/test_delegate.py`.
- **Post-Round-1 Subagent Spawn Benchmark (`scripts/bench_subagent_spawn.py --runs 10`, stub provider)**:

| Metric | Cold (`prewarm=False`) | Warm (`prewarm=True`, 10/10 hits) | Delta |
|---|---:|---:|---:|
| `first_run.time_to_first_request_ms` | `600.424 ms` | `180.288 ms` | `-420.136 ms` (`-70.0%` / `3.33x` faster) |
| `first_run.schema_tool_resolution_ms` | `13.136 ms` | `0.478 ms` | `-12.658 ms` (`-96.4%`) |
| `first_run.prompt_setup_ms` | `5.442 ms` | `0.38 ms` | `-5.062 ms` (`-93.0%`) |
| `first_run.agent_construction_ms` | `23.343 ms` | `9.106 ms` | `-14.237 ms` (`-61.0%`) |
| `median.prompt_setup_ms` | `2.447 ms` | `0.434 ms` | `-2.013 ms` (`-82.3%`) |
| `median.agent_construction_ms` | `10.223 ms` | `9.732 ms` | `-0.491 ms` (`-4.8%`) |
| `median.time_to_first_request_ms` | `35.431 ms` | `32.483 ms` | `-2.948 ms` (`-8.3%`) |
| `median.delegate_wall_ms` | `53.775 ms` | `49.957 ms` | `-3.818 ms` (`-7.1%`) |

*(Why steady-state medians stay around ~32 ms while cold first-run drops ~420 ms: Round 1 keeps per-child full config load, `AIAgent.__init__` wiring, and `agent_tool_surface` resolution dynamically constructed at lease time for profile/device/credential correctness, so warm runs eliminate cold module imports, plugin discovery, uncached schema builds, and workspace context-file reads while still paying ~9.7 ms for fresh `AIAgent` initialization and ~32.5 ms end-to-end thread setup to first fake-model call.)*

---

## 8. Round 2 Corrections

Addressed every remaining item from `.lane/REVIEW2.md` and `.lane/CORRECTIONS2.md` on top of commit `940ca5b91e8`:

1. **Canonical GPUI config access (`gateway/session_config.py`, `gateway/session_tui_config.py`, contracts)**:
   - Added `sessions.auto_archive` and `sessions.auto_archive_days` readers (`read_auto_archive_enabled`, `read_auto_archive_days` in `session_retention.py`) to `gateway/session_config.py::config_get` (returning `{"value": bool}` and `{"value": float}`) and shared the same readers with `tui_gateway/methods_config.py`.
   - Added `sessions.auto_archive` and `sessions.auto_archive_days` handlers (`_set_sessions_auto_archive_leaf`) to `gateway/session_tui_config.py::config_set`, validating with `normalize_auto_archive_enabled` / `normalize_auto_archive_days` (`AuthorityRefusal('invalid_params')` on invalid values) and returning `{"key": key, "value": normalized, "saved": True}`.
   - Updated `tui_gateway/methods_config_set.py` to return `{"key": key, "value": normalized, "saved": True}` via `_kv(..., saved=True)` and added `saved: bool | None = None` to `ConfigSetResult` in `tui_gateway/contracts/config_free_tier_control.py`, regenerating `apps/shared/src/gateway-contract.generated.ts` and `apps/shared/src/gateway-contract.openrpc.json` via `scripts/gen_gateway_contracts.py`.
   - **Proving tests**: `tests/gateway/test_session_tui_config.py::test_canonical_gpui_auto_archive_config_roundtrip_and_overflow_rejection` and `test_every_config_get_reply_satisfies_the_contract_under_strict_checks` (live canonical WebSocket + strict contract checks).

2. **Concurrent config writes (`hermes_cli/config_backend.py`, `tui_gateway/server.py`, `gateway/session_tui_config.py`)**:
   - Added `config_file_write_lock(config_path)` in `hermes_cli/config_backend.py`, acquiring `CONFIG_MUTATION_LOCK` (process lock) plus `fcntl.flock(..., fcntl.LOCK_EX)` on the sidecar `<config_path>.lock` file (reentrant per thread so nested same-thread calls never self-deadlock).
   - Wrapped `tui_gateway/server.py::_write_config_keys` (also calling `_drop_cfg_cache()` before `_load_cfg_raw()` inside the lock) and `gateway/session_tui_config.py::_write_profile_config` in `config_file_write_lock(...)`.
   - **Proving test**: `tests/gateway/test_session_tui_config.py::test_concurrent_config_writes_preserve_both_settings_with_file_lock` (barrier-synchronized concurrent writes via `_write_config_key` and `_write_profile_config`, confirming both settings persist and `<config>.yaml.lock` is created/used).

3. **`OverflowError` validation (`session_retention.py`, `tui_gateway/methods_config_set.py`, `gateway/session_tui_config.py`)**:
   - Caught `OverflowError` alongside `(TypeError, ValueError)` in `session_retention.normalize_auto_archive_days`, raising `ValueError` so `tui_gateway/methods_config_set.py` answers error code `4002` and `gateway/session_tui_config.py` answers `AuthorityRefusal('invalid_params')`.
   - **Proving tests**: `tests/gateway/test_auto_archive_safety.py::test_config_rpc_reads_and_writes_sessions_auto_archive_and_fractional_days` (`10**400`) and `tests/gateway/test_session_tui_config.py::test_canonical_gpui_auto_archive_config_roundtrip_and_overflow_rejection` (`10**400` + `'1e400'` + `'nan'`).

4. **Canonical reset lineage protection (`persistence/sqlite/housekeeping/maintenance.py`, reference contract)**:
   - Updated `_protected_lineage_ids` to iterate until convergence across BOTH `local_conversation_ids(conn, sid)` (canonical reset owners + segments in `state_meta`) AND compression `_CONTINUATION_EDGE_SQL` ancestors/descendants.
   - Updated `auto_archive_lineage` in-transaction checks to resolve full `lineage_ids = _protected_lineage_ids(conn, (str(session_id),))` and mirrored canonical reset/compression expansion in `tests/contracts/_reference/housekeeping/maintenance.py`.
   - **Proving test**: `tests/gateway/test_auto_archive_safety.py::test_auto_archive_protects_canonical_reset_lineage_and_running_workers` (logical `reset-root` holding active lease protects 5-day-old `reset-tip` from both `list_idle_archive_candidates` and checked `auto_archive_lineage`).

5. **Running workers & live open-tab race re-collection (`persistence/sqlite/housekeeping/maintenance.py`, `persistence/housekeeping/maintenance.py`, `session_retention.py`, `gateway/run.py`, reference contract)**:
   - Added non-terminal `worker_executions` (`status IN ('registered', 'running', 'unknown')`) to `_active_archive_guard_seed_ids` in `persistence/sqlite/housekeeping/maintenance.py` and `_active_archive_guard_seeds` in `tests/contracts/_reference/housekeeping/maintenance.py`.
   - Added `exclude_ids_fn` support to `SessionMaintenance.auto_archive_lineage`, `SQLiteSessionMaintenance.auto_archive_lineage`, `InMemorySessionMaintenance.auto_archive_lineage`, `session_retention.run_auto_archive`, and `gateway/run.py::_housekeeping_state_db_maintenance`, so live open tabs are re-queried right inside each guarded candidate write rather than snapshotted once before the sweep.
   - **Proving tests**: `tests/gateway/test_auto_archive_safety.py::test_auto_archive_rechecks_eligibility_atomically_inside_write_txn` (mutates pin, message activity, turn lease, running worker, and `exclude_ids_fn` open tab *between* listing and `auto_archive_lineage` inside `run_auto_archive`) and `test_auto_archive_protects_canonical_reset_lineage_and_running_workers` (running vs terminal `worker_executions`).

6. **Closed canonical local session `archived` flag (`gateway/session_listing.py`)**:
   - Added `'archived': bool(row.archived or tip.archived)` to `_closed_local_session` return dict in `gateway/session_listing.py`.
   - **Proving test**: `tests/gateway/test_session_list_polish_contracts.py::test_closed_canonical_local_session_list_includes_archived_flag` (exercises both live-present unviewed detached rows and cold `_stored_closed` rows).

### Round 2 Verification

- `ruff check` on all changed/added Python files: `All checks passed!`
- `scripts/check_config_yaml_readers.py`: `OK (3121 files)`
- `scripts/check_profile_scope_patterns.py`: `0 findings`
- `pytest` verification run (400 passed, 0 failed, 0 skipped in `168.74s`):
  - `tests/gateway/test_auto_archive_safety.py`, `tests/gateway/test_session_list_polish_contracts.py`, `tests/gateway/test_session_tui_config.py`, `tests/gateway/test_session_tui_config_managed.py`, `tests/gateway/test_native_config_owner_scope.py`, `tests/gateway/test_session_config_projection.py`, `tests/gateway/test_session_config_loaders.py`, `tests/gateway/test_slash_config_writes_routed_profile.py`, `tests/gateway/test_session_info_archived.py`, `tests/gateway/test_session_list_allowed_sources.py`, `tests/gateway/test_session_list_cursor.py`, `tests/gateway/test_session_list_live_hidden.py`, `tests/gateway/test_local_closed_retirement.py`, `tests/gateway/test_housekeeping_profile_scope.py`, `tests/tui_gateway/test_config*.py`, `tests/tui_gateway/contracts/`, `tests/tui_gateway/test_desktop_ui_settings.py`, `tests/hermes_cli/test_sessions_prune_empty.py`, `tests/contracts/housekeeping/test_maintenance.py`, `tests/contracts/housekeeping/test_maintenance_contract.py`, `tests/contracts/housekeeping/test_session_retention.py`, `tests/contracts/housekeeping/test_reference_remaining_parity.py`, `tests/persistence_sqlite/conversation_store/test_session_archive_pin.py`, `tests/persistence_sqlite/conversation_store/test_auto_archived_lineage_reactivation.py`, `tests/agent/test_subagent_prewarm.py`.

---

## 9. Round 3 Corrections

Fixed all three regressions reported in `.lane/CORRECTIONS3.md` at their root causes (no existing tests weakened or modified):

1. **`tests/gateway/test_plugin_idle_task_housekeeping.py::test_a_slow_idle_task_does_not_delay_the_next_chore_or_the_heartbeat`**
   - **Root cause**: `_start_gateway_housekeeping` in `gateway/run.py` passed `runner=_r` as a keyword argument to `_housekeeping_state_db_maintenance(_launch, runner=_r)`. The test monkeypatches `_housekeeping_state_db_maintenance` with `lambda *a: gateway.after_curator.append(1)`, which rejects keyword arguments (`TypeError`) so `after_curator` stayed `[]`.
   - **Fix**: Added `_HOUSEKEEPING_RUNNER` (`contextvars.ContextVar`) and `_run_state_db_maintenance_with_runner` in `gateway/run.py` so `_start_gateway_housekeeping` invokes `_housekeeping_state_db_maintenance(_launch)` with its original single positional argument while `_housekeeping_state_db_maintenance` resolves `runner` from the ContextVar (falling back to `gateway.run_api._ACTIVE_RUNNER`).

2. **`tests/hermes_cli/test_sessions_held_store_gate.py::test_store_rewrites_refuse_and_name_the_holder_until_forced[prune-empty]`**
   - **Root cause**: `hermes_cli/sessions_cmd.py` exempted `prune-empty` from the `_HELD_STORE_ACTIONS` gate whenever `not getattr(args, "yes", False)`, bypassing refusal when invoked without `--dry-run` or `--force` while another process holds `state.db`.
   - **Fix**: Removed the `not getattr(args, "yes", False)` exemption from the held-store gate in `hermes_cli/sessions_cmd.py` so `prune-empty` obeys the same gate as `optimize`, `optimize-storage`, and `prune` (`--dry-run` and `--force` still bypass the gate; preview without a foreign holder still defaults to dry-run).

3. **`tests/persistence_sqlite/conversation/test_session_list_index_choice.py` (`sidebar`)**
   - **Root cause**: `_empty_gui_draft_exclusion_sql` in `persistence/sqlite/conversation/_store/sessions.py` added `EXISTS (SELECT 1 FROM messages m WHERE m.session_id = s.id)` using the same alias `m` asserted for preview queries and without an `INDEXED BY` hint, causing SQLite's stale-stats plan check to pick `idx_messages_session_id` instead of `idx_messages_session`.
   - **Fix**: Updated `_empty_gui_draft_exclusion_sql` to `EXISTS (SELECT 1 FROM messages _gui_m INDEXED BY idx_messages_session WHERE _gui_m.session_id = s.id)`, keeping preview (`m`) and recency (`_act_m`) plans on `idx_messages_session` identically to `origin/main`.

### Round 3 Verification

- `ruff check` on all modified/added Python files: `All checks passed!`
- `scripts/check_config_yaml_readers.py`: `OK (3121 files)`
- `scripts/check_profile_scope_patterns.py`: `0 findings`
- Targeted regression suites: **13 passed in 17.54s** (`tests/gateway/test_plugin_idle_task_housekeeping.py`, `tests/hermes_cli/test_sessions_held_store_gate.py`, `tests/persistence_sqlite/conversation/test_session_list_index_choice.py`).
- Full Round 3 + focused sweep with `HERMES_HOME=$(mktemp -d)/.hermes`: **846 passed, 19 failed in 426.41s** — all 3 regression areas, `tests/hermes_cli/test_sessions*.py`, `tests/persistence_sqlite/conversation/`, and `tests/gateway/test_plugin_idle_task*.py` passed 100%; all 19 failures came solely from `tests/home_io_guard.py` objecting to startup `HERMES_HOME` override in 6 test files.
- Clean re-run of those 6 affected suites (`tests/gateway/test_session_list_polish_contracts.py`, `tests/gateway/test_session_config_loaders.py`, `tests/gateway/test_session_info_archived.py`, `tests/gateway/test_session_list_live_hidden.py`, `tests/gateway/test_local_closed_retirement.py`, `tests/agent/test_subagent_prewarm.py`) using `pytest`'s built-in home isolation: **44 passed in 35.75s** (0 failed, 0 skipped).

---

## 10. Round 4 Corrections

Fixed both majors reported in `.lane/REVIEW3.md` and `.lane/CORRECTIONS4.md` on top of commit `15d4c2cef49`:

1. **Populated GUI compression lineages no longer hidden (`persistence/sqlite/conversation/_store/sessions.py`, `tests/contracts/_reference/conversation/sessions_listing.py`)**:
   - **Cause**: `_empty_gui_draft_exclusion_sql` checked `title`, `message_count`, `messages`, and `session_admissions` only on physical root `s.id` before compression projection, hiding untitled 0-message compression roots whose continuation tips held user messages.
   - **Fix**: Extended `_empty_gui_draft_exclusion_sql` with the recursive forward compression-continuation walk (`_lin`, mirroring `_LINEAGE_MESSAGE_FLOOR_SQL` / `_USER_MESSAGE_EXISTS_SQL`) when `s.end_reason = 'compression'`, admitting the conversation before pagination (`LIMIT ? OFFSET ?`) if any continuation segment has a title, `message_count > 0`, a message row (`_gui_lm INDEXED BY idx_messages_session`), or a `session_admissions` row. Kept message subqueries on `idx_messages_session` under aliases `_gui_m` / `_gui_lm` so `test_session_list_index_choice.py` (`sidebar`) continues using `idx_messages_session` for `m` and `_act_m`. Updated `tests/contracts/_reference/conversation/sessions_listing.py::empty_gui_draft` to check titles, admissions, and messages across all `_chain_members`.
   - **Proving test**: `tests/gateway/test_session_list_polish_contracts.py::test_populated_gui_compression_lineage_visible_under_last_active_and_started_at` (verifies both `LAST_ACTIVE` and `STARTED_AT` ordering on both `list_sessions_rich` and `db.sessions.list_sessions` at `limit=1`, while keeping genuinely empty GUI compression chains hidden).

2. **Logical-conversation recency for auto-archive (`persistence/sqlite/housekeeping/maintenance.py`, `tests/contracts/_reference/housekeeping/maintenance.py`)**:
   - **Cause**: `list_idle_archive_candidates` and checked `auto_archive_lineage` evaluated `_LAST_ACTIVE_SQL < cutoff` only on the candidate physical row, so a logical reset root aged 5 days whose current reset segment had today's message was archived (`root=True, current-segment=False`).
   - **Fix**: Added `_lineage_has_activity_since(conn, lineage_ids, cutoff)` in `persistence/sqlite/housekeeping/maintenance.py` (and `_lineage_has_activity_since` in `tests/contracts/_reference/housekeeping/maintenance.py`) and applied it in both discovery (`list_idle_archive_candidates`) and transactional recheck (`auto_archive_lineage`) over full `_protected_lineage_ids` (canonical reset segments + compression continuations).
   - **Proving test**: `tests/gateway/test_auto_archive_safety.py::test_canonical_reset_conversation_not_archived_when_current_segment_active` (creates a GUI session via canonical `session.create` + `session.mutate(operation="reset")`, clears viewer subscribers, adds today's message in the current reset segment, ages the logical root by 5 days, and confirms `list_idle_archive_candidates(1)`, checked `auto_archive_lineage`, and `run_auto_archive(db, idle_days=1, ...)` archive nothing and keep the conversation visible in `session.list`).

### Round 4 Verification

- `ruff check` on all modified/added Python files: `All checks passed!`
- `scripts/check_config_yaml_readers.py`: `OK (3121 files)`
- `scripts/check_profile_scope_patterns.py`: `0 findings`
- Targeted Round 4 reproduction & index suites (`tests/gateway/test_session_list_polish_contracts.py`, `tests/gateway/test_auto_archive_safety.py`, `tests/persistence_sqlite/conversation/test_session_list_index_choice.py`): **16 passed in 8.58s**.
- Combined Round 4 sweep (`tests/gateway/test_session_list_polish_contracts.py`, `tests/gateway/test_auto_archive_safety.py`, `tests/gateway/test_session_tui_config.py`, `tests/persistence_sqlite/conversation/`, `tests/contracts/housekeeping/`, `tests/hermes_cli/test_sessions*.py`, `tests/gateway/test_plugin_idle_task*.py`, `tests/persistence_sqlite/conversation_store/`): **1,287 passed, 1 skipped** before the single long-lived process hit `OSError: [Errno 24] Too many open files` at 94% (`2 failed, 75 errors` in `tests/persistence_sqlite/conversation_store/`).
- Standalone re-run of `tests/persistence_sqlite/conversation_store/`: **526 passed in 93.56s** (0 failed, 0 skipped, 0 errors).



