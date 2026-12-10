# Plugins lane — round 3

## 1. GenUI — done

Primary commit: `3540d9ffdd`. Follow-ups: `6f4e104028`, `bbed99969f`, `886423b5ba`.

- Local and remote transports serve GenUI REST in its own namespace and the connection's owning profile. Quota retains the fixed CLI capability; plugins cannot choose an origin, profile, arbitrary RPC method or CLI argv.
- Fixed the local bridge's rejection of custom profile homes. Its native grant resolves `current` in the discovered home.
- Refresh and Retry reissue requests, retain the board, show progress and recover. Errors are explained after the real wire decoder normalizes their codes. Missing/disabled plugins and missing boards do not offer futile retries or keep polling.
- Missing inventory, loading and empty Today states have explicit presentation.
- Today and board commands are reachable in the compact shell. Plugin settings links are also visible there. Built-in palette commands retain their previous precedence.
- Native panes reserve their width in tile geometry, have a hairline separator, and restore chat focus when closed. Plugin actions, retry, and subsequent shortcuts work together.
- Independent remote HTTP requests do not hold the account refresh mutex during network I/O. Plugin consent refusal does not sign out the account. The local bridge has four HTTP workers.

Verification:

- `remote_genui_reads_today_board_and_persists_state_in_the_owning_profile`: real `remote_fixture.py` gateway/OIDC/tickets, bundled GenUI board/Today routes, state write/read, and the actual local bridge HTTP reader with native grants. The same test discovers/invokes the Python example through both transports.
<!-- no-tmp: ok - historical negative-control artifact from the original lane report -->
- This GenUI remote regression was run in an isolated checkout of `84162bd6fba9` and **failed on base with `plugin_request_refused`**. Evidence: `/tmp/pantheon-genui-base-regression.log`.
- Library regressions include `genui_retry_reissues_requests_keeps_content_and_reports_missing_backend_honestly`, `native_error_messages_survive_the_real_gateway_wire_decoder`, `known_genui_directive_names_missing_and_disabled_backends_without_a_retry`, and `empty_genui_today_explains_how_to_add_content_without_inventing_an_error`.
- Existing GenUI catalog/state/poll, quota, memory and appearance contracts pass. Memory and quota also have rendered regression captures.

Screenshots: `plugins-genui-blocks.png`, `plugins-genui-blocks-three-tiles.png`, `plugins-genui-today.png`, `plugins-genui-today-glass.png`, `plugins-genui-board.png`, `plugins-genui-error-retry.png`, `plugins-genui-recovered.png`.

## 2. Python-hosted native plugins — partial

The protocol, generic host, SDK, examples and required page/pane/command/settings/action demonstration are done. Arbitrary Python session-row trees are not yet integrated into sidebar rows.

Primary commit: `fbcdb98c39`. Follow-ups: `6f4e104028`, `bbed99969f`, `886423b5ba`.

- `plugins.manage` advertises `native_ui` declarations without importing plugin code. One generic Rust `Plugin` implementation renders the existing native Node ABI and performs scoped effects.
- Gateway protocol: `POST /api/native-plugins/<id>/call`, with load/render/act/optional poll and a typed request boundary. The gateway checks the current profile's consent before execution and again before returning the result. Older inventories omit Python contributions; missing lifecycle endpoints fail clearly.
- Each call uses a disposable Python worker on the gateway, bound to the profile before plugin import. Calls have a three-second gateway deadline and an eight-second client budget. Launch credential environment variables and gateway tokens are not passed to the worker. No CPython dependency or rebuild is needed on the desktop.
- State lives in View/local/profile-scoped host preferences, not worker globals. Cached rendering performs no network I/O. Optimistic local values, increments, toggles and text/kind patches apply immediately; failures restore transient state and offer Retry. Revision and scope fences reject late replies.
- Payloads, trees and effects are bounded. Duplicate control keys are refused; optimistic text expansion obeys the native text budget.
- `hermes_cli/native_plugin_ui.py` supplies typed helpers. `PLUGINS.md` contains a complete one-file-plus-manifest authoring example and the protocol contract.
- `plugins/native-ui-example` is a real Observatory example with page, pane, commands, settings, directive, status, stateful actions and polling.
- `plugins/native-session-appearance` ports the compiled settings surface's eight swatches, custom color, 24 glyph choices and reset using the same per-session preference map shapes. Incomplete color drafts survive, and reset clears pending selection state.

Mercury's host README, process decision and implementation were studied. The process boundary was the useful pattern. Running UI logic on the gateway supports remote clients and avoids shipping CPython in every desktop binary. No Mercury code was copied, so no new third-party notice was needed.

Verification:

- Python handler/real-worker tests: 8 tests in `tests/hermes_cli/test_native_plugin_protocol.py`, including profile isolation, launch-secret stripping, discovery without import, timeout/exception recovery, real HTTP entry/consent, and appearance state/reset contracts.
- Rust fake-transport tests cover discovery, cached rendering, immediate updates, repeated pending increments, rollback/retry, disablement, old inventories, route refusal, stale scopes and bounded pending text.
- Real local and remote gateway integration invokes the actual Python example. Rendered fixtures call the actual example callbacks; they do not contact installed plugins or a model.

Screenshots: `plugins-python-example-page.png`, `plugins-python-example-action.png`, `plugins-python-example-pane.png`, `plugins-python-example-error.png`, `plugins-python-example-settings.png`, `plugins-python-example-appearance-port.png`, `plugins-python-example-pane-glass-narrow.png`.

Limits and uncertainty:

- The Python appearance example has its own preference namespace. It demonstrates settings parity and does not replace the compiled sidebar decoration; both plugins remain available.
- Metadata accepts every native Area. Pages/panes/commands/settings/status/directives use the native host. Session-row decoration remains the existing compiled integration.
- Python fault isolation is not a sandbox for untrusted code. Module globals do not survive calls. Static metadata has a bounded 128-declaration lifetime cache because the existing Plugin ABI uses static callback metadata; profile state is not interned.
- External enable/disable changes are reflected by the ten-second inventory refresh; every backend call checks consent immediately. The app refreshes inventory after its own toggle acknowledgement.
- Linux was tested. No Windows cross-build or installed-gateway test was performed; no Linux-only shared dependency was added.

## Final verification

- Rust library: **141 passed**.
- Binary: **23 passed**.
- `cargo check --locked --manifest-path apps/desktop-gpui/Cargo.toml --features full-shell`: passed.
- Locked release build: passed. Four existing warnings remain in pages/theme/workspace code; no new warnings in touched code.
- `cargo fmt` was run; unrelated baseline formatting churn was kept out of this lane's diff.
- Script + protocol suite through `scripts/run_tests.sh`: **44 passed, 1 skipped**, 12 files.
- Real remote integration suite: **4 passed** (GenUI/Python, quota, stored listing, reconnect/single admission).
- `python scripts/check --base 84162bd6fba9`: **all 26 checks passed**.
- Boundary lint and public-surface check passed. Catalog import check: no pinned catalog plugin loses a core import, 2514 entries indexed.
- Extra backend coverage: native plugin websocket auth passed. `tests/hermes_cli/test_dashboard_plugin_routes_secret_scope.py` hit three setup errors in the supplied interpreter: the home I/O guard rejects its own symlinked runtime `lib-dynload` directory under the real Hermes home. The guard was not weakened.

## Rendered acceptance and artifact directories

**Full default acceptance passed:**

`/home/christopher/.cache/pantheon-r3/lanes/plugins/acceptance.WjCRYsgi`

**Final focused acceptance on the last bounded-tree build passed:**

`/home/christopher/.cache/pantheon-r3/lanes/plugins/acceptance.insOkp9K`

Both end with `shell-quota-refreshed.png`. All required plugin screenshot names are present. PNGs were opened and visually inspected, including error/recovery, the 1600px three-column layout, the Python appearance surface, and the 1024px glass pane. Earlier failed captures remain preserved in this lane's `acceptance.*` directories.

## Backend/Python files touched

Production:

- `hermes_cli/native_plugin_protocol.py`
- `hermes_cli/native_plugin_ui.py`
- `hermes_cli/native_plugin_worker.py`
- `hermes_cli/web_routers/native_plugins.py`
- `hermes_cli/plugins_manifest.py`
- `hermes_cli/web_server_dashboard.py`
- `tui_gateway/methods_tools.py`
- `apps/desktop-gpui/scripts/gateway_bridge.py`
- `apps/desktop-gpui/scripts/plugin_routes.py`
- `plugins/native-ui-example/__init__.py`, `plugin.yaml`
- `plugins/native-session-appearance/__init__.py`, `plugin.yaml`

Fixtures/tests:

- `apps/desktop-gpui/scripts/fixture.py`
- `apps/desktop-gpui/scripts/remote_fixture.py`
- `apps/desktop-gpui/scripts/shell_acceptance.py`
- `apps/desktop-gpui/scripts/plugins_acceptance.py`
- `apps/desktop-gpui/scripts/test_plugin_routes.py`
- `tests/hermes_cli/test_native_plugin_protocol.py`

No Electron files or new icon assets were changed. Small cross-surface edits expose native commands/settings in `palette_ui.rs` / `settings_ui.rs`; `ui.rs` has one local line reserving native pane width in the existing shell geometry.
