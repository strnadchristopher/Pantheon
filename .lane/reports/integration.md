# GPUI polish integration

Integrated on `noah/polish`, based on `origin/main` at `7d3bf598d327`.

| Change | Commit |
| --- | --- |
| Previously merged composer lane | `5bc27912a6` |
| Transcript merge | `bee3152a59` |
| Activity merge | `cbcdcb2c2f` |
| Integration fixes and combined acceptance coverage | `53f6957326` |

The composer, transcript, and activity branch tips are ancestors of the integrated tree. Neither `noah/polish-shell` nor `noah/polish-rightbar` was merged. No other lane worktree was changed. Nothing was pushed, rebased, or amended. Commits used `LEFTHOOK=0`.

## Conflict resolutions

### Transcript merge

- `.lane/REPORT.md`: retained both complete reports as `reports/composer.md` and `reports/transcript.md`. Removed the shared report filename. Both files are byte-for-byte copies of their lane reports.
- `scripts/fixture.py`: retained the composer catalog, model mutation, attachment upload/retry, dictation, steer, queue, and creation helpers, together with transcript history, fenced rewind/branch mutations, and streaming fixtures. Composer requests run before the ordinary dispatcher; transcript rewind/branch and reasoning still use their mutation dispatcher.
- `scripts/shell_acceptance.py`: retained the composer icon checks, including layout icons, and the Simplified shell settings fallback. Runs the complete composer and transcript journeys before the existing quota-refresh conclusion.
- `src/ui.rs`: combined the user bubble's Sending/Steered/Queued labels with the transcript's enumerated Markdown blocks and selection bindings. Retained the additive drop, keyboard, message-action, selection, fade, follow, and fixture-observation hooks.
- `src/workspace.rs`: retained both sets of operation variants and reply handlers. Composer's optional attachment continuation and separate image/file staging signatures win over the older image-only signature. Running input goes through steer/queue; idle edited messages go through fenced rewind; ordinary sends retain deferred creation. Snapshot installation retains model state and transcript scroll/selection handling.

### Activity merge

- Relocated the incoming report to `reports/activity.md`, also byte-for-byte unchanged; `.lane/REPORT.md` remains absent.
- `src/activity_rows.rs`: the activity lane's real implementation replaces the transcript stub. Adapted its shared Markdown call to the transcript renderer's additional selection argument. The real hook accepts `&mut Context<Workspace>` and compiles at the retained transcript call site.
- `src/ui.rs`: retained one machine-notice route before user/assistant rendering, with both lanes' fixture anchors, calling the real activity renderer. Retained the tool-row route and grouping projection. Made the transcript Markdown renderer `pub(crate)` so expanded activity reports share its code-block/table/link styling.
- `src/workspace.rs`: combined detached scroll capture with session-owned activity reset and todo hydration. Retained activity event ownership/replay fences, status snapshots, deferred tool admission, and transcript/composer state.
- `src/lib.rs`: retained both `dictation` and `activity_state` exports.
- `scripts/shell_acceptance.py`: retained all three complete journeys and the final `shell-quota-refreshed.png`. Each journey starts from its original single empty tile; stored fixture sessions survive. This avoids extra composer tiles squeezing the next lane's transcript into a short viewport.

Automatically merged `wire.rs`, `composer_ui.rs`, `main.rs`, and workflow HTTP allowlists were reviewed. Queued submit, archived message state, activity metadata/tool/todo fields, the status-stack composer hook, audio POST, and the two read-only Git routes remain present.

## Integration fixes

Activity projection changes and expansion now preserve a detached reader's position. Unchanged projections avoid unnecessary full list resets; grouping maps the current message to its visible representative.

The rendered journey also exposed a settlement edge when the reader is inside the live reply: inserting the persisted assistant row moves the old stream anchor past that row, and removing the stream can resume follow. Settlement now maps that anchor and its offset onto the persisted assistant row before snapshot hydration.

The acceptance check explicitly returns to the live tail, waits until it exceeds 10,000 characters, detaches inside the stream, and requires a detached message position after completion. It failed on the pre-fix integration binary with `settlement reset the scroll position` in `/home/christopher/.cache/pantheon-polish/acceptance.Hm8JtoUU`, then passed with the fix. Temporary diagnostic logging and the isolated-journey switch were removed. Only the fixture observer's `transcriptScrollItem` remains to make the assertion precise.

Added `integration-combined-dark.png` and `integration-combined-glass.png`: a multiline transparent composer, live transcript/tool row, two workers, todo progress, background process, and worktree summary in one chat.

## Gate results

Run from the worktree root with `CARGO_TARGET_DIR=/home/christopher/.cache/pantheon-polish/target` and `CARGO_BUILD_JOBS=8` for the Cargo gates.

| Gate | Result |
| --- | --- |
| `cargo test --locked --manifest-path apps/desktop-gpui/Cargo.toml --no-default-features --lib` | **120 passed**, 0 failed, 0 ignored |
| `cargo test --locked --manifest-path apps/desktop-gpui/Cargo.toml --bin hermes-desktop-gpui` | **10 passed**, 0 failed, 0 ignored |
| `cargo build --locked --release --manifest-path apps/desktop-gpui/Cargo.toml` | Passed |
| `cargo check --locked --manifest-path apps/desktop-gpui/Cargo.toml --features full-shell` | Passed |
| `python scripts/check` | **26 checks passed**, 0 blocking/advisory health findings |
| `scripts/run_tests.sh` for activity routes/fixture, native fixture, draft scene, intro layout, and transcript highlighting | **20 passed**, 0 failed, **1 skipped**, across 6 files |
| `bash /home/christopher/.cache/pantheon-polish/acc` | Passed all three journeys and final quota refresh |
| `git diff --check` | Passed |

The one Python skip is the optional prepared Shiki-worker test. Rust fallback highlighting and rendered syntax-color assertions passed. Release/full-shell compilation retains the four existing MVP warnings (`pages::glyph`, `LANDING_WIDTH`, `NativeToggle`, `portal_art`) and the dependency future-compatibility notice for `proc-macro-error2`; no new warnings were introduced.

Whole-crate `cargo fmt --check` still fails on existing formatting drift, starting in untouched `frontend_switch.rs`. A temporary copy of that exact file from `7d3bf598d3` independently fails the same formatter. Integration edits were kept local; the activity state module was rustfmt-formatted. Unrelated formatting was not rewritten.

Gate logs are `/home/christopher/.cache/pantheon-polish/integration-{lib,bin,release,full-shell,check,python-tests}.log`. Formatting evidence is in `integration-format.log` and `integration-format-base.log` beside them.

## Rendered acceptance and visual review

Final passing artifact directory:

`/home/christopher/.cache/pantheon-polish/acceptance.i872yL1J`

Contains **59 named acceptance PNGs**: composer 17, transcript 19, activity 18, shell 3, integration 2, plus the runner's `frame.png`. Opened all named captures through 12 labeled contact sheets in `visual-review/`, and inspected key combined, selection, code, reopened-worker, expanded-report, and detached-settlement images at full size.

- Composer: transparent hairline surface, content-driven growth/midpoint/shrink, attachments and retry, dictation states, existing-chat model popover/persistence, effort, steer/queue, and recovery remain intact.
- Transcript: selection and context menu, code Copy/check, message actions/edit/fork/retry, light/dark/Glass surfaces, top fade, and detached follow control remain intact. The machine-authored result is a thin expandable activity item.
- Activity: workers, summary/expansion, confirmed stops, reopened snapshots, todo/process/worktree shelves, grouped tools/arguments, and expanded Markdown report remain readable together with the composer. No new overlap or clipped composer/status controls was observed.
- The small New chat header strip below the focused activity tile is intentional existing tiling behavior (`tiling::fullscreen` retains other tiles' headers). The sidebar/header/update styling is still the pre-shell-lane styling. It was not redesigned in integration.

The Glass captures use synthetic palettes and a private headless display. Real wallpaper composition/blur, physical microphone capture, and deployment against an older installed backend remain outside this acceptance run; the lane reports retain those limits. No real chats, wallpaper, installed client, or live model were used.

The shared outer runner at `/home/christopher/.cache/pantheon-polish/run-shell-acceptance` was given a **240-second timeout instead of 100 seconds** to accommodate all three journeys together. Its previous contents were saved as `integration-run-shell-acceptance.before` beside it. This is an external test-harness adjustment, not a tracked application change; the command remains exactly `bash /home/christopher/.cache/pantheon-polish/acc`.

The supplied `recon.out.md` was absent. Contracts were checked against source, the shared/lane briefs, and the preserved lane reports.

## Round 2: right sidebar and shell

Integrated on `noah/polish` after round 1 (`ea5c6f29db`).

| Change | Commit |
| --- | --- |
| Merge right sidebar | `12b4df58d9` |
| Merge shell | `77a881c9c0` |
| Integration glue, fixes, formatting and acceptance coverage | `26374eb2dd` |
| Shared review refresh, stream anchor fix and deterministic acceptance timing | `ab35c13eaa` |

All five UI lane tips are ancestors of the integrated tree. Rightbar and shell reports are preserved byte-for-byte as `reports/rightbar.md` and `reports/shell.md`. Nothing was pushed, rebased or amended; no lane worktree was changed. All commits used `LEFTHOOK=0`.

### Conflicts and resolutions

- **Rightbar: `fixture.py`.** Kept transcript seeding and added rightbar seeding. Kept the activity-specific Git fixture and the rightbar Git/file dispatcher, plus both audio and Git mutation POST handlers. Completed activity file rows with the sidebar's required `staged` field. Synthetic Git totals now agree between activity and the sidebar.
- **Rightbar: `shell_acceptance.py`.** Retained activity/reset helpers and the entire rightbar journey, plus the composer and transcript journeys and final quota-refresh assertion.
- **Rightbar: `workflow_routes.py`, `remote/transport.rs`.** Combined the read allowlists and preserved audio transcription alongside Git stage/revert/commit. Profile-bound transport and explicit fixed routes remain in place.
- **Rightbar: `workspace.rs`.** Retained both operation/reply handlers and artifact collection during snapshot hydration. Preserved the composer's model state instead of the incoming older unconditional model reset.
- **Shell: `main.rs`, `workspace.rs`, `ui.rs`.** Retained all feature modules, shell state, rightbar state, fixture observations, and both render synchronization hooks. Shell owns the appearance defaults, Settings, headers, left sidebar, tile seams and controls. Removed the stale transcript fade call to `ArchieColors::backdrop`; it now reads the shell palette's backdrop in glass and stage color otherwise. Split the combined fixture JSON into separate assignments to stay below the macro recursion limit.
- **Shell: `shell_acceptance.py`.** Retained the shell's icon inventory and complete shell journey. Shell runs before other journeys so first-launch Glass is tested before any palette is written. Each subsequent lane starts from its own empty tile. All lane appearance helpers now use the shell's Light/Dark/Walglass selector and Transparent switch; no removed Portal/Archie buttons are required.
- **Automatically merged `wire.rs`.** Removed duplicate `tool_calls`/`tool_call_id` fields and constructors. Kept the activity lane's coherent `Vec<Value>` contract and null-to-empty decoder, adapting artifact collection to that contract. Removed the newly unused `UpstreamStatus` test import.
- **Bundled icon contract.** Bounded the icon scanner to actual `icon` calls and added the rightbar helper's icon argument. Added a notice for the original transcript icons and preserved their stroked appearance inside a `fill="none"` group under the required `currentColor` SVG root. The current icon test fails on an isolated pre-glue merge-tree copy (missing notice) and passes after the fix. The initial combined Python run also exposed two failures in this file; the final complete run is green.

The first complete acceptance run passed in `acceptance.eFnf3eeG`. Repeated pre-settlement failures exposed a real live-row invalidation defect: GPUI's `ListState::splice` resets an anchor inside the replaced row to offset zero. The same invalidation line exists in the released base (`7d3bf598d3`, introduced by `51dcdcc14c`); both live invalidation call sites were checked. The deterministic paused run in `acceptance.Dovg5E9f` showed the reader pushed from the stream into the previous message. After extracting the existing invalidation into a helper, its regression test failed with **0px instead of 180px** before preservation was added (`integration2-stream-regression-before.log`).

The helper now restores a detached anchor after invalidation, and completed reveal state no longer triggers redundant invalidation every frame. The regression test covers repeated invalidation inside the stream, a history anchor, and tail-follow. The rendered check pauses the synthetic transport at 12,000 characters, returns to the live tail when needed, detaches, then resumes the remaining 6,000 characters. It requires a positive detached offset, a persisted message anchor after settlement, and preservation of that exact offset within 1px. The final run detached at 6,070px inside the live row and passed settlement with that offset preserved.

Diagnostic failures are retained, not counted as passes: `acceptance.DyuJa2Ow` first exposed the detach failure; `acceptance.1zjajDQA` and `acceptance.Y7rCkoUI` still used the earlier embedded fixture before release was rebuilt; `acceptance.OGZeytzr` passed the shared review/commit assertion then caught a preferences assertion racing mouse-up persistence. The latter now waits for the persisted width, which was correct on inspection. Logs are `integration2-acceptance-{detach,follow,embedded-fixture,width,stream-anchor}-failure.log`; each artifact directory also retains its runner log.

### Cross-lane glue

- Clicking **Made changes** activates its owning tile, preserves the existing expandable file shelf, and calls `Workspace::open_right_sidebar(RightTab::Changes, cx)`. Successful sidebar mutations also refresh the owning tile's activity Git summary and its expanded review list. The rendered commit check requires both to reach zero files, while preserving the chat's messages.
- Transcript **file links** and **code language headers** open `RightTab::Artifacts` through a tile-owned selection event and Workspace subscription. This preserves ownership across tiles. Ordinary web and mail links retain external navigation, and code Copy remains independent. Rendered checks exercise both entry points; a unit test covers file/web destination classification.
- Composer, transcript and rightbar tooltip views now use `shell_widgets::Tooltip`. The composer's existing `hint` helper remains a thin adapter for its existing callers.
- The rightbar's left seam is exactly one `palette.hairline` pixel; its surface is `palette.sidebar`. This reuses the shell's darker wallpaper-derived glass veil, including transparent Light/Dark and missing-Walglass fallback, instead of the older independent elevated 90% fill.
- Ran `cargo fmt` and retained formatting only for shell-touched Rust files and intentional integration glue. Other Rust files were restored byte-for-byte, including unrelated formatting in `wire.rs`. All **15 shell-touched Rust files** pass targeted `rustfmt --check --edition 2024 --config skip_children=true`. Whole-repository formatting drift from round 1 remains outside this work.

### Combined gates

Cargo commands used `CARGO_TARGET_DIR=/home/christopher/.cache/pantheon-polish/target` and `CARGO_BUILD_JOBS=8`.

| Gate | Result |
| --- | --- |
| `cargo test --locked --manifest-path apps/desktop-gpui/Cargo.toml --no-default-features --lib` | **129 passed**, 0 failed, 0 ignored |
| `cargo test --locked --manifest-path apps/desktop-gpui/Cargo.toml --bin hermes-desktop-gpui` | **23 passed**, 0 failed, 0 ignored |
| `cargo build --locked --release --manifest-path apps/desktop-gpui/Cargo.toml` | Passed |
| `cargo check --locked --manifest-path apps/desktop-gpui/Cargo.toml --features full-shell` | Passed |
| `scripts/run_tests.sh apps/desktop-gpui/scripts/test_*.py` | **35 passed**, 0 failed, **1 skipped**, across **11 files** |
| `python scripts/check` | **26 checks passed**, 0 blocking/advisory health findings |
| Targeted shell formatting | **15 files passed** |
| `bash /home/christopher/.cache/pantheon-polish/acc` | Passed all five lane journeys and final quota refresh |
| `git diff --check` | Passed |

The Python skip remains the optional prepared Shiki-worker check. Release and full-shell retain the four pre-existing MVP warnings (`pages::glyph`, `LANDING_WIDTH`, `NativeToggle`, `portal_art`) and the dependency future-compatibility notice for `proc-macro-error2`; no new warnings remain.

Logs are `/home/christopher/.cache/pantheon-polish/integration2-{lib,bin,release,full-shell,python-tests,check,format,base-icons,acceptance}.log`. The existing external 240-second acceptance timeout was sufficient and was not changed in round 2.

### Rendered acceptance and remaining limits

Final passing artifact directory:

`/home/christopher/.cache/pantheon-polish/acceptance.PNzke4Rn`

Contains **91 named acceptance PNGs**: shell 19, composer 17, transcript 18, activity 18, rightbar 15, integration 4, plus the runner's `frame.png`. Reviewed the named captures through 16 labeled contact sheets in `visual-review/` and key images at full size.

- `integration-combined-glass.png` shows one chat with the shell header/sidebar, a transcript code block and live tool row, two subagents, todo progress, a background process, Made changes, a multiline transparent composer, and the right sidebar open on Changes. The matching Dark capture also passes. The journey requires the code, composer, workers and changed-file anchors together.
- `integration-transcript-artifacts.png` and `integration-transcript-file-link.png` verify the code-header and file-link entry points. Rightbar coverage retains resize/persistence, active-tile ownership, image/code previews, retry, staged diff, confirmed revert cancellation, commit without chat submission, and keyboard toggle.
- Shell appearance combinations, archived/restore controls, first-launch fallback, update badge/tooltip, hidden-sidebar recovery and two/three-tile seams remain intact. Composer steer/queue/recovery, attachment retry, dictation, model persistence and height animation remain intact. Transcript selection/Copy/edit/fork, syntax colors, top fade and detached stream settlement remain intact. Activity stop/recovery, grouped tools and expanded reports remain intact.
- No new clipping, overlapping controls, doubled tile/sidebar seams, or mismatched rightbar glass surface was found. The blank draft tile in some isolated lane captures and the small retained tile header during fullscreen are existing tiling behavior, not new integration chrome.
- The native session-control plugin still paints the grey controls/dots on sidebar rows; those are outside the shell lane's idle-dot treatment and were not redesigned. The closed rightbar retains its lane's 34px opener rail.
- All wallpaper, chats, Git mutations and audio are synthetic and isolated. Real compositor blur/wallpaper, physical microphone input, external file handlers and compatibility with the deployed backend are not established by this run. The rightbar report's existing partial items (metadata enrichment, remote binary download, Files tab) remain partial. No installed client/backend was restarted and no live model was used.

The design guidance was rechecked against the captures for cohesion, typography, contrast, spacing, clipped edges, centered controls, restrained surfaces/motion and working interactions. The user's specific hairline/Glass design and the shell lane's tokens were preserved; no redesign was introduced.
