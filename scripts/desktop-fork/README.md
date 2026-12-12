# Pantheon fork releases

Pantheon reviews upstream changes through `hermes upstream scan` and the Updates
workspace. Use `hermes upstream register-weekly` in the profile that owns the checkout
to schedule a local briefing on Sunday at 09:00 America/Chicago. The briefing reports
new groups and is silent when there are none. Each `hermes upstream take` creates a
local review branch and worktree based on the checkout that was scanned. The owner can
record a manual adaptation with `hermes upstream adapt GROUP --commit SHA --reason TEXT`.

Pantheon deletes low-value test files on purpose and records them in
`pm/pantheon-pruned-tests.txt`. Upstream edits to those files do not count as
conflicts. `take` resolves them in favor of the deletion, and a group that only
edits pruned tests is listed as CONSIDER. A take that adds new upstream test files
names the `scripts/test_value_audit.py --paths ...` command to score them. See
"Pruning low-value tests" in `CONTRIBUTING.md`.

The profile's `upstream` block in `config.yaml` can specify `checkout`, `url`, and
`branch`. The defaults use the running checkout and NousResearch's `main`. The
`--repo`, `--url`, and `--branch` options override those settings for one command.

GitHub Actions (`fork-release.yml`) builds the native GPUI client (`apps/desktop-gpui`) for
Linux x64 and Windows x64. It is the only desktop client Pantheon builds; the Electron
client was removed. There are two release channels, one per branch:

| Channel | Branch | When | Gate | Release |
| --- | --- | --- | --- | --- |
| **beta** | `beta` | every push | none: it only has to build | prerelease `fork-<buildId>`, plus the rolling `channel-beta` release that carries the beta `latest.json` and installers |
| **stable** | `main` | nightly, 03:00 Central, only if `main` has commits no release carries | the Python suite (12 slices) and the GPUI Rust tests, then the install, update and rollback rehearsals | `fork-<buildId>`, marked latest |

The workflow's own `publish` job creates the release with the run's token (the repository's
Actions setting "Workflow permissions" must stay on read and write). Work lands on `beta`
first; merging `beta` into `main` promotes it, and the next nightly run tests and releases
it. Releases carry a shared UTC build ID, archive sizes and SHA-256 hashes. GitHub keeps the
latest five releases of each channel. To publish by hand, run
`scripts/desktop-fork/publish-release <sha> [--channel beta]` with the owner's `gh` login.

Each side picks its channel in Pantheon's Settings, under "Release channel":

- **Desktop app** reads the stable or beta `latest.json` and offers that channel's newest
  build. Until it is chosen, an install follows the channel its own build was published on.
- **Backend** is saved to the profile as `backendUpdateChannel`; `hermes fork-runtime check`
  and the backend's update notice read that channel's feed (`--channel` overrides it once).

### Build caches

`fork-release.yml` reuses work between runs, and every reuse is checked again before
anything ships:

- **GPUI `target/`** is keyed on the toolchain, `Cargo.lock` and every Rust or embedded
  input. Checkout gives every file a fresh mtime, so `scripts/ci/cargo_mtime_cache.py`
  restores the old mtime only for files whose SHA-256 is unchanged. Any edited or new file
  keeps the checkout time and Cargo rebuilds it.
- **Build id.** The GPUI binary reads its build id from the packaged `fork-build.json`
  beside the executable, so a commit that changes no Rust input reuses the cached binary.
  On Windows the exe's `ProductVersion` is compiled as a fixed slot, then
  `scripts/ci/stamp_windows_version.py` writes the real id into the packaged copy. The
  packaging step re-reads the id to confirm it.
- **Concurrency.** A newer `beta` push cancels the older beta run. Stable runs are never
  cancelled.

Actions caches are scoped by branch, so a branch's caches never seed `main`. The first
`main` run after these keys change builds cold (about 11 minutes). Each GPUI entry is
about 0.7 GB per OS, and a commit that changes Rust adds a new one. GitHub's 10 GB
repository budget evicts the least recently used entries, which are the oldest GPUI
targets. The caches every run touches stay.

## Client updates

Fork releases carry the native GPUI archives (`Hermes-gpui-…`) and their installers.
Windows native Pantheon installs independently under `%LOCALAPPDATA%\Hermes-Fork\gpui`
and has its own **Pantheon** Start Menu shortcut. Use the release's `install-gpui.ps1`
(Windows) or `install-gpui.sh` (Linux x64:
`curl -fsSL https://github.com/strnadchristopher/Pantheon/releases/latest/download/install-gpui.sh | bash`,
installing to `~/.local/share/pantheon-gpui`) for a first install. For beta, use the copies on
the rolling release: `curl -fsSL https://github.com/strnadchristopher/Pantheon/releases/download/channel-beta/install-gpui.sh | bash`
(or set `PANTHEON_CHANNEL=beta` for either script). `latest.json` lists the native
archives under `linux-x64-gpui` and `win32-x64-gpui` with `name`, `url`, `sha256`, `size`;
`publish-release` refuses to publish unless both exist. See the [native packaging
guide](../../apps/desktop-gpui/packaging/README.md) for the PowerShell bootstrap,
in-app updates, rollback and cross-build commands. `hermes desktop` launches the
installed GPUI client.

The agent runtime (`hermes fork-runtime`, `hermes_cli/fork_runtime_release.py`) reads only
`buildId` and `commit` from the same feed and installs the tagged source.

### Electron builds installed before the removal

Earlier releases also shipped an Electron client (`Hermes-fork-…`, feed keys `linux-x64` and
`win32-x64`). Copies already installed (Linux `~/.local/share/hermes-desktop-fork`, Windows
`%LOCALAPPDATA%\Hermes-Fork`) keep working against the Pantheon gateway: every HTTP and
WebSocket surface they use is unchanged. Their updater polls this feed every 30 minutes;
the feed no longer has an entry for their platform, so the check fails to parse the release,
logs it and returns to idle. They never see an update and keep running the build they have.

## Isolated verification

Release CI builds the Linux archive on Ubuntu 22.04. Before uploading, it checks the
binary's ELF requirements against GLIBC 2.35 (`scripts/bundles/glibc_floor.py`) and
runs `scripts/desktop-fork/test-gpui-linux-update` (install, update and rollback on an
isolated root). Windows runs `apps/desktop-gpui/packaging/test-install.ps1` the same way.

To repeat the Linux gate on a downloaded candidate before publishing:

```bash
sha256sum /path/to/Hermes-gpui-BUILD-linux-x64.tar.gz
bash scripts/desktop-fork/test-gpui-linux-update /path/to/Hermes-gpui-BUILD-linux-x64.tar.gz \
  apps/desktop-gpui/target/release/examples/native_update_cli
```

Record the commit, archive SHA-256, and gate output for the publish handoff.

## Hermes GenUI

Hermes GenUI 0.4.0 draws interactive boards inside replies. A fresh fork backend discovers `plugins/hermes-genui`; the GPUI client renders its boards through the native port (`apps/desktop-gpui/PLUGINS.md`), and installed Electron builds load the plugin's `desktop/plugin.js` from the backend. Open a new conversation and ask for a comparison table. The default Tool Search bridge supports `show_blocks`. A clean install creates no scheduled jobs and reads no mail. [Source, revision, credits and fork compatibility notes](../../plugins/hermes-genui/FORK.md)

`python scripts/desktop-fork/verify-genui.py` exercises the bundled tools, bridge and HTTP reader in fresh backend homes (clean, disabled, same-name collision, duplicate boards).

When connecting to a separately managed Hermes backend, its operator controls installation. A backend running this fork already has the plugin. For an upstream backend running 0.22.5 or later, the operator can inspect and install the reviewed revision in the intended profile using the ordinary CLI. Use the backend's profile option if necessary. Existing copies and explicit disables should be reviewed before installation.

```sh
hermes plugins show hermes-genui
hermes plugins install sagarmainkar/hermes-genui --ref 4d20b252a47b61df1e43465ce8b0bba4ce5410af --enable
```

To opt out, run `hermes plugins disable hermes-genui` on the backend. Start a new chat to see changes to tools and prompt instructions.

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
the Claude seat with the most fresh 5h quota remaining above 5%, excluding any
seat known to have exhausted its weekly allowance. Claude uses Opus 5.5 medium,
breaking ties in seat order. If neither seat qualifies, Auto uses the OpenAI
subscription (GPT 6.2 Sol high), unless OpenAI is known exhausted and a Claude
seat's quota is unread. A chat can still open when every subscription is out;
the first turn may need a different model. The selected seat survives resume
independently of the DirectSDK login pool order. Use the model picker to change it.

## Fork agent runtime updates on Linux

The Desktop sidebar reports a fork inference release against the connected
backend's running commit. It shows version evidence and directs the operator to
the backend host. `hermes fork-runtime check` reads the manifest and reports the
selected CLI build, available build, and the owning profile's gateway version
when available. The GPUI client updates itself from the `*-gpui` feed entries.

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
