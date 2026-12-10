# Right sidebar lane

Implemented on `7d3bf598d3`. No Electron files, backend routes, dependencies, or shared `ui_settings.rs` changes. No agents were launched and nothing was pushed.

Commits:

- `4e9d8da0cf` — chat artifacts and worktree review sidebar.
- `05ead0c841` — staged diff correctness, preview bounds, connection recovery, nullable tool calls, and additional acceptance coverage.

## Item status

| Item | Status | Commit | Verification / uncertainty |
| --- | --- | --- | --- |
| Docked panel, Artifacts then Changes, 1px seam, hidden initially | done | `4e9d8da0cf` | `rightbar-artifacts.png`, `rightbar-changes.png`, `rightbar-collapsed.png`. Closed state retains a 34px opener rail. |
| Resize sash, saved open state/width/tab, 180ms ease-out | done | both | Rendered journey drags the sash and checks saved JSON; `prefs_are_isolated_and_clamped_without_touching_shared_settings`. No existing reduced-motion setting was found. |
| Active tile ownership | done | both | `rightbar-two-tiles.png`, `rightbar-other-tile.png`; journey switches away and back and checks that another tile's changes disappear. |
| Shortcut and palette command | done | `4e9d8da0cf` | Ctrl+Alt+B opens and closes in rendered acceptance. “Toggle right sidebar” is in both palette inventories. |
| Deliverables, assistant code fences, Markdown file/image links and MEDIA outputs | done | both | `outputs_fold_deliverables_and_promote_assistant_code_only`, `refused_outputs_are_ignored_and_legacy_bridges_fold`, `nullable_tool_calls_do_not_reject_a_chat_snapshot`; `rightbar-artifacts.png`. Cached when messages arrive, rather than reparsed on every render. |
| Image, metric, highlighted code/text previews; Copy; local Open/reveal | done | both | `rightbar-image.png`, `rightbar-image-glass.png`, `rightbar-code.png`; `bounded_unicode_preview_keeps_the_full_clipboard_text`. OS handlers themselves were not launched against the synthetic paths. |
| Artifact metadata and remote binary downloads | partial | both | Rows show kind/status or snippet byte size. Timestamp and file-size enrichment before preview are not implemented. Remote text/images preview through the owner backend; remote binary files offer Copy path, without a download-to-local action. |
| Branch/worktree/base scope, changed-file tree, churn | done | both | `rightbar-changes.png`. Scope is the session cwd and current branch; comparisons are versus HEAD. No branch/worktree switcher was added. |
| Unified diff with independent virtualized scrolling | done | both | `rightbar-diff.png`, `rightbar-diff-glass.png`, `rightbar-staged-diff.png`. Uses `/api/git/file-diff` so staged and unstaged changes agree with the combined file totals. Horizontal scrolling supports long lines. |
| Stage, commit, confirmed revert | done | both | Journey stages a file, opens/cancels a file-named revert confirmation, commits through Enter, and verifies no commit message enters chat. `rightbar-confirm.png`, `rightbar-committed.png`. Mutations pause while the agent runs; commit sends `push:false`. Actual repository mutations were synthetic. |
| Refresh, loading, errors, retry, disconnect recovery | done | both | `rightbar-error.png`; journey retries a failed list and failed diff. Window activation and `tool.complete` hook refreshes. `disconnect_releases_pending_reads_and_mutations_for_explicit_retry` verifies canceled requests cannot leave the panel permanently busy. Live focus/remote outages were not simulated. |
| Dark and Archie Glass surfaces; icon tooltips | done | both | All rightbar captures inspected; dedicated glass captures for artifacts, image and diff. Glass panel uses the palette's elevated color at 90% opacity. Headless captures use a synthetic Walglass palette, not Christopher's live wallpaper. |
| Files tab (stretch) | partial | — | Deferred. Artifacts and Changes are the two shipped tabs. |

## Integration hook

`apps/desktop-gpui/src/right_sidebar_ui.rs:157` adds this public Workspace method:

```rust
pub fn open_right_sidebar(&mut self, tab: RightTab, cx: &mut Context<Self>)
```

The activity lane can call:

```rust
use hermes_desktop_gpui::right_sidebar::RightTab;
app.open_right_sidebar(RightTab::Changes, cx);
```

`RightTab` is also re-exported from `crate::workspace::right_sidebar`. No Window argument is required.

Preferences are separate from the shell-owned UI settings: `right_sidebar::Preferences { open: bool, width: f32, tab: RightTab }`, with defaults `false`, `354`, and `Artifacts`. They are atomically saved to `right-sidebar-<scope SHA256>.json` in the native state directory. The scope matches drafts: backend URL plus owning profile for remote connections, profile for local ones. No additional `UiSettings` fields are required.

## Backend reachability and contracts

The existing GPUI pipe already reaches the discovered API origin and mints a profile-owned `native-http` ticket (`scripts/gateway_bridge.py:193-217`). Rust's remote transport already supports authenticated HTTP too (`src/remote/transport.rs:343-425`). This lane only extends their explicit client allowlists.

Reused existing GET routes: `/api/git/status`, `/api/git/review/list`, `/api/git/file-diff`, `/api/fs/read-text`, `/api/fs/read-data-url`. Reused POST routes: `/api/git/review/stage`, `/api/git/review/revert`, `/api/git/review/commit`. These correspond to Electron's facade (`apps/desktop/src/lib/desktop-git.ts:78-107`) and existing backend handlers (`hermes_cli/web_routers/git.py:168-189,215-232`; `hermes_cli/web_routers/files.py:1214,1474`). No backend code was added.

Both transports bind the authenticated profile; the remote transport removes any caller-supplied profile before constructing its query. Unsupported/older gateways produce a recoverable panel error. Snapshot parsing accepts both absent and null `tool_calls`.

## Verification

- Library tests: **114 passed** using the requested `--locked --no-default-features --lib` command.
- Binary tests: **8 passed** using the requested `--locked --bin hermes-desktop-gpui` command.
- Release build: **passed** using the requested locked release command.
- Hidden surfaces: `cargo check --locked --manifest-path apps/desktop-gpui/Cargo.toml --features full-shell` **passed**.
- `python scripts/check`: **all 26 checks passed**.
- `scripts/run_tests.sh apps/desktop-gpui/scripts/test_right_sidebar_routes.py`: **2 passed**. Both route contract tests were also run against the released base's `workflow_routes.py`; both failed there with `unsupported_request`, then passed with these changes.
- Added remote transport contract test: `sidebar_routes_use_the_authenticated_profile_and_fixed_endpoints`.
- New Rust modules pass `rustfmt --check --edition 2024 --config skip_children=true`; `git diff --check` passes.
- Repository-wide `cargo fmt --check` remains **blocked by pre-existing formatting differences** in released files such as `frontend_switch.rs`, `gateway.rs`, `composer_ui.rs` and existing tests. The base's `frontend_switch.rs` was separately checked with the same formatter and also fails. `cargo fmt` was run, then unrelated formatting churn was restored to respect lane boundaries. New/edited feature hunks are formatted.
- The five existing binary warnings remain: the unused import in `highlighting.rs`, `Page::glyph`, `LANDING_WIDTH`, `NativeToggle`, and `portal_art`. No new warning originates in the new modules.

## Rendered acceptance

Final passing artifact directory:

`/home/christopher/.cache/pantheon-polish/lanes/rightbar/acceptance.RmGGlJJn`

The final 15 rightbar PNGs were inspected, including a contact sheet and the staged diff at full size:

- `rightbar-artifacts.png`, `rightbar-artifacts-glass.png`
- `rightbar-image.png`, `rightbar-image-glass.png`, `rightbar-code.png`
- `rightbar-changes.png`, `rightbar-diff.png`, `rightbar-diff-glass.png`, `rightbar-staged-diff.png`
- `rightbar-two-tiles.png`, `rightbar-other-tile.png`, `rightbar-collapsed.png`
- `rightbar-error.png`, `rightbar-confirm.png`, `rightbar-committed.png`

The journey still ends by writing `shell-quota-refreshed.png`. Existing shell checks were made MVP-aware: they check visible icons and use sidebar Settings rather than requiring hidden rail controls. The fixture additions are isolated in `seed_rightbar`, `rightbar_get`, and `rightbar_post`.

The supplied `recon.out.md` was absent. The available `recon.md` contained the recon assignment rather than results, so implementation was checked against the released source and Electron references directly. The verbatim request and Gimme reference were read.
