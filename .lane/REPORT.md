# Talk like me

## Shipped

- Electron Settings → Chat → Behavior and GPUI Settings → Appearance expose the profile's default-on toggle and learned rules. The shared setting is `agent.talk_like_me`.
- Direct desktop sends with verified typing provenance contribute only after the owning gateway admits them. Collection skips pasted or restored drafts, attachments, rewrites, voice turns, generated inputs, and messages without provenance. Extraction removes quoted and code material before calculating features.
- Hermes keeps at most 80 recent aggregate samples under `$HERMES_HOME/writing-style/profile.json`. The file contains schema version, counts, confidence, rules, and the rendered block. It contains no raw message copies. The curator's idle poll reviews eligible samples, and `auxiliary.writing_style` chooses distinctive rules from the measured evidence. The deterministic rules still render if inference fails.
- A new conversation pins the rendered block in the stable system-prompt section, up to 1,500 UTF-8 bytes. Resumes and compression preserve those bytes. The block guides prose while preserving facts, code, commands, and quotations. With the feature off, collection stops and new conversations start without the block.
- `hermes talk-like-me [view|reset]` and `/talk-like-me [view|reset]` use the same profile operations. Reset clears samples and learned rules. An existing conversation retains its pinned prompt.

## Verification

All model and message inputs were synthetic. The Python tests ran through the repository runner inside a private process namespace, with the test home and temporary mounts under `~/.cache/noah-lanes/work-voice`.

```bash
export HERMES_PYTHON=$HOME/.cache/noah-lanes/venv-ci/bin/python
scripts/run_tests.sh -j 10 \
  tests/agent/test_writing_style.py \
  tests/gateway/test_session_writing_style.py \
  tests/tui_gateway/test_writing_style_settings.py \
  tests/agent/test_prompt_caching.py \
  tests/gateway/test_session_tui_config.py \
  tests/tui_gateway/test_config_daybreak.py \
  tests/hermes_cli/test_plugin_idle_tasks.py \
  tests/tui_gateway/contracts/test_generated.py \
  tests/gateway/test_housekeeping_profile_scope.py \
  tests/gateway/test_session_commands.py \
  tests/hermes_cli/test_desktop_slash_registry.py
```

The runner reported 104 passed and 0 failed across 11 files. The gateway regression exercises a real canonical socket and a loopback inference fixture. It verifies typed-only admission, deduplication, settings, the cached prompt, and view/reset during a running turn. The standalone settings regression fails on the archived branch point `9ca9493deb` with RPC 4002, `unknown config key: agent.talk_like_me`.

- `cargo test --locked --manifest-path apps/desktop-gpui/Cargo.toml --no-default-features --lib` returned 22 passed, 0 failed. The synthetic gateway fixture checks the native toggle and preview round-trip.
- `cargo check --locked --manifest-path apps/desktop-gpui/Cargo.toml` built the desktop target successfully.
- `$HERMES_PYTHON -m hermes_cli.main talk-like-me view` and `reset` returned the expected status and reset confirmation in a private home.
- `$HERMES_PYTHON scripts/check` and `$HERMES_PYTHON scripts/check --commit 9ca9493deb` failed the same pre-existing checks: footguns, no-tmp, detached-spawns, install-root, config-readers, desktop-design-tokens, ruff, and health. Comparing file diagnostics with line numbers normalized produced zero new findings.
- `git diff --check` passed.

## Remaining verification and scope

- `npm --prefix apps/desktop test -- --project ui src/app/settings/writing-style-settings.test.tsx src/app/chat/composer/hooks/use-typed-draft.test.ts` exited 127 with `vitest: command not found`. The Electron checkout had no installed dependencies. Node 26 ran four standalone assertions against the real provenance tracker. The Electron renderer settings test remains unverified.
- Learning starts with new canonical desktop sends that can establish provenance. Existing transcripts, terminal input without provenance, older runtimes, and mixed pasted/typed drafts supply no samples.
- The first isolated Python invocation failed at `/dev/null: Permission denied` during interpreter detection. The rerun supplied a private device mount and used the requested virtual environment.
