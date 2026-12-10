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
