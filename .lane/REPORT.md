# Composer lane report

Base: `7d3bf598d3`. The supplied recon path was absent; read `/home/christopher/.cache/pantheon-polish/logs/recon.out.md`, the complete original request, and the Gimme reference. No Electron files changed; no agents spawned; no pushes or history rewrites.

## Items

| Item | Status | Implementation commit | Verification | Limits / uncertainty |
|---|---|---|---|---|
| 1. Transparent composer, hairline and aligned text | done | `55b48b25da`, `6ef6bc671e` | `composer-empty.png`, `composer-dark.png`, `composer-archie-glass.png`; inspected rendered PNGs | Glass uses a synthetic Walglass palette in the isolated display; actual wallpaper blur is compositor dependent. |
| 2. Content-only growth; no focus expansion | done | `55b48b25da` | Acceptance asserts focus keeps one line, one-line content stays one line, four lines grow, deletion shrinks; `composer-multiline.png` | Existing viewport height cap retained, with internal scrolling. |
| 3. Animate growth and shrink | done | `55b48b25da`, `6ef6bc671e` | `editor::height_tests::growth_shrink_and_rapid_retarget_are_continuous`; `composer-mid-animation.png` | 160 ms cubic ease-out. Frame requests run in prepaint, not the measured-layout callback. The explicit fixture can hold the 80 ms frame for screenshot capture; production has no hold. No reduced-motion preference exists in this baseline. |
| 4. Plus, images/files, chips, waiting/error/retry, drop | done | `6ef6bc671e`, `d132479ef9` | `composer-attachments-uploading.png`, `composer-attachments-error.png`, `composer-attachments.png`; acceptance requires both `image.attach_bytes` and `file.attach`, then retries the injected upload failure | OS picker returns are injected only for fixture mode; the production code uses `cx.prompt_for_paths` with multiple files. Native picker UI and an actual OS file drag were not automated under the headless portal. Thread/composer `ExternalPaths` handlers compile. Eight attachments, 5 MB per selected file. |
| 5. Dictation | done | `6ef6bc671e` | `dictation::tests::stereo_is_downmixed_and_encoded_as_pcm16_wav`; `dictation::tests::invalid_audio_is_rejected_and_nonfinite_samples_are_silent`; `composer-mic-recording.png`, `composer-dictated.png` | CPAL captures locally on its own thread, meters live input, limits capture to two minutes, and sends WAV to `/api/audio/transcribe` through the existing profile-scoped local/remote transports. Screenshot/audio test uses explicit synthetic capture and synthetic transcription. Real hardware, permission prompts, and a live STT provider remain unverified; no real microphone was recorded by acceptance. |
| 6. Existing-session model picker and truthful/persistent pill | done | `bf55100261`, `6ef6bc671e`, `d132479ef9` | `composer-model-open.png`, `composer-model-chosen.png`, `composer-model-reopened.png`; revision/generation-fenced `session.mutate`; existing scoped draft-store round-trip test includes closed-session choices | Default label Auto; explicit picks are retained per stored session in profile-scoped workspace state. Refusals preserve the prior choice. Running turns disable the pill with an explanatory tooltip. |
| 7. Effort slider | done | `f5fb8b7a2e`, `d132479ef9` | `composer-effort-slider.png`; acceptance uses Right arrow and checks mutation; full-shell compile | Declared `capabilities[model].reasoning_efforts` take precedence; non-reasoning models hide the slider. Unknown older catalogs use Low/Medium/High/Max. The slider moves into the model popover below a measured composer width of 540 px, keeping Stop and Steer together in narrow tiles. |
| 8. Steer / queue while busy; separate Stop; recovery | done | `6ef6bc671e`, `d132479ef9` | `composer-steered.png`, `composer-queued.png`, `composer-steer-recovered.png`; acceptance asserts `session.steer` and `prompt.submit {queued:true}`; `workspace::busy_input::tests::refresh_keeps_steers_in_order_and_deduplicates_admitted_queue_messages` | Sends are optimistic with Sending/Steered/Queued labels. Rejections restore text, preserving newer typing. Lost transport retains uncertain input through the existing recovery state. Busy attachments remain staged for the next idle send. |
| 9. No backend session for unsent tiles | done | `51b83f8ffc` | Acceptance counts fixture RPCs before/after Ctrl+Alt+Enter and asserts zero additional `session.create`; guard also covers direct callers unless an outbox contains a real prompt | Backend lane owns deferred server persistence; this lane independently removes the eager GUI request. |
| 10. Keyboard | done | `55b48b25da`, `6ef6bc671e`, `d132479ef9` | Acceptance exercises Enter, busy Enter, Alt+Enter, Shift+Enter, Escape blur, Up recall, and effort Right arrow | Up recalls the last submitted user message for the tile, including a freshly reopened history. IME composition still blocks submission. |

## Verification

- `cargo test --locked --manifest-path apps/desktop-gpui/Cargo.toml --no-default-features --lib`: **111 passed**.
- `cargo test --locked --manifest-path apps/desktop-gpui/Cargo.toml --bin hermes-desktop-gpui`: **8 passed**.
- `cargo build --locked --release --manifest-path apps/desktop-gpui/Cargo.toml`: passed.
- `cargo check --locked --manifest-path apps/desktop-gpui/Cargo.toml --features full-shell`: passed.
- `scripts/run_tests.sh apps/desktop-gpui/scripts/test_fixture_native.py apps/desktop-gpui/scripts/test_draft_scene.py apps/desktop-gpui/scripts/test_intro_layout.py`: **16 passed**.
- `python scripts/check`: **26 checks passed**. Fixture helpers keep dispatcher complexity at/below main; no type suppression or ratchet exemption added.
- No new compiler warnings: the release and full-shell builds retain the same five baseline warnings.
- `cargo fmt --check` is **not globally clean** on this baseline (also reproduced in a clean worktree of `7d3bf598d3`). Unrelated formatting debt exists in `frontend_switch.rs`, `ui.rs`, `native_plugins_tests.rs`, and sibling files. New owned modules were rustfmt-formatted; changed shared-file regions were formatted locally to respect the brief's prohibition on unrelated reformatting. `git diff --check` passes.

## Regression evidence against the exact base

Built `7d3bf598d3` from a detached temporary worktree and ran the actual binary in the same isolated Gamescope fixture. All five desired contracts failed there:

- an unsent new tile acquired a backend session;
- focusing the composer changed its height;
- clicking the bound-session model pill did not open the popover;
- one typed line occupied more than one editor line;
- Enter during a held turn left the correction in the draft instead of steering.

Evidence: `/home/christopher/.cache/pantheon-polish/lanes/composer/acceptance.HicWMtc0/base-regressions.json` and `base-composer.png`. The current acceptance asserts the corrected contracts.

## Rendered artifacts

Final passing, visually inspected capture run: `/home/christopher/.cache/pantheon-polish/lanes/composer/acceptance.yQUVwMT1`.

The deterministic midpoint PNG was captured at the held 80 ms animation sample, and the unheld completion is shown in `composer-multiline.png`. The journey still ends with `shell-quota-refreshed.png`. Acceptance supports the visible MVP sidebar controls as well as the full-shell rail, fixing the original script's assumption that hidden rail buttons existed.

## Merge notes

- Final implementation/acceptance follow-up: `d132479ef9`.
- Keep the narrow `ui.rs` hooks: thread drop handler, Queue action/keybinding, optimistic input labels, and fixture-only state observations.
- `wire::Submit` gained optional `queued`; constructors in plugin install, outbox, gateway tests and remote tests explicitly use `None`.
- `State::model_choices` is serde-defaulted and lives in the existing connection/profile-scoped workspace store; `UiSettings` was not edited.
- `workspace_attachments.rs`, `workspace_busy_input.rs`, `workspace_dictation.rs`, and library `dictation.rs` contain the feature code. `probe.rs` adds only the explicit fixture midpoint-capture marker. Composer tooltips use a small view in `composer_ui.rs`; it can be consolidated with the shell lane's shared tooltip after merge.
- The fixture additions are separate `composer_*` helpers. Local and remote HTTP allowlists add only `/api/audio/transcribe`.
