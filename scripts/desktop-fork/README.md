# Archie frontend updates

Versioned sources for the local-only `archie-desktop` build. Never push this branch.
Noah installs the reviewed build; building does not install or launch Desktop.

The installer verifies `hermes:walglass:get` and `hermes.desktop.tiling.global.v1.`
in the unpacked main/renderer bundles, copies the default-brand Linux unpacked app
into an immutable release directory, then atomically changes `previous` and
`current`. It retains old releases for rollback.

The updater requires a clean `archie-desktop` branch. Its bounded fetch reads
upstream main without changing origin. An already-contained main means no build.
It merges, optionally resolves conflicts with ephemeral Codex, checks whitespace,
conflict markers and typecheck, runs the fork's Vitest list (including core tiling),
prepares Electron and packs. It reuses dependencies and installs the pinned frozen
lock only when needed. Its build home/runtime/cache/temp directories are isolated.
Only after packed-marker verification may it install. Failure restores tracked
source state and install pointers. Nothing pushes.

Tiling now lives in `apps/desktop/src/features/tiling/`. There is no plugin checkout,
fetch, merge, build or deployment in this flow. The renderer ignores the retired
`tiled-sessions` disk plugin. Legacy plugin settings/workspaces are copied once to
`hermes.desktop.tiling.global.v1.*`; old keys remain for rollback. Shortcut action
IDs remain `tiled-sessions.*`, preserving existing overrides. Sessions header
controls and Settings → Sessions own tiling settings and saved workspaces.

The client update action selects the local helper when present; backend update
paths stay separate. The main process polls its run-ID-bound status and requests
a normal quit only at `ready_to_restart`. The helper waits for that exact
PID/start-time pair and then invokes the existing launcher. It never signals the
app or gateway.

For isolated updater verification use `--worktree`, `--state-dir`, `--upstream-url`,
`--no-install` and `--no-restart` (both final flags required for rehearsals).
`node --test scripts/desktop-fork/update.test.mjs` verifies frontend-only no-op and
fetch-failure recovery without any plugin repository. `rehearse.mjs` exercises
merges in local clones.

Visual tests must never use the live display or user profile. Run under:

```sh
env -u WAYLAND_DISPLAY -u HYPRLAND_INSTANCE_SIGNATURE xvfb-run -a -s "-screen 0 1920x1920x24" <command>
```

The `e2e/archie-polish.spec.ts` fixture passes `--ozone-platform=x11`, supplies an
isolated HOME, HERMES_HOME and user-data directory, and writes portrait/landscape
evidence to `~/.hermes/cache/polish-shots/`. Xvfb cannot demonstrate compositor
blur; computed styles prove the palette, masks and surface contract.
