# Lane plugins-inventory: "Native plugins: Gateway did not answer plugins.manage"

Branch `noah/plugins-inventory`, rebased (round 2) onto `origin/beta` **9476cb9059** (was 8211f381ba). Round 2 results are first; the round 1 sections below are kept as history.

## Round 2: rebase onto 9476cb9059 and fresh gates

### Conflict resolution
All conflicts were additive, and beta's side was kept in full:
- `src/plugin_ui.rs` imports: beta's `markdown::MdBlock` plus this lane's `native_inventory_sync::{Failure, InventorySync}`. Beta's directive scan (`parsed_blocks` / `native_directive_key`), its board-editor probe, and its `ui.rs`/`workspace.rs` changes merged without conflict alongside the lane's sync, observation and banner changes.
- `scripts/fixture.py` `__init__`: beta's `self.voice` (praxis voice fixture) plus `self.held_lists`. In `dispatch`, beta's `voice_live` early return runs first, then the method-shape guard, then the plugin-list hold.
- `scripts/shell_acceptance.py` `main()`: beta's env-flag loop, with `PARITY_PLUGINS_INVENTORY_ONLY` added to it. The focused journey hook sits after beta's `PARITY_SESSION_CANVAS` / `PARITY_PRAXIS_VOICE` / `PARITY_SEND_ONLY` hooks.
- `scripts/test_fixture_native.py`: beta's session-canvas test and the lane's stall test, both kept.

Audit: no new beta code sends `ReadInventory` outside `refresh_native_inventory` / `reload_native_inventory`. `management_ui.rs::Plugins` (`plugins.manage`) is the pre-existing on-demand Capabilities page read, not a poll. Beta changed none of the Python files this lane touches.

### Gates (rebased head; all through the shared flock)
- `archie.sh check` (`cargo check --all-targets`): **fails, inherited from beta, not from this lane.** `tests/remote_gateway.rs:195` and `tests/wire_bytes_bench.rs:674` give ``E0063 missing field `voice` in initializer of `wire::Submit` ``. A `git archive origin/beta` copy checked on Archie fails identically. The lane touches neither file nor `wire.rs`; the fix is two initialisers and is left out of this lane.
  - `cargo check --lib --bins` is clean, with the same 5 pre-existing warnings (none in touched code).
- `archie.sh test`: **pass**. Lib 249 passed (the 5 `native_inventory_sync::tests::*` confirmed by name), bins 70 passed.
- `archie.sh build` (release): **pass**.
- `cargo fmt --check`: every diff it reports is in beta code (`activity_summary.rs`, `editor.rs`, `editor_element.rs`, `ui.rs:1416–1425`). The lane's lines (`ui.rs` 2199–2200, `plugin_ui.rs`, `native_inventory_sync.rs`, `workspace.rs`, `management_ui.rs`, `lib.rs`) have no diffs.
- `archie.sh accept PARITY_PLUGINS_INVENTORY_ONLY=1`: **pass**. `Gamescope shell acceptance passed` is present, and the app logged `Native plugin inventory refresh failed; keeping the last one: Gateway did not answer plugins.manage`. Artifacts: `archie:/home/christopher/.cache/gpui-mvp/accept-plugins-inventory.s0z8Ad`. Fixture stats `{"lists": 2, "held": 1, "max_in_flight": 1}`; all 6 native plugins stayed enabled and `loaded` stayed true. Screenshots on Noah were refreshed from this run (same paths as below).
- Full default `archie.sh accept`: **fails in `quota_tab_journey` on the new base, with or without this lane**, and has no pass marker (the wrapper still exits 0).
  - Lane run 1 (`…accept-plugins-inventory.XdqpWX`): `control rightbar-quota not painted` at the first Quota-tab click.
  - Lane run 2 (`…TCRhbB`): `Artifacts did not replace Quota` at `shell_acceptance.py:534`.
  - Bare `origin/beta` 9476cb9059 (worktree detached, rebuilt, full accept, `…Rkgo3m`): the same `Artifacts did not replace Quota` at line 534.
  - Conclusion: this is a pre-existing beta failure (run 1's earlier failure point looks like a flaky variant of the same journey). The right-sidebar tabs are static (`right_sidebar.rs`) and do not depend on the plugin inventory. Round 1 never ran the full journey, so there is no earlier result to compare.
- `archie.sh pytest`, per file:
  - Passing: `test_plugin_catalog_memo.py` 5, `test_plugin_catalog.py` 27, `test_plugins_cmd_catalog.py` 41, `test_plugin_catalog_presence.py` 3, `test_plugin_catalog_known_issues.py` 2, `test_plugin_catalog_reviewed_scan_findings.py` 9, `tui_gateway/test_plugins_catalog_lookup.py` 9, `test_plugins_manage_settings.py` 3, `test_plugins_manage_tool_ownership.py` 4. All passed, 0 failed.
  - Still failing, unchanged from round 1 and pre-existing: `test_plugins_hub_live_catalog.py` (3 failed, 1 passed) and `test_catalog_platform_listing.py` (2 failed, 8 passed).
- `scripts/test_fixture_native.py` (local `python3 -m unittest`): 6 passed. This includes beta's new canvas test and the stall test.

### Measurements on the new base
Same method as round 1 (beta runtime python `-I`, fresh process per run, interleaved). Before = `git archive origin/beta`, after = the lane:

| | cold | warm | warm 2 | `load_catalog()` warm |
|---|---|---|---|---|
| before (run 1) | 11.47 s* | 0.298 s | 0.347 s | 0.268 s |
| after (run 1) | 5.68 s | 0.156 s | 0.157 s | 0.037 s |
| before (run 2) | 3.37 s | 0.338 s | 0.267 s | 0.184 s |
| after (run 2) | 2.63 s | 0.178 s | 0.268 s | 0.049 s |

\* First read of a freshly extracted tree (cold disk cache).

Warm is mostly 0.16–0.18 s; one 0.27 s sample was noise on an unloaded machine. The catalog itself drops from 0.18–0.27 s to under 0.05 s.

## Diagnosis (Noah's, verified)
- `plugin_ui.rs::native_inventory` reset the inventory to `Inventory::default()` and set the banner on any error. A timed-out refresh therefore made the native plugins vanish and showed the banner.
- `poll_native` re-sent `plugins.manage {action:list}` every 10 s, timed from the send. The 35 s client timeout in `workspace.rs::call_with` produces `Gateway did not answer plugins.manage`. A slow gateway got up to 3–4 overlapping lists.
- The gateway emits no plugin-change event to clients. `_ensure_plugin_activation_listener` only fills `activation` in toggle/install replies in-process, so there is nothing to subscribe to. A slow poll stays as the only out-of-band refresh.
- `LIVE_CATALOG_URL` is `None` in this fork, so `load_catalog_live()` == `load_catalog()`. That is the per-call catalog cost.

## Changes
### Client (GPUI)
- New `src/native_inventory_sync.rs` (lib) holds the `InventorySync` state machine. It does all the decision logic and is unit-tested:
  - Single-flight: `begin()` refuses while a list is outstanding. The next refresh is due `POLL` = 30 s after the **reply**.
  - A background failure with an inventory loaded returns `KeepLastGood`: no banner, inventory untouched, logged to stderr.
  - A first-load failure retries at 5 s, 15 s and 30 s. Only when those are spent does it return `Surface`, once, and that sets the banner as before. After that it keeps trying quietly every 30 s.
  - `reload()` after a toggle or install sends at once when idle. If a list is in flight, a fresh one follows its reply immediately, with no overlap.
- `plugin_ui.rs`: `bind_native` and the 1 s `poll_native` tick both go through `refresh_native_inventory`. `native_inventory` applies the decision above. `reload_native_inventory` is used by the toggle reply (`workspace.rs`) and the Capabilities save (`management_ui.rs`).
- `workspace.rs`: a send failure for `NativeInventory` no longer sets the banner, since transport loss is reported on its own path.
- `ui.rs`: the probe state gains `banner` and `nativeInventory {loaded, inFlight, enabled}`.
- Banner display is unchanged; the error-tray lane owns that.

### Server (Python)
- `hermes_cli/plugin_catalog.py::load_catalog` memoizes the parsed entries per catalog dir. The key is a tuple of (name, `utils.file_cache_version`) for every entry YAML, the same signature `_read_yaml` already uses.
  - Any edit, touch, add or remove re-parses.
  - `removed.yaml` is not part of the key; it is still read through `_read_yaml`.
  - A file vanishing mid-listing skips caching.
  - The cache is bounded to 16 dirs.
  - Callers get a fresh list each call. The entries themselves are shared: I grepped the non-test code and found no caller that mutates a `PluginCatalogEntry` (variants use `dataclasses.replace`).
- "Newer source wins" (`entries_from_live_payload`) and `invalidate_live_cache_for_home` are untouched. The live-JSON path is not memoized because it is unused in this fork.

## Measurements (round 1, base 8211f381ba)
Method: Noah's method. Beta runtime python `-I`, scratch cwd, the source tree first on `sys.path`, then `s._methods['plugins.manage'](1, {'action': 'list'})` timed in a fresh process. Before = `git archive HEAD` export, after = this worktree, run interleaved twice on Noah (83 rows):

| | cold | warm | warm 2 | `load_catalog()` warm |
|---|---|---|---|---|
| before (run 1) | 3.40 s | 0.354 s | 0.343 s | 0.200 s |
| after (run 1) | 3.11 s | 0.147 s | 0.148 s | 0.047 s |
| before (run 2) | 2.76 s | 0.271 s | 0.265 s | 0.148 s |
| after (run 2) | 2.98 s | 0.179 s | 0.176 s | 0.048 s |

Warm is now 0.15–0.18 s, under the 0.3 s target. These numbers are from an idle process. Noah's 1.2 s warm figure was measured on the loaded live gateway, and I did not re-measure under agent-turn load. Cold time is dominated by plugin discovery and imports, not the catalog, and is unchanged. The remaining warm cost is mostly `plugin_settings_fields` per manifest plus stat-ing ~3,000 catalog files (~0.04 s); neither is memoized here.

## Gates (round 1, base 8211f381ba)
All run through `flock /home/christopher/.hermes/cache/scratch/archie-gpui-1212.lock`:
- `archie.sh check`: pass. 5 warnings, all pre-existing in untouched code (`subscriptions.rs`, `pages.rs`, `theme.rs`, `workspace.rs` `NativeToggle`/`portal_art`). None in touched code.
- `archie.sh test`: pass. Lib 231 passed (includes the 5 new `native_inventory_sync::tests::*`, confirmed by name on Archie), bins 66 passed.
- `archie.sh build`: pass (release).
- `archie.sh accept PARITY_PLUGINS_INVENTORY_ONLY=1`: rc 0, the log contains `Gamescope shell acceptance passed`, and the app logged `Native plugin inventory refresh failed; keeping the last one: Gateway did not answer plugins.manage`. Artifacts: `archie:/home/christopher/.cache/gpui-mvp/accept-plugins-inventory.CVbzQd`. Fixture stats `{"lists": 2, "held": 1, "max_in_flight": 1}`, and after the timeout all 6 native plugins were still enabled.
- `cargo fmt --check` on touched files (Archie): clean.
- `archie.sh pytest`, one file at a time:
  - `tests/hermes_cli/test_plugin_catalog_memo.py` (new): 5 passed
  - `tests/hermes_cli/test_plugin_catalog.py`: 27 passed
  - `tests/hermes_cli/test_plugins_cmd_catalog.py`: 41 passed
  - `tests/hermes_cli/test_plugin_catalog_presence.py`: 3 passed
  - `tests/hermes_cli/test_plugin_catalog_known_issues.py`: 2 passed
  - `tests/hermes_cli/test_plugin_catalog_reviewed_scan_findings.py`: 9 passed
  - `tests/tui_gateway/test_plugins_catalog_lookup.py`: 9 passed
  - `tests/tui_gateway/test_plugins_manage_settings.py`: 3 passed
  - `tests/tui_gateway/test_plugins_manage_tool_ownership.py`: 4 passed
- **Pre-existing failures, not caused by this lane:** `tests/hermes_cli/test_plugins_hub_live_catalog.py` (3 failed) and `tests/hermes_cli/test_catalog_platform_listing.py` (2 failed) fail identically with HEAD's `plugin_catalog.py` restored (checked on Archie). The platform-listing tests stub `load_catalog` entirely.
- `apps/desktop-gpui/scripts/test_fixture_native.py`: 5 passed, run locally with `python3 -m unittest`, including the new stall-switch test. Noah has no pytest for `scripts/`.

## Acceptance journey (`PARITY_PLUGINS_INVENTORY_ONLY=1`)
`scripts/plugins_inventory_acceptance.py`:
1. Waits for the inventory to load with the quota chips painted.
2. Creates `plugins-list-hold` beside the quota log. `fixture.py::held_plugin_list` then leaves `plugins.manage list` unanswered and counts lists and the most held at once in `plugins-list.json`.
3. Waits for the next background refresh to be held and observes `inFlight` (screenshot), then waits past the 35 s client timeout.
4. Requires: no `banner`, `loaded` still true, the same `enabled` plugin set, quota chips still painted, and `held == 1 && max_in_flight == 1` (no overlapping lists).
5. Takes a screenshot, then removes the gate.

Screenshots on Noah, in `/home/christopher/.hermes/cache/scratch/pantheon-1212/plugins-inventory/`:
- `plugins-inventory-stalled.png`: main window after the stalled refresh timed out. No top banner; `anthropic: 73%` and `openai-codex: 37%` chips present.
- `plugins-inventory-in-flight.png`: while the held list is outstanding.
- `plugins-inventory.json`: fixture stats and inventory state.

## Known limitations / not verified
- Not tested against the real remote wss gateway on Archie→Noah. Only the synthetic fixture and the in-process timing above.
- The first-load backoff path (5/15/30 s and one banner) is covered by unit tests only, not by an acceptance journey.
- After a timeout the client abandons the request, but the gateway still finishes computing it. The memo makes that cheap; the gateway has no cancellation.
- The background refresh now runs every 30 s instead of 10 s, so a plugin installed out-of-band (CLI, another client) can take up to ~30 s to appear. This client's own toggles and installs still reload at once.
- The journey takes ~70 s (30 s poll + 35 s timeout) inside the runner's 150 s limit.
