set default-list
set shell := ["bash", "-euo", "pipefail", "-c"]

# Provision the PM tools, Python runtime and test environment
[group('setup')]
[unix]
setup:
    bash setup-hermes.sh --runtime-only --test-environment

# Provision the PM tools, Python runtime and test environment
[group('setup')]
[windows]
setup:
    powershell.exe -NoProfile -ExecutionPolicy Bypass -File setup-hermes.ps1 -RuntimeOnly

# Install the JS workspaces from pnpm-lock.yaml
[group('setup')]
js-install:
    pnpm install --frozen-lockfile

# Install only tests-js and its runtime dependencies, without lifecycle scripts
[group('setup')]
js-install-tests:
    pnpm install --frozen-lockfile --filter "{./tests-js}..." --prod --ignore-scripts

# Install the WhatsApp bridge's own npm lockfile, without native builds
[group('setup')]
js-install-whatsapp-bridge:
    npm ci --ignore-scripts --no-audit --no-fund --prefix scripts/whatsapp-bridge

# Run every blocking lint check CI runs (`just check --only health`)
[group('check')]
[positional-arguments]
check *args:
    scripts/hermes-python scripts/check "$@"

# Apply ruff and JS workspace autofixes to the tree
[group('check')]
fix:
    scripts/hermes-python -m scripts.code_health.ruff_runner check --config ruff.toml --fix .
    pnpm -r fix

# Run every JS workspace check
[group('check')]
check-js:
    pnpm -r check

# Fail when the committed icons differ from the generator's output (scripts/ci/check_icons.sh)
[group('check')]
check-icons:
    scripts/ci/check_icons.sh

# Validate every plugin-catalog entry's structure (no clone, no install)
[group('check')]
check-plugin-catalog:
    scripts/hermes-python scripts/validate_plugin_catalog.py plugin-catalog/

# Run the named test files or directories (pytest flags pass through)
[group('test')]
[positional-arguments]
test +args:
    scripts/run_tests.sh --require-paths "$@"

# Run the full Python test suite (about 34k tests)
[group('test')]
test-all:
    scripts/run_tests.sh

# Run every JS workspace's tests (builds @hermes/ink first, as the TUI's check does)
[group('test')]
test-js:
    pnpm --dir ui-tui run build:ink
    pnpm -r test

# Run the WhatsApp bridge's node tests (after `just js-install-whatsapp-bridge`)
[group('test')]
test-whatsapp-bridge:
    node --test scripts/whatsapp-bridge/*.test.mjs

# Start the TUI in watch mode
[group('dev')]
tui:
    pnpm --dir ui-tui run dev

# Run a command against a throwaway HERMES_HOME (scripts/dev-sandbox.sh)
[group('dev')]
[positional-arguments]
sandbox *args:
    scripts/dev-sandbox.sh "$@"

# Regenerate logos and icons from assets/
[group('dev')]
icons:
    node scripts/generate-icons.mjs

# Lint docs for ASCII box diagrams (pm installs the pinned ascii-guard on first run)
[group('docs')]
docs-lint-diagrams:
    scripts/hermes-python -m scripts.ci.python_packages ascii-guard==2.3.0 ruamel.yaml==0.18.17 -- -m ascii_guard.cli lint --exclude-code-blocks website/docs

# Stage pinned bionic pm packages and their runtime libraries into a Termux payload
[group('dev')]
[positional-arguments]
termux-payload payload +packages:
    scripts/termux/stage_payload.sh "$@"

# Refresh uv.lock after a pyproject.toml change, then re-sync the environment
[group('deps')]
lock:
    scripts/relock.sh

# Pre-commit: the pinned ruff with ruff.toml on the given files
[group('hooks')]
[positional-arguments]
ruff +files:
    scripts/hermes-python -m scripts.code_health.ruff_runner check --config ruff.toml "$@"

# Pre-commit: oxlint on the given files, from the calling workspace. A commit whose staged files
# are all ignored by the workspace's oxlint config (generated contracts) has nothing to lint.
[group('hooks')]
[no-cd]
[positional-arguments]
oxlint +files:
    pnpm exec oxlint --no-error-on-unmatched-pattern "$@"

# Pre-push: fast changed-files lint, typecheck (ruff, oxlint, tsrs) and diff guards
[group('hooks')]
[positional-arguments]
pre-push *args:
    scripts/hermes-python scripts/pre_push.py "$@"

# Rewrite imports and string targets for a move commit (libcst comes from a side environment)
[group('move')]
[positional-arguments]
move-rewrite *args:
    scripts/hermes-python -m scripts.ci.python_packages libcst==1.9.0 -- scripts/move/rewrite_imports.py "$@"

# Regenerate files built from docstrings a move rewrote (run after move-docs; the parity table only checks)
[group('move')]
move-generate:
    scripts/gen_gateway_contracts.py
    scripts/gen_serve_handler_ledger.py
    scripts/gen_plugin_api_docs.py
    scripts/hermes-python website/scripts/generate-skill-docs.py
    scripts/gen_gateway_command_parity.py --check

# Build commit A (git mv + MOVES) and commit B (generated) of one chunk: NN-name ROOT... [--log-dir D] [--only-a] [--from-a]
[group('move')]
[positional-arguments]
move-chunk *args:
    python3 scripts/move/build_chunk.py "$@"

# Rewrite moved paths and module names in docs and comments (--from-commit A; --help lists the rest)
[group('move')]
[positional-arguments]
move-docs *args:
    scripts/hermes-python scripts/move/rewrite_docs.py "$@"

# Carry the current branch across the module moves on origin/main (--continue, --abort, --onto REF, --push)
[group('move')]
[positional-arguments]
migrate-branch *args:
    if python="$(git rev-parse --git-path migrate-branch/python)" && [ -f "$python" ]; then \
        PYTHONPATH="$PWD" "$(cat "$python")" scripts/move/migrate_branch.py "$@"; \
    else scripts/hermes-python -m scripts.ci.python_packages libcst==1.9.0 -- scripts/move/migrate_branch.py "$@"; fi
