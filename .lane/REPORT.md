# Editor lane — round 3

Implementation: `29ef444fbf` (`feat(editor): add stable scrolling and markdown live preview editing`), refined by `d20912e9ff` (`fix(editor): refine preview geometry and verify fresh idle frames`). Both commits cover all three items.
No Electron files were changed. Mercury's Iced editor integration was inspected; no Mercury code was copied. No new icons were added. The one shared runtime edit is font registration in `src/main.rs`.

## 1. Height / wiggle — partial

**Commits:** `29ef444fbf`, `d20912e9ff`.

Height measurement now reads a fixed sample and cannot retarget an animation during speculative Taffy measurements. The resolved prepaint width owns the target; next-frame notifications advance the existing 160 ms ease-out animation. Manual scrolling and caret reveal have separate authority. The standard reduced-motion environment overrides are honored.

Tests: `growth_shrink_and_rapid_retarget_are_continuous`, `wheel_offset_survives_idle_frames_for_short_and_long_drafts`, `caret_reveal_clamps_after_reveal_even_during_height_animation`. The rendered journey verifies nine distinct observations (an initial settled observation plus eight freshly painted frames) for 1, 12, 40, and 400 lines. It also verifies zero restyled rows on idle frames. These checks pass wide and at an actual 301 px editor width in three side-by-side tiles, in glass and dark. See `editor-long-scrolled-{glass,dark}.png`, `editor-narrow-{glass,dark}.png`, and `editor-measurements.json` in the final artifact directory.

**Remaining uncertainty:** the original editor also stayed stable in the freshly painted benign 1/12/40/400-line tests. Christopher's visible oscillation was not reproduced, and there is no height regression test that demonstrably fails on the base. The speculative-measurement feedback hazard is removed and the new stability contract passes, but the original wiggle symptom remains unproven rather than being claimed fixed.

## 2. Wheel / navigation — done

**Commits:** `29ef444fbf`, `d20912e9ff`.

Pixel and line wheel deltas scroll the editor, clamp at its bounds, and stop propagation while it has overflow. Idle paints retain the manual offset; edits and keyboard navigation reveal the caret. PageUp/PageDown, Ctrl+Home/End, selection extensions, word motions, and word deletion are bound. Pointer drag selection runs outside the input bounds and advances scrolling on subsequent frames.

The wheel regression fails against the original `84162bd6fba9` editor (`BASE REGRESSION: wheel did not scroll editor`) and passes with this implementation. Original-base artifacts: `/home/christopher/.cache/pantheon-r3/lanes/editor/acceptance.M67lMrhy`. Its `editor-baseline.json` records an initial idle observation plus eight fresh frames for each line count; its wheel assertion then fails as expected. Current wheel, PageDown, and Ctrl+Home/End entry-point checks pass in `editor_journey`, with `editor-long-scrolled-{glass,dark}.png` and `editor-narrow-{glass,dark}.png` reviewed.

## 3. Markdown editing — partial parity

**Commits:** `29ef444fbf`, `d20912e9ff`.

Implemented:

- Styled bold, italic, strike, code, links, and highlights. Syntax is dimmed while its span owns the caret/selection and hidden otherwise. Display projections retain UTF-8 source mappings for hit testing, selection, IME ranges, and clipboard operations.
- Sized headings, quote rules, bullets, numbered items, native-painted clickable task checkboxes, horizontal rules, fenced code with the existing offline highlighter, and monospace-aligned tables. Virtual padding keeps caret positions at their corresponding source characters.
- List/quote/task continuation and empty-item exit; following numbered peers renumber in the same transaction. Tab/Shift+Tab indent/outdent list selections and code. Existing closing fences are not duplicated.
- Selection wrapping, bracket/backtick pairing and type-over, Ctrl+B/I/K/E/backtick, formatting toggles, and URL-over-selection links with the caret after the pasted link.
- Bounded undo/redo with typing bursts and atomic smart edits; double/triple click selection; grapheme-safe byte offsets, emoji/combining-character coverage, and the existing platform composition contract.
- Raw source is submitted unchanged by the presentation. The fixture sends the complete markdown specimen and checks the received user message byte-for-byte.

Font QA found that the variable source face and an unresolved generic monospace request did not make formatting distinct on Linux. Static regular/bold/italic `Pantheon Editor` faces are derived from the existing Mona Sans font, renamed under its OFL, and bundled alongside the existing JetBrains Mono face. Complete licenses and an explicit regeneration script are included. Fenced syntax colors follow the appearance palette; list/task glyphs follow their indentation.

Performance: a dense 20,000-character paragraph edited at its tail took **1.767 ms** to parse/project/layout in the rendered release run, reshaping one row. Unchanged wrapped prefixes are reused; idle frames reshape zero rows. The driver observed the edit after 50.86 ms with a 50 ms polling interval; that figure is not a precise input-to-pixel latency measurement. A fresh layout is checked against the incremental layout's height.

Known parity limits / uncertainty:

- Parsing covers the requested constructs but is a line-oriented Live Preview subset, not the full Obsidian/CommonMark grammar. Inline constructs crossing source newlines and complex nested block combinations need more work.
- Caret motion uses logical grapheme order. Full Unicode bidirectional visual arrow behavior is not implemented.
- The platform IME contract is preserved and UTF-16/UTF-8/grapheme boundaries are tested, but a physical IME and touchpad were not exercised in Gamescope. Drag autoscroll is implemented; physical-device behavior remains to be checked.
- Tail edits reuse settled wrapped rows. An edit near the beginning of one very long paragraph can still reflow its remaining suffix; the 1.767 ms result specifically measures tail typing.
- Table padding estimates wide-character columns; complex emoji sequences in tables need further visual QA.

## Verification

- Lib: 129 passed (`--no-default-features --lib`).
- Bin: 41 passed, including 20 editor tests.
- Release build and `--features full-shell` check passed; four pre-existing warnings remain in untouched `pages.rs`, `theme.rs`, and `workspace.rs`. No new warnings in touched code.
- `python scripts/check`: all 26 checks passed.
- `scripts/run_tests.sh apps/desktop-gpui/scripts/test_*.py`: 35 passed, 1 skipped, 0 failed, using the supplied Python environment.
- `cargo fmt` was run. Unrelated pre-existing formatting changes were restored; all touched Rust modules pass rustfmt.
- **Full rendered acceptance passed:** `bash $LANE_DIR/acc`, final directory `/home/christopher/.cache/pantheon-r3/lanes/editor/acceptance.SqtOxNsy`. The normal journey completed its real quota refresh and wrote `shell-quota-refreshed.png`.
- All requested editor glass/dark captures, plus both task-toggle captures, were opened and reviewed. The narrow captures contain three real columns with 301 px editor bounds, not the shell's automatic fallback grid.
- The release executable predates this full run, and no source changed during it. Its build passed after the final code changes.

Required screenshot names are emitted as `editor-live-preview.png`, `editor-caret-in-span.png`, `editor-long-scrolled.png`, and `editor-narrow.png`, plus `-glass` / `-dark` variants. Task toggles have extra `editor-task-checked-{glass,dark}.png` captures. The normal journey still ends with `shell-quota-refreshed.png`.

Markdown verification is covered by the `editor::markdown::*`, `editor::smart::*`, `editor::history::*`, `editor::layout::wrap::*`, and Unicode editor tests. The rendered journey also checks formatting undo/redo, task continuation/exit, existing-fence behavior, clickable task state, URL-paste caret placement, incremental/fresh height equality, and exact raw submission. See `editor-live-preview-{glass,dark}.png`, `editor-caret-in-span-{glass,dark}.png`, and `editor-task-checked-{glass,dark}.png`.
