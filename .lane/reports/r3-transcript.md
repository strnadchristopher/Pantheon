# Transcript lane — GPUI round 3

Base: `84162bd6fba9`. Implementation: `7c1bb7f426` (fading, tool inspection, reasoning, markdown) and `aedb524d50` (hydration, measured thinking retention, wrapped layout, rendered regression checks).

## Items

1. **Top fade — done.** Commit: `7c1bb7f426`; layout regression follow-up: `aedb524d50`. Removed the painted colour band. Shaped text, code decorations, selection backgrounds, and user bubble/code surfaces dissolve using clipped alpha in the top 40px, without reshaping or moving hitboxes. Images use the permitted row-opacity fallback. At the top of history alpha is disabled. Existing stream selection and detached-scroll settlement checks are retained. Tests: `only_content_inside_the_top_forty_pixels_fades`, existing transcript selection/stream-anchor acceptance. Screenshots: `transcript-top-fade-{glass,dark}.png` and `transcript-top-fade-{glass,dark}-at-top.png`.

2. **Expanded tools — done.** Commits: `7c1bb7f426`, `aedb524d50`. Bounded, bordered surfaces; aligned typed JSON fields; nested object/array disclosures; decoded multiline strings; shell commands, file content and diffs rendered as code; command/path/query summaries with exit codes or hit counts. Raw shows formatted JSON. Copy retains the full arguments/result and acknowledges the action. Show all increases the preview and height budgets; Copy remains complete even beyond the display budget. Tool output has its own scroll area and consumes wheel events at both limits. Expand/collapse uses 180ms ease-out and preserves the logical reading anchor. Failed calls expose the error while closed; cancelled/interrupted calls are labelled; progress/output frames update the running call. Tests: JSON/summary/bounds/live-output unit tests and actual wheel-at-both-limits/Copy acceptance. Screenshots: `transcript-tool-{terminal,file,search,generic,failed,running}.png`, `transcript-tool-raw.png`, `transcript-tool-scrolled.png`, `transcript-tool-generic-glass.png`.

3. **Thinking — done, with timing limitation below.** Commits: `7c1bb7f426`, `aedb524d50`. Visible provider reasoning is represented in transcript order and rendered as muted markdown behind a disclosure. Live rows show elapsed time. Measured thought time is retained across the completion snapshot by canonical final-row identity (`measured_thinking_survives_final_row_hydration_without_inventing_history_times`). Completed rows show measured elapsed time when available, with a truthful “Thought process” fallback for histories lacking timing. Wire hydration supports `reasoning`, `reasoning_content`, readable `reasoning_details`, and multipart thinking/reasoning. Signed/encrypted replay data and public-answer text inside provider carriers are excluded. The canonical gateway's `thinking.delta` is spinner/provider-wait text, so it is not mislabelled as reasoning; `reasoning.delta` and `reasoning.available` supply actual reasoning. Frames arriving before admission are replayed behind their owning user row, interleaved with deferred tool frames. Tests: reasoning state/order, hidden-carrier visibility, multipart separation, fixture live-to-history recovery, and live admission-order acceptance. Screenshots: `transcript-thinking-{live,collapsed,expanded}.png`.

4. **Transcript parity — partial.** Commits: `7c1bb7f426`, `aedb524d50`. Compared Electron's `thread/assistant-message.tsx`, `thread/message-parts.tsx`, `tool/fallback.tsx`, `tool/fallback-model/format.ts`, `markdown-text.tsx`, `lib/chat-messages/{parts,hydration}.ts`, and stream gateway handlers. Fixed hidden reasoning being swallowed into tool groups, preserved authored soft line breaks, corrected wrapped-list flex measurement, added markdown image/loading/fallback/Artifacts rendering, and added offline diff colours. Retained code highlighting/copy, text/link selection, edit/retry/fork actions, table/nested/task-list parsing, stream reveal, follow, and reading-offset settlement. Tests cover nested tasks, soft breaks, image parsing, diff colours, and the existing action/selection/stream journeys. Three-column specimen: `transcript-narrow.png`.

## Verification

- Library tests: 144 passed.
- Binary tests: 23 passed.
- Python script tests: 37 passed, 1 skipped, across 12 files, through `scripts/run_tests.sh` using the supplied interpreter.
- Release build and `--features full-shell` check: passed. Four pre-existing binary dead-code warnings remain; no new warnings were introduced.
- `python scripts/check --staged`: all 26 checks passed; no blocking or advisory health findings.
- `cargo fmt` run. Unrelated pre-existing formatting changes outside lane ownership were restored, including the existing compact tests above `Message` in `wire.rs`; no unrelated reformatting is included.
- Negative controls on an archived copy of the exact base: hidden-reasoning visibility and authored soft-break regressions fail there and pass here. Structured-result hydration also fails on the exact base and passes here. The new rendered geometry contract fails against the pre-fix screenshot data in `acceptance.4Ttp1zwR`.
- Rendered acceptance: `bash $LANE_DIR/acc` passed on the normal release binary. The journey ends with `shell-quota-refreshed.png`. All requested transcript screenshot names are present. PNGs were opened and visually reviewed; the earlier overlap was corrected before this final pass.

## Remaining gaps / uncertainty

- Full Electron parity is not claimed. KaTeX/math typesetting, zoomable media/video, authenticated gateway-media resolution, resizable/horizontally scrolling wide tables, ANSI terminal colours, very-large-message folding, and Electron's structured error recovery cards remain open. Markdown HTTPS images were parser-tested; there is no dedicated rendered image specimen in this lane's journey.
- Reasoning text survives durable hydration. Exact historical “thought for” duration depends on a gateway-supplied duration; it cannot be reconstructed reliably after process restart when absent. Interleaved order is preserved from available rows/events; timing is not invented.
- Expanded JSON is deliberately bounded (256 initial nodes / 2048 in Show all, nesting depth 16, string previews 16K / 512K characters). Raw follows the display budget; Copy retains the complete payload. This avoids unbounded layout work.
- This base exposes no GPUI reduced-motion setting or platform API. New tool expansion/pulse animation honours `PANTHEON_REDUCED_MOTION=1` or `HERMES_GPUI_REDUCED_MOTION=1`; an eventual shell preference can route into that seam.
- Windows cross-build was not run. New shared code adds no platform-specific dependencies or new crates.
- No Mercury source was copied; no new SVG icons were required. Existing glyphs and the message clock line were left for the shell lane. Electron files are untouched.


## Rendered artifacts

Final directory: `/home/christopher/.cache/pantheon-r3/lanes/transcript/acceptance.wSDQ0JN2`.

- Both fade themes were checked mid-history and at the absolute top. No painted colour band remains; the final geometry assertion passes after stream settlement and in both fade specimens.
- Terminal, file, search, generic, failed and running bodies were inspected. Extra specimens show the actual coloured file diff (`transcript-tool-file-diff.png`) and expanded reasoning on glass (`transcript-thinking-expanded-glass.png`).
- Real wheel events stay in the tool body at the bottom and top limits; Copy was pasted into the real composer and checked for the last output line and complete arguments envelope.
- The narrow specimen asserts three headers on the same row with the sidebar closed and shows an expanded file tool in one narrow column. Its controls and code remain bounded and legible.
- Verification logs, including the three exact-base negative controls and the pre-fix geometry failure, are copied into `verification/` in this directory.
