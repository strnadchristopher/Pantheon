# Hermes GenUI 0.4.0 integration receipt

Prepared for Noah on the uncommitted fork worktree based on `archie-desktop` at `e1db5c312d2541c8634f3b4d231553a6a787517c`. Noah owns review and release. The release workflow retains its existing triggers and publishing steps.

Sagar Mainkar created Hermes GenUI. Of the 116 imported upstream files, 108 match the reviewed Git objects byte for byte, including LICENSE, README and credits. Eight files have fork adaptations. The generated Desktop renderer carries the routing and lifecycle changes. The drawn-board fallback, surface hints and photo searches use profile-owned backend cache keys. The catalog text formatter uses Python 3.11-compatible quoting; the clean, disabled and collision backend checks passed with 3.11.15 (Archie’s interpreter version). The manifest accepts the fork's reported 0.20.3 version, the board store confines lookup to the request's profile, and the HTTP reader's documentation describes that scope. [Upstream revision 4d20b252a47b61df1e43465ce8b0bba4ce5410af](https://github.com/sagarmainkar/hermes-genui/tree/4d20b252a47b61df1e43465ce8b0bba4ce5410af) · [Fork contributor list](../../contributors/README.md)

## Runtime and install paths

| Component | How it gets GenUI |
| --- | --- |
| Fork Python backend | Existing plugin discovery loads the reviewed package from the backend checkout's `plugins/hermes-genui/`. Nix uses its existing bundled plugin store. Profile disable and plugin shadowing apply before registration. |
| Fork Desktop renderer | Vite's existing bundled-plugin glob loads the entry under `src/plugins/hermes-genui/`, which binds the transcript owner and loads the adapted module. The renderer remembers its own disable decision. |
| Fork tar.gz and zip | Electron Builder places the distribution in `resources/plugins/hermes-genui/` and fork release builds include the matching bootstrap scripts in `resources/fork-bootstrap/scripts/`. On fresh local bootstrap, the repository stage uses the fork origin by default and the install stamp selects the commit. |
| Separately managed backend | The actual server must supply the tool and its REST route. A separately managed fork checkout includes both. Other backends require an explicit operator installation at the backend. Connecting Desktop performs no remote installation. [Operator instructions](README.md#hermes-genui) |

## Earlier integration checks on this worktree

- The isolated Python gate passed for a clean home, an explicit backend disable and an untrusted same-name user plugin. A real `tool_call` dispatched `show_blocks` under default Tool Search and the mounted plugin API returned the drawn board. A different profile's board returned HTTP 404. The clean-home check found no assistant state or cron jobs.
- The renderer integration test loaded the reviewed bundle through normal discovery, rendered a transcript directive with a fixture HTTP response, and removed it on disable. The earlier production Vite build predates the isolation adaptation.
- All 14 bootstrap tests passed, including an offline clone through the real POSIX repository installer stage. Git rewrote the fork URL to a temporary local remote for the test. A newer branch tip ensured the installer had to check out the requested commit.
- Desktop typecheck and the plugin boundary check passed. Regenerated the nine prompt-surface snapshots to capture GenUI's default instructions and Tool Search descriptions. Core-owner review of the snapshot changes remains required.
- The full Linux pack reached Electron main bundling, where the sandbox denied a Node child process with `EPERM`. Approval review rejected the request to run the pack outside the sandbox. The standard Python test runner also needs writable `/var/tmp`; approval for that run failed. The standalone backend gate ran with the Hermes test interpreter. No runnable package was produced here.

## GenUI isolation on the combined candidate

The public `ctx.rest` method selects the active backend at call time. The bundled entry reads the owner that Desktop supplies to the transcript surface and binds requests to its connection and profile. A route change remounts the board. Named routes can finish a queued save at their original destination, and reopening waits for that save. For a legacy primary with no connection ID, replacing the primary retires pending work and prevents reuse of its in-flight GET. Electron checks the captured backend URL immediately before each legacy send, including a redial. Replacing that primary can discard an unsent edit.

The same scope covers the pointer roster, linked boards, version migrations, tracker preferences, dashboard checklist slots and page discovery. The backend store resolves state, archived versions and Markdown exports under the request home. The drawn-board fallback and surface hint also include that home in their session keys, as do the photo result and provider cooldown caches. The live-feed cache holds public market/weather values and host system metrics. Dashboard task and assistant rows are read from the request home.

The eight focused renderer tests passed with one Vitest worker. They cover default registration and disable, three simultaneous copies of the same board and form slot, profile-only and connection-only switch-back with a held GET and PUT, replacement of an untagged primary, stale page discovery, recovery of a failed edit on its owning board and an interrupted archived-version migration. The fixtures use the real plugin transport and a synthetic Desktop IPC bridge. The switch-back navigation fixture caught the shared GET cache reusing a previous visit's pending response.

```sh
cd apps/desktop
node_modules/.bin/vitest run --project ui --maxWorkers=1 --no-file-parallelism src/test/genui.test.tsx
```

Renderer and Electron TypeScript checks passed with emission disabled. The plugin boundary check passed. The isolated Python gate passed for clean, disabled, collision and duplicate-board homes. The duplicate fixture uses the same session and board address in two homes and checks distinct revisions, edits, fallback marks, rendering surfaces and synthetic photo results.

Archive verification checks the adapted renderer SHA-256 and compares the archived bytes with the reviewed checkout. Synthetic tar.gz and zip fixtures passed with the reviewed renderer and both rejected a replacement module. The upstream and fork digests are recorded together. [GenUI fork provenance](../../plugins/hermes-genui/FORK.md)

## Commit-hook verification

The host integration test lives at `apps/desktop/src/test/genui.test.tsx` and remains in the fork test list. The plugin directory retains its SDK import fence. The vendor-local Ruff configuration inherits the repository rules and records upstream conventions for exception annotations, export ordering, regex flag names and prefix slicing. Git preserves the upstream trailing blank line in `hooks/text_fallback.py`. These settings preserve all imported file hashes in the combined candidate.

The two consecutive packaged single-submit passes were reported on the combined candidate before the hook edits. All nine tests in the relocated host integration and composer-focus suites passed. The pinned Ruff check, move-shim check, desktop ESLint, full desktop typecheck and plugin boundary check passed. Desktop ESLint reported its existing ignored-file warning for the JavaScript entry under `src/`; an explicit `pnpm exec eslint --no-ignore src/plugins/hermes-genui/plugin.js` check passed.

## Remaining review gates

Noah owns the release decision. CI and release verification cover the final commit, including the production build, packaged smoke, release archives and clean Linux and Windows bootstrap. The existing prompt snapshots require core-owner review.

From the repository root, use the Hermes test interpreter for the backend gate. The same command accepts the Linux and Windows release candidates and verifies the archived plugin files, license, renderer module and installer scripts byte for byte against the checkout.

```sh
python scripts/desktop-fork/verify-genui.py --archive "$LINUX_TARBALL" --archive "$WINDOWS_ZIP"
```

On a Linux build host, run the packaged first-turn test against the candidate's extracted directory in an isolated desktop session. It launches the candidate with a separately managed checkout backend and checks that a real board appears in the transcript, then reloads the renderer with its opt-out. Set `HERMES_E2E_PYTHON` to the checkout's test interpreter.

```sh
CI=1 HERMES_E2E_REQUIRE_PACKAGED=1 HERMES_E2E_PACKAGED_DIR="$EXTRACTED_LINUX_DIR" \
  xvfb-run -a pnpm --dir apps/desktop exec playwright test --config=e2e/core/playwright.config.ts \
  packaged-smoke.spec.ts -g 'packaged Hermes GenUI'
```

Also exercise first launch on clean Linux and Windows homes with the final, reachable fork commit, and confirm the backend can draw a board with the default tool settings. The offline repository-stage test covers the Linux checkout step. Final Linux and Windows release archives and clean Windows bootstrap remain to be verified. No push, deployment, active profile switch, service restart, mail connection or automation activation was performed.
