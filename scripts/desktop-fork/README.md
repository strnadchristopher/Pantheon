# Hermes Desktop fork releases

The fork's work lives on its `main` branch. Archie merges upstream `main` into it every
week. Before merging, the merger fast-forwards its checkout to the fork's `main`, so
commits pushed from other machines are included; if the two have diverged it stops
without changing either. The merger uses the existing Codex conflict-resolution step if
needed, runs the desktop typecheck and fork tests, and pushes the verified merge to `main`
and to `archie-desktop`. `archie-desktop` is a mirror kept for builds released before the
move, which stamp it as their bootstrap branch; don't commit to it directly. A failed push
leaves the verified local merge available for retry. GitHub Actions builds the Linux x64
and Windows x64 releases on pushes to `main` or by manual dispatch. Releases carry a shared UTC build ID, archive sizes and SHA-256 hashes.
GitHub keeps the latest five fork releases.

## Enable the weekly merge on Archie

Run these commands on the merger from a reviewed checkout. The source worktree used by
the service is `~/.hermes/cache/wt-desktop-fork`. Keep its local branch named
`archie-desktop` (it shares a repository with the live backend checkout, which owns the
local `main`) with a clean working tree and configure `gh` to push to the fork as the merger account.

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

## Noah subscription routing

Enable the policy in the owning backend profile's `config.yaml`. Paths and
identity digests are local values. Archie models are identified by Switchboard's
`/v1/models` field `owned_by`. Archie serves `bonsai` and `ollama`.
`shiva-a380` is a separate host and is excluded from this catalog.

```yaml
fork_subscriptions:
  enabled: true
  accounts:
    openai:
      identity_sha256: "<Codex principal digest>"
    claude-1:
      directory: "/absolute/path/to/official-claude-seat-1"
      identity_sha256: "<Claude seat 1 identity digest>"
    claude-2:
      directory: "/absolute/path/to/official-claude-seat-2"
      identity_sha256: "<Claude seat 2 identity digest>"
    antigravity-cli: {}
  switchboard:
    base_url: "http://switchboard-host:port/v1"
    engines: ["bonsai", "ollama"]
```

The Claude digest is SHA-256 of the trimmed, case-folded account identity reported
in Claude Code's `auth status` for the selected `CLAUDE_CONFIG_DIR`. The Codex
digest uses the same normalization of Hermes' `codex:<account_id>:<principal>`
identity from its existing Codex OAuth resolver. The two Claude directories and
identities must differ. The DirectSDK quota hook receives the identity-checked
directory selector for each seat. The Antigravity opt-in runs the official
`agy usage --json` command as the backend's OS user. Its active login supplies
the Google account's quota. The CLI exposes no account selector in `usage --help`,
so Hermes cannot verify that this is the intended Google account. The status bar
uses the Gemini Models bucket for the Google row and lists the additional model
groups separately in the tooltip. An existing `antigravity-cli` account entry
continues to opt in.

The Desktop status bar polls the authenticated `fork.subscriptions` method.
On Noah, `hermes usage --fork-subscriptions` returns the same JSON shape for SSH
consumers. The account IDs are `openai`, `claude-1`, `claude-2`, and
`antigravity-cli`. Each row carries `age_s` and `five_hour` and `weekly`
windows. The latter have status `known`, `unknown`, `unsupported`, or
`stale`. The Antigravity row also supplies `bucket_label`, `identity_note`, and
`groups` with individual `five_hour` and `weekly` windows. Use `remaining_pct`
only when status is `known`. The gateway caches
the four-row summary for 120 seconds, and the CLI reads the provider-native
sources on demand.

A new Desktop chat's Auto pick is pinned when the owner creates it. It selects
the eligible Claude seat with the most fresh 5h quota remaining above 5%, with Opus
5.5 medium, breaking ties in seat order. OpenAI GPT 6.2 Sol high is selected when
both fresh Claude values are at or below 5%. With insufficient data, Auto asks
for an explicit choice or a retry. The selected seat survives resume independently
of the DirectSDK login pool order. The user can change a chat's selection through
the existing model picker.

## Fork agent runtime updates on Linux

The Desktop sidebar reports a fork inference release against the connected
backend's running commit. It shows version evidence and directs the operator to
the backend host. `hermes fork-runtime check` reads the manifest and reports the
selected CLI build, available build, and the owning profile's gateway version
when available. The Electron application uses its own updater.

```sh
hermes fork-runtime check
hermes fork-runtime stage <available-build>
hermes fork-runtime activate <verified-build>
hermes fork-runtime rollback
hermes fork-runtime run -- --version
```

Staging verifies the release tag's full commit against the manifest, builds its
runtime from the release lock, prebuilds the dashboard, and checks the package
version and imports in a disposable profile. CLI activation and rollback update
one atomic selection file used by future `fork-runtime run` invocations.

For Linux systemd user services, arrange a maintenance window with both gateway
and dashboard users. Let work finish and stop both units before applying. The
command prompts in a terminal and refuses active units or pending jobs. It keeps
each unit's CLI arguments, environment, including its profile, and working
directory. It replaces each unit's launcher with its verified staged entry point
through a systemd drop-in and checks the effective arguments after reload.
Supported launchers include a direct `hermes` command, `python -m hermes_cli.main`,
`python /…/hermes_cli/main.py`, and Hermes' generated inline source launcher.

```sh
hermes fork-runtime services apply <verified-build>
systemctl --user start hermes-gateway.service hermes-dashboard.service
hermes fork-runtime services verify
```

Verification checks both main processes against the staged build and reports
the commit and package version. Check that the messaging gateway answers and
that Desktop connects to the dashboard. If either service fails, use the same
maintenance window to stop both units and run
`hermes fork-runtime services rollback`. It restores the previous service
definitions for an explicit start. Rehearse profile data recovery separately
before deploying a release that changes its storage schema.
