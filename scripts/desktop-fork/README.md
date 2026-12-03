# Archie frontend updates

These are the versioned sources of `~/.local/bin/hermes-desktop-fork-install`
and `~/.local/bin/hermes-desktop-fork-update`. Copy them there with mode 755.
Copying the helpers does not install or launch Desktop.

The installer verifies `hermes:walglass:get` and `redirectNewSessionTab` in the shipped
`resources/app.asar.unpacked/dist/` main bundle and renderer assets, copies the default-brand Linux unpacked app into an
immutable `releases/build-*` directory, then atomically changes `previous` and
`current` symlinks. There is no point at which `current` names half-copied files.
Old releases are retained for review/rollback. A pre-existing ordinary directory
at either pointer is rejected rather than introducing a non-atomic migration.

The updater requires clean `archie-desktop` and `archie-fork` branches. A
900-second fetch reads upstream main without changing origin; a separate fetch
reads the plugin's origin/archie-fork. Both already contained means no build.
It merges, optionally runs noninteractive ephemeral Codex to resolve conflicts,
verifies unmerged paths/markers/whitespace and typecheck, tests and packs. It
reuses dependencies, installs the frozen lock only when changed or absent,
explicitly prepares Electron, and preserves upstream's native-input receipts.
Build/test home, runtime, temp and cache paths are confined to the worktree; an explicit Python interpreter prevents automatic runtime bootstrapping. Only after packed-marker verification may it call the installer. Failure resets
tracked source state to the two original commits, restores the install pointers
if necessary and publishes an error with the log path. Nothing pushes.

The frontend's **client** update action selects this helper on Linux when it is
executable; backend actions retain their separate upstream paths. The main
process starts it in a transient user unit, polls its run-ID-bound JSON status,
and requests a normal app quit at `ready_to_restart`. The script waits for that
exact PID/start-time pair to disappear, then invokes the existing launcher in a
new transient unit. It never signals the app or gateway. A stock host without
the helper uses the stock updater. Logs and atomic status snapshots are under
`~/.local/share/hermes-desktop-fork/`.

For isolated verification, the updater accepts `--worktree`, `--plugin`,
`--state-dir`, `--upstream-url`, `--no-install` and `--no-restart`. Use **both**
last flags in test clones. `verified` is their successful terminal status;
`done` is a no-op or a completed installed update. These overrides are never
supplied by the UI. No-op tests still fetch both local fixture repositories.

The helper does not deploy the plugin into an active plugin installation.
Building `~/GitHub/tiled-sessions/desktop/plugin.js` prepares the artifact for
Noah's separate plugin verification and deployment.
