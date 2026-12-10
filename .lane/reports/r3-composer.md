# Composer lane — GPUI round 3

Base: `84162bd6fba9`. Implementation is committed on `noah/r3-composer`.

Final rendered artifact directory: `/home/christopher/.cache/pantheon-r3/lanes/composer/acceptance.CFULjrFT` — full journey passed, including queued sends behind successful/failed settings receipts and final `shell-quota-refreshed.png`. Final PNGs were opened and inspected.

Complete expanded journeys passed at `/home/christopher/.cache/pantheon-r3/lanes/composer/acceptance.ONGHVNKg` (three actual columns, PNGs inspected) and `/home/christopher/.cache/pantheon-r3/lanes/composer/acceptance.lraiLe7t`, including `shell-quota-refreshed.png`. Its PNGs were opened and inspected. The final capture additionally makes three tiles genuinely side by side: the existing tiler correctly falls back to a grid below its 320px minimum width, so the three-column viewport is 1600×900 (about 420px per tile beside the sidebar).

| Item | Status | Commits | Verification / screenshots |
| --- | --- | --- | --- |
| Effort slider | done | `c8f2346b72`, `3d97d0425e`, `fab09e7a18` | 20px track, 26px thumb, 32px pointer target; 180ms ease-out; live pointer preview and release snapping; arrows and Home/End. Optimistic saves coalesce behind an in-flight receipt and roll back on failure. Only advertised model levels appear; empty slots reserve layout space. Binary tests `effort_stops_snap_and_clamp_to_model_support`, `effort_pointer_has_comfortable_thumb_inset`, `effort_animation_eases_and_reaches_new_stop`. `composer-effort-{low,medium,high,max,saving,rollback,mid-animation,narrow,dark,glass}.png`. |
| Full-width input | done | `c241b7434f`, `3d97d0425e` | Removed composer side inset and inner width cap; inner padding remains. Acceptance checks the input surface edges against the session edges. `composer-fullwidth-{1,2,3}tiles.png` and corresponding `-glass.png` files. Visual verification covers the default release shell; full-shell was compilation checked. |
| Bottom-right activity | done | `c241b7434f`, `fab09e7a18` | Fixed-height row directly above the input border, after the status stack; pill visibility cannot resize the transcript. Evidence opens upward, within tile edges, without a shadow. Close tooltip added. `composer-activity-{pill,popover}.png` and `-glass.png`; acceptance asserts upward geometry. |
| Optimistic send and dock actions | partial | `3d97d0425e`, `fab09e7a18`, `3c0b5995e6`, `1094dffc63` | Bubble and cleared editor precede session creation/staging/admission. Pending cue does not add row height; pending and confirmed bubbles share width and acknowledgement suppresses entry animation. Failed bubble keeps Retry/Edit and a quiet inline note. Original admission key and staged image payload survive retry. A send during a fenced model/effort write paints locally immediately, then waits only its admission behind that receipt; settings failure retains a failed bubble instead of silently using the previous configuration. Persisted local delivery state reconciles against new owner rows after reconnect. Offline outbox keeps its original key and staged attachments, scrolls immediately, and has Edit. Model labels update before acknowledgement and revert on failure; Stop and existing steer/queue behavior remain. `composer-send-{new-chat-pending,pending,failed,retried}.png`, `composer-model-saving.png`, `composer-send-model-pending.png`, `composer-send-settings-failed.png`; existing `composer-{steered,queued,steer-recovered,attachments}.png`. Five `optimistic_send::tests` cover new chat, acknowledgement/late failure, retry payload, reconnect reconciliation, and persisted retry identity. |
| Model picker speed | done | `b058d2718c`, `3d97d0425e`, `fab09e7a18`, `dae78939f8` | One eager fetch per connection; clicks retain cached rows and do not call the gateway. Catalog persists in the existing private workspace store, scoped by machine endpoint and profile. Explicit Refresh models reads again without closing or emptying the list. Refresh failure retains rows with Retry; refreshed row order preserves existing positions. `composer-model-open-instant.png`; acceptance asserts zero model RPCs on cached open. `drafts::tests::saved_draft_is_reopened_only_in_its_scope` now round-trips a catalog too. |

## Measurements

All desktop timings use the isolated synthetic backend, not Christopher's live gateway or credentials.

- Base click-to-observed-rows: **101.4ms** (`acceptance.Y2dOoavE/runner.log`). Base discarded the connection catalog and fetched again on every open.
- Final passing run: cold catalog RPC **0.602ms**, decode **0.00450ms**. Cached open-to-row construction **8.62–14.20ms**, search/filter **0.0018–0.0029ms**, with **zero RPCs** on open. Rows are constructed in the first menu frame. Driver-observed elapsed time remains about **101ms** because the XTest/probe driver polls and synchronizes in coarse increments; this is not a GPU presentation measurement.
- Fixture backend handler alone: **0.00249ms median**, **0.01635ms maximum**, 1000 direct synthetic requests.
- Real backend cause confirmed on main: the selected custom endpoint's catalog probe still ran on the request thread with its full **5-second** discovery budget despite `non_blocking_catalogs=True`. It now uses the existing profile-context-preserving, fingerprinted background worker. Explicit refresh retains its live behavior.
- `test_current_custom_catalog_warms_off_the_nonblocking_picker_thread` passes with the fix and was run against the original `origin/main` provider module: it **fails** with `live probe blocked the picker request`. The held probe consumed its 10-second test gate on main. The test uses thread identity/events rather than a brittle wall-clock bound.

GPU presentation and large real-provider catalogs were not separately benchmarked. Cold fixture RPC/decode plus one menu frame is well below the 300ms target.

## Checks

- Lib: **134 passed** (`logs/lib-tests.log` under the lane directory).
- Bin: **26 passed**, including the three slider tests (`logs/bin-tests.log`).
- Hidden surfaces: `cargo check --locked --manifest-path apps/desktop-gpui/Cargo.toml --features full-shell` passed.
- Release: locked release build passed (`logs/release.log`).
- Python fixture/script tests: **36 passed, 1 skipped**; skip is the existing integration test that requires an explicitly prepared Shiki worker.
- Backend and sibling tests: **115 passed**, five files, through `scripts/run_tests.sh` (`logs/backend-tests.log`).
- `python scripts/check`: **26 checks passed**, including ruff, ty and code health.
- `git diff --check`: clean.
- Touched Rust files are rustfmt-clean. Whole-crate `cargo fmt -- --check` still fails on **pre-existing untouched formatting** in `frontend_switch.rs`, `landing.rs`, `native_plugins_tests.rs`, `plugin_ui.rs`, `probe.rs`, `remote/transport.rs`, `update_panel.rs`, and `tests/remote_gateway.rs`. Those unrelated lane files were left unchanged. Full output is in `logs/fmt.log`.
- The four existing native dead-code warnings remain; this lane introduces no new warning.

## Integration and remaining uncertainty

- **Ship the Python backend change too**: `hermes_cli/model_switch_providers.py` and the inventory documentation adjustment, with the new backend regression test.
- Effort methods moved out of `chrome_controls.rs` into `composer_effort.rs`; the shell lane should retain that extraction when merging.
- Shared edits in `workspace.rs`, `ui.rs`, `wire.rs`, and workspace persistence are local additions. No Electron code changed. No Mercury code copied. No new icons or third-party notices are needed.
- Windows was not run. New shared Rust code and serialized state are platform-neutral; no Linux-only dependency was added.
- Reconnect reconciliation has state-machine coverage. A real remote transport outage, gateway restart during an unstaged upload, and a process restart with raw, unstaged attachment bytes were not rendered end to end. Raw attachment bytes retain the existing in-memory lifetime; admitted/staged payloads and stable retry IDs persist.
- **Optimistic send is marked partial for offline attachment staging**: queued unstaged attachment sets still use the existing tile-local staging collection, rather than a separate raw-byte snapshot for every outbox entry. The single-message staged-image retry path is verified; several distinct attachment sets queued during one outage are not yet isolated per entry. Text queueing and normal/new-chat/settings-gated sends are implemented and verified.
- A cold custom-provider discovery can finish after the initial cached reply. The new Refresh models action picks up that warmed catalog during the same connection; there is no push notification from that backend worker.
- Existing busy-turn attachment behavior remains: attachments must wait until the running turn finishes; text steering and queueing retain their existing optimistic behavior.
- No native reduced-motion preference was found in the existing GPUI surface. The existing motion handling was preserved; OS-level reduced-motion behavior remains unverified.
