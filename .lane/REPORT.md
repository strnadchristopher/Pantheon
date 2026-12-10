# Transcript lane report

Implementation commits: `c447ed29f2` (`feat(gpui): polish transcript selection, actions, code and scrolling`) and `8178f9e840` (`fix(gpui): preserve unsent drafts when regenerating replies`). Acceptance fixtures and this report are in the following test/report commit.

Primary rendered artifacts: `/home/christopher/.cache/pantheon-polish/lanes/transcript/acceptance.f5P0eQat`.
Previous complete passing run: `/home/christopher/.cache/pantheon-polish/lanes/transcript/acceptance.nUUZNsMP`.
All screenshot names below are relative to the primary artifact directory. PNGs were visually inspected, including the dark, light, and synthetic Archie Glass surfaces.

| Item | Status | Commit | Verification and limits |
| --- | --- | --- | --- |
| 1. Selectable text | done | `c447ed29f2` | `transcript-selection.png`, `transcript-selection-menu.png`, `transcript-stream-selection.png`; journey asserts prose-to-code drag, Ctrl+C/paste, context-menu Copy, word/paragraph clicks, and a nonempty streaming selection whose endpoints survive later deltas. `click_boundaries_preserve_unicode_and_paragraphs` and `selection_spans_blocks_in_both_directions_and_survives_append` pass. Selection uses shaped UTF-8 runs and a tile-owned entity; no history-wide layout. Cross-message selection and selection auto-scroll are not promised. |
| 2. Code blocks | done | `c447ed29f2` | `transcript-code-copy.png`, `transcript-code-copied.png`, `transcript-theme-light.png`, `transcript-theme-archie.png`. Copy icon sits at the right; the check lasts 1.5 seconds, with assertions for appearing/resetting. Surface uses ink at 2.5% dark / 1.8% light, an 8% hairline, and 7px radius. Existing optional Shiki remains; a bounded, asynchronous Rust lexer supplies installed builds that lack a prepared Shiki worker. `offline_highlighting_preserves_unicode_bytes_in_both_themes` passes; rendered code has at least three syntax colors. The fallback is intentionally a small lexer, not a complete language grammar. |
| 3. Message actions | done | `c447ed29f2`, `8178f9e840` | `transcript-assistant-actions.png`, `transcript-user-actions.png`, `transcript-edit.png`, `transcript-fork.png`. Journey verifies Edit replaces the prior turn instead of appending, Retry advances execution generation while preserving an unrelated unsent draft, and Fork retains history through the selected durable row. Copy takes original markdown. Controls have tooltips. Mutations are disabled while busy and for archived rows. Missing revisions produce an update-backend notice; refusals refresh history without replaying the mutation. |
| 4. Top fade | done | `c447ed29f2` | `transcript-top-fade.png`, `transcript-glass-top-fade.png`. A 40px gradient overlays the actual stage color; Archie uses its tinted window backdrop because its stage is transparent. This adds a subtle extra tint over wallpaper at the very top rather than attempting an unsupported GPUI alpha mask. It is absent at scroll offset zero and when the content does not overflow. |
| 5. Scroll/follow | done | `c447ed29f2` | `transcript-stream-bottom.png`, `transcript-after-stream-scrolled.png`; journey asserts the button during streaming, continued detached position after completion/hydration, and follow resuming after click. Unread content gets an accent dot. Return takes about 180ms and user wheel input cancels it. Fixed the existing `Tile::install` list reset that silently resumed follow after a completed turn. |
| 6. Machine notices | done, stub body | `c447ed29f2` | `transcript-background-result.png`; `backend_notices_never_take_the_user_bubble_path` covers all eight Electron notice kinds. Routes before user/assistant rendering. The activity lane should replace the minimal body in `activity_rows.rs`; signature is `pub fn render_background_result(msg: &Message, palette: &Palette, cx: &mut App) -> AnyElement`. No rich activity rendering was copied into this lane. |
| 7. Markdown | done | `c447ed29f2` | Theme screenshots show column-aligned tables with hairlines, a 1px quote rule, consistent block gaps, and preserved inline styles. HTTP(S)/mailto links retain destinations, use a pointing cursor and hover underline, and call GPUI `open_url`; fixtures do not launch a real browser. `links_keep_destinations_and_tables_preserve_cell_styles` and `table_rows_remain_separate` pass. The table regression was compiled against the released `markdown.rs` and failed behaviorally: one block instead of three. |

## Backend contract and recovery

The released canonical GPUI connection explicitly rejects Electron's legacy `prompt.submit` truncation parameters (`gateway/session_controls.py::submission`). Instead of sending unsupported or silently destructive parameters, message actions use the owner's `session.mutate` operations:

- Rewind: `operation: "rewind"`, `payload.target_message_id`, a new request ID, `expected_revision`, and `expected_generation`.
- Fork: `operation: "branch"`, `payload.through_message_id`, and the same fences. The returned child is resumed to obtain its authoritative row IDs.
- Edit performs no mutation until Send. After a successful rewind, resume authoritative state, then submit the intended prompt using the ordinary admission path. The ask remains in the composer, or in the existing Restore recovery surface when another draft is present, if resumption or submission fails. Retry preserves an unrelated unsent draft and refuses to borrow its attachments. Rewind and resubmit are two operations, not an atomic combined RPC; there is no automatic destructive retry.

The additive `Message.archived` field defaults to false for older snapshots and prevents compressed historical rows from becoming mutation targets. An edit never enters the ordinary offline outbox.

## Checks

- Locked release build: passed. No new Rust warnings; the four remaining warnings already existed (`pages::glyph`, `LANDING_WIDTH`, `NativeToggle`, `portal_art`). The old highlighting import warning was removed.
- Locked no-default-feature lib tests: **113 passed**.
- Locked binary tests: **8 passed**.
- `full-shell` compilation: passed; hidden surfaces retained.
- `python scripts/check`: **26 checks passed**.
- `scripts/run_tests.sh apps/desktop-gpui/scripts/test_transcript_highlight.py`: runner passed, integration test explicitly **skipped** because no prepared Shiki worker was supplied. Rust fallback and token preservation tests ran; no Shiki integration result is claimed.
- Rendered Gamescope acceptance: passed; ends with `shell-quota-refreshed.png`. The shell journey was repaired to test the actual Simplified sidebar controls instead of requiring hidden rail icons. Transcript fixture content and mutations live in separate methods; the independent journey is `scripts/transcript_acceptance.py`.
- `git diff --check`: clean. New modules and changed transcript regions were rustfmt-formatted. **Repository-wide `cargo fmt --check` remains blocked by formatting drift already on the released base**, including unrelated shell/status rendering and other lanes' files. Running rustfmt on the released `ui.rs` independently also fails. Those unrelated changes were deliberately restored to honor the narrow shared-file rule.

## Performance

Same headless runner, `PARITY_LONG=1`, `PANTHEON_FRAME_LOG=1`, 400 historical messages, roughly 6,000 streamed characters, 480 wheel events. Raw measured bursts are committed as `perf-before.log` and `perf-after.log`.

| Measurement | Released base | Transcript changes |
| --- | ---: | ---: |
| 480-step scroll traversal | 4.38s | 4.38s |
| Steady streaming workspace render p50 / p95 | 0.37 / 0.55ms | 0.44 / 0.62ms |
| Steady streaming thread render p50 / p95 | 0.01 / 0.01ms | 0.01 / 0.02ms |
| Steady streaming thread frame interval p50 / p95 | 16.71 / 16.95ms | 16.68 / 16.99ms |
| Steady streaming thread max interval | 17.26ms | 17.15ms |

The 0.07ms workspace construction increase does not materially change cadence. Both runs include isolated longer gaps around screenshot/scroll transitions; this is one before/after comparison, not a statistical claim of faster rendering. Virtualization, cached parsed messages, the bounded highlight cache, and the vsync reveal are retained.

Baseline artifacts: `/home/christopher/.cache/pantheon-polish/lanes/transcript/acceptance.Ozd474Xn`.
After artifacts: `/home/christopher/.cache/pantheon-polish/lanes/transcript/acceptance.XPciV3OF`.

## Integration notes

- The supplied `recon.out.md` did not exist. The available `recon.md` was only the recon task, so contracts and Electron behavior were checked directly in source.
- Reuse or consolidate `transcript_selection::tooltip` with the shell lane's shared tooltip during integration.
- Activity owns replacement of the notice stub. The renderer hook and machine-kind test should stay.
- Shell-owned appearance defaults/settings were not changed. Archie Glass was exercised through the real theme control using a synthetic palette written only inside the disposable acceptance home; no real wallpaper or user data was inspected.
- No Electron files, real backend state, installed client, or remote branch were changed. Nothing was pushed.
