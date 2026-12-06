# Hermes Desktop fork releases

Archie merges upstream `main` into `archie-desktop`. The merger uses the existing Codex
conflict-resolution step if needed, runs the desktop typecheck and fork tests, and pushes
the verified merge. A failed push leaves the verified local merge available for retry.
GitHub Actions builds the Linux x64 and Windows x64 releases on pushes to that branch or
by manual dispatch. Releases carry a shared UTC build ID, archive sizes and SHA-256 hashes.
GitHub keeps the latest five fork releases.

## Enable the weekly merge on Archie

Run these commands on the merger from a reviewed checkout. The source worktree used by
the service is `~/.hermes/cache/wt-desktop-fork`. Keep it on `archie-desktop` with a clean
working tree and configure `gh` to push to the fork as the merger account.

```sh
install -Dm755 scripts/desktop-fork/update ~/.local/bin/hermes-desktop-fork-update
install -Dm644 scripts/desktop-fork/hermes-desktop-fork-weekly.service \
  ~/.config/systemd/user/hermes-desktop-fork-weekly.service
install -Dm644 scripts/desktop-fork/hermes-desktop-fork-weekly.timer \
  ~/.config/systemd/user/hermes-desktop-fork-weekly.timer
systemctl --user daemon-reload
systemctl --user enable --now hermes-desktop-fork-weekly.timer
systemctl --user list-timers hermes-desktop-fork-weekly.timer
```

The timer runs at 04:00 America/Chicago each Sunday and catches a missed run the next time
the user timer starts. Its `--release-only` mode skips local packaging and installation.

## Client updates

Desktop checks the fork release feed shortly after launch and every 30 minutes. **Update
available** downloads and installs the release. **Restart to finish updating** reopens
Desktop with the launch arguments it received. URL and cloud gateways and the canonical
local gateway outlive Desktop. If Desktop owns the backend for a running turn, the
restart waits for that turn to finish.

Linux uses `~/.local/share/hermes-desktop-fork` and the existing launcher if present.
Windows uses `%LOCALAPPDATA%\Hermes-Fork` with directory junctions for `current` and
`previous` and a per-user **Hermes** Start Menu shortcut. A release-aware app can update
from a hand-extracted Windows folder and leaves that original folder in place. A binary
shipped before this updater needs a one-time bootstrap to a release-aware build. On Linux,
the existing `install` script can bootstrap from an extracted Linux archive. On Windows,
extract the first release ZIP and start `Hermes.exe` as with the original manual install.
IdeaPad uses the same release feed as Archie. The merger helper is no longer a client
update path.

Desktop keeps its layout, per-pane active tab, last session route, sidebar state and
transcript scroll anchors. Composer text is written under Electron's user-data directory
before a typed edit is acknowledged. Draft rows are local to Desktop and use the normal
session Send path.

## Isolated verification

Fork release CI builds Linux x64 on Ubuntu 22.04 and compiles `node-pty` from
source. Before uploading, it extracts the tarball, checks shipped ELF requirements
against GLIBC 2.35 and GLIBCXX 3.4.30, and uses the archived Electron and addon to
write to a PTY and read the shell's response.

On Noah, run the same gate on the downloaded CI candidate before publishing:

```bash
sha256sum /path/to/Hermes-fork-BUILD-linux-x64.tar.gz
bash scripts/desktop-fork/verify-linux-archive /path/to/Hermes-fork-BUILD-linux-x64.tar.gz
```

Record the commit, archive SHA-256, and gate output for the publish handoff.
The merger's weekly `--release-only` job publishes automatically, so coordinate
that job with the manual verification of this candidate.

`bash scripts/desktop-fork/update --test-list` prints the Vitest files shared by the
merger and Linux CI. For an isolated merger rehearsal use `--worktree`, `--state-dir`,
`--upstream-url` and `--release-only`. A fixture upstream only pushes when an explicit
fixture `HERMES_DESKTOP_FORK_URL` is also set. The legacy pack rehearsal can use
`--no-install --no-restart`.

Run the archive integration test on a Linux host that permits a local TCP listener.

```sh
HERMES_FORK_UPDATE_LOOPBACK=1 pnpm --dir apps/desktop exec vitest run \
  electron/fork-update.loopback.test.ts --maxWorkers=3
```

Visual tests use an isolated user-data directory and Xvfb. The compositor's blur is
validated separately on a real Wayland desktop.

## Hermes GenUI

Hermes GenUI 0.4.0 draws interactive boards inside replies. A fresh fork backend discovers `plugins/hermes-genui` and Desktop registers its renderer from the application bundle. Open a new Desktop conversation and ask for a comparison table. The default Tool Search bridge supports `show_blocks`. A clean install creates no scheduled jobs and reads no mail. [Source, revision, credits and fork compatibility notes](../../plugins/hermes-genui/FORK.md)

Both release archives carry the plugin, its MIT license and upstream credits under `resources/plugins/hermes-genui/`. A fresh local bootstrap uses the release's installer from `resources/fork-bootstrap/scripts/` and clones the backend at the application's fork commit. The Python process discovers plugins in its own installed checkout. Merely extracting an Electron archive does not add tools to a separately managed process.

When connecting to a separately managed Hermes backend, its operator controls installation. A backend running this fork already has the plugin. For an upstream backend running 0.22.5 or later, the operator can inspect and install the reviewed revision in the intended profile using the ordinary CLI. Use the backend's profile option if necessary. Existing copies and explicit disables should be reviewed before installation.

```sh
hermes plugins show hermes-genui
hermes plugins install sagarmainkar/hermes-genui --ref 4d20b252a47b61df1e43465ce8b0bba4ce5410af --enable
```

To opt out, run `hermes plugins disable hermes-genui` on the backend. Desktop also remembers its own switch under **Capabilities → Plugins → Hermes GenUI**. Start a new chat to see changes to tools and prompt instructions.
