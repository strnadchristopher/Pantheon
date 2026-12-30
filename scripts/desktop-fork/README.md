# Pantheon fork releases

Pantheon reviews upstream changes through `pantheon upstream scan` and the Updates
workspace. Use `pantheon upstream register-weekly` in the profile that owns the checkout
to schedule a local briefing on Sunday at 09:00 America/Chicago. The briefing reports
new groups and is silent when there are none. Each `pantheon upstream take` creates a
local review branch and worktree based on the checkout that was scanned. The owner can
record a manual adaptation with `pantheon upstream adapt GROUP --commit SHA --reason TEXT`.

Pantheon deletes low-value test files on purpose and records them in
`pm/pantheon-pruned-tests.txt`. Upstream edits to those files do not count as
conflicts. `take` resolves them in favor of the deletion, and a group that only
edits pruned tests is listed as CONSIDER. A take that adds new upstream test files
names the `scripts/test_value_audit.py --paths ...` command to score them. See
"Pruning low-value tests" in `CONTRIBUTING.md`.

The profile's `upstream` block in `config.yaml` can specify `checkout`, `url`, and
`branch`. The defaults use the running checkout and NousResearch's `main`. The
`--repo`, `--url`, and `--branch` options override those settings for one command.

## Pantheon release channels

| Channel | Source | Apply |
| --- | --- | --- |
| **Beta** | Every push to `strnadchristopher/Pantheon:beta`, built by `beta-release.yml` and published to the rolling `channel-beta` feed | Verify and install the published archive |
| **Stable** | Versioned `fork-<buildId>` release from `main` | Verify and install the published archive, or build the tagged runtime |

Desktop and backend channels are selectable independently. See the
[native packaging guide](../../apps/desktop-gpui/packaging/README.md) for the stable
bootstrap, one-time beta migration, toolchain recovery and rollback.

The stable workflow checks `main` nightly and can also be started manually by the
maintainer. When there is a new release candidate, all sixteen Python slices, the
Linux GPUI test suite and both packaging legs start independently. The packages
must pass the Linux and Windows install rehearsals. The stable publish job
requires every result to be successful and rechecks that the tested commit is
still the tip of `main`. The workflow token publishes both verified archives,
their installers and the shared size and SHA-256 manifest. Only the latest five
stable releases are kept.

### Checks by channel

A change for beta needs only `scripts/quick-check` before its pull request: it runs
`cargo check`, ruff or oxlint on what the diff touches. Beta publishes after the merge
on its packages and install rehearsals; its GPUI tests and Python suite report there
without holding the publish.

The long checks belong to promotion into `main`. In a worktree checked out at the beta
commit you mean to promote, run:

```sh
scripts/promote-check
```

It runs `apps/desktop-gpui/scripts/lane verify --base origin/main` and the full UI
journey (`lane accept`, unless verify already ran it) on the build hosts. Each failed
step is looked up in the beta red table (`lane red`); it prints only the steps that are
newly red, or red on beta but failing differently. Exit 0 means nothing is newly red, 1
means something is, 2 means a lane could not run, and 3 means a native file has no
recorded proof in `apps/desktop-gpui/scripts/journeys`. It never pushes, merges or opens
anything, and `fork-release.yml` still gates the stable publish on its own.

### Timing comparisons

The provided audit measured beta run `48917575343` at 3m33s with test jobs skipped.
Across three beta GPUI runs, Windows took a median 224s including 41s setup, and
Linux took 103s including 43s setup. Those are packaging controls. Use
`db5d8050357805f7fa8f366bbb8942370cdc6206` as the pre-change workflow baseline
for the stable critical path.

For matched verification, use disposable runners with the same OS images, CPU
counts, locked dependencies and commit inputs. Repeat each baseline and candidate
measurement three times with cold caches, then three times with warmed caches.
Keep publish disabled for timing runs. Use the stand-in GitHub command in
`python3 -B tests/scripts/test_fork_stable_publication.py` to exercise publication
admission, including failed, cancelled and skipped predecessors.

- Run every slice with `HERMES_TEST_POOLED=1 HERMES_TEST_FORKSERVER=1
  HERMES_TEST_FILE_TIMEOUT=600 HERMES_TEST_SLICE=I/16 scripts/run_tests.sh`.
  Record tool/dependency setup, pre-compile, batch and isolated file counts,
  per-file and slice wall times, and the slowest-to-median slice spread. Compare
  the exact test-file union and failure/skip counts. Use the same locked test
  environment for a separate pooled versus `--no-pooled` comparison, excluding
  the repeat's prior `test_durations.json` from fresh-cache measurements.
- Record cache restore/save times and bytes, Rust test time, desktop build time,
  package/install rehearsal time, and plan-to-publish eligibility. The new
  critical path is the maximum of the test fan-out and the packaging fan-out.
  Release Cargo cache entries use the compiler, lockfile and native input hashes.
  Cached source mtimes are restored only when content matches.
- Replay identical pre-push hook input with `python3 -B scripts/pre_push.py
  --from-stdin` on clean and dirty checkouts with the same preinstalled tools. Use
  two refs pointing to the same candidate and destination SHA to test deduplication.
  Compare snapshot, Python and JS stage wall times and verify both failure paths.
  `--dry-run` exercises the hook's snapshot and planning path without running
  the selected checks. Snapshot Python and JS checks can overlap because
  `scripts/check --commit` uses its own isolated tree.

Three local dirty-tree dry runs with duplicate refs took a median of 6.22s
before and 3.00s after, with two materializations before and one after.
The host had no JS test dependencies, so this measures snapshot and planning time.
With the committed weights, the local planner found 7,533 files and estimated
2,018–2,020 seconds of work per shard. A four-worker simulation of batch
scheduling reduced the longest shard from 338.0s to 298.8s. The simulation
uses the committed estimates and omits interpreter startup and CI cache transfer.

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
pantheon plugins show hermes-genui
pantheon plugins install sagarmainkar/hermes-genui --ref 4d20b252a47b61df1e43465ce8b0bba4ce5410af --enable
```

To opt out, run `pantheon plugins disable hermes-genui` on the backend. Start a new chat to see changes to tools and prompt instructions.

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
On Noah, `pantheon usage --fork-subscriptions` returns the same JSON shape for SSH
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

## Fork agent runtime updates on Linux and Windows

Run the updater on the backend host, with Git on PATH and from the profile that
owns the runtime. Stable checks the versioned manifest and verifies its tag.
Beta checks the full branch tip SHA. Both channels in Pantheon's Updates panel
use these feeds. The panel shows the connected backend's running version and
commit alongside the selected runtime. The CLI `check` reports the live
gateway's `running_commit` and `running_version` for the owning profile, and
reports the selection separately as `current` (build ID) and `selected_commit`.

```sh
pantheon fork-runtime --channel beta check
pantheon fork-runtime --channel beta apply FULL_SHA_FROM_CHECK
```

For Stable, pass `--channel stable` and the versioned build ID returned by
`check`. `apply` builds from the release locks, verifies the resulting imports
and dashboard, and atomically selects the verified runtime for future
`fork-runtime run` invocations. The result includes `selection_only` and the
manual handoff steps. If the feed or the selection changes during staging,
check again before applying. Use `stage` followed by `activate` for an explicit
selection, including when moving a legacy versioned beta runtime to a Stable
build whose timestamp predates it. Beta staging checks enabled plugin
requirements against the locked graph.

For a foreground gateway, let active work finish, stop the existing gateway,
and launch the replacement with `pantheon fork-runtime run -- gateway run`. Use
the same profile, launch arguments and environment as the previous process.
On Windows, retarget an existing Scheduled Task or Startup launcher to that
command using the original `pantheon` executable as the launcher, then start it
again. For local startup from Pantheon, launch Desktop with `--python` pointing
to `%LOCALAPPDATA%\hermes-fork-runtime\releases\<build>\venv\Scripts\python.exe`
after stopping the existing owner. Use the same `--root` for all `fork-runtime`
commands if you chose a custom release store, and use its path for `--python`.

After relaunch, reconnect Desktop and choose **Check again**, or repeat the CLI
`check` from the gateway's owning profile. Confirm that `running_commit` equals
`selected_commit` and check the running version. `fork-runtime run -- --version`
prints the selected executable's version before handoff. To restore a previous
selection, use `pantheon fork-runtime rollback` and repeat the launcher handoff.

For Linux systemd user services, arrange a maintenance window with both gateway
and dashboard users. Let work finish and stop both units before applying. The
command prompts in a terminal and refuses active units or pending jobs. It keeps
each unit's CLI arguments, environment, including its profile, and working
directory. It replaces each unit's launcher with its verified staged entry point
through a systemd drop-in and checks the effective arguments after reload.
Supported launchers include a direct `pantheon` command, `python -m hermes_cli.main`,
`python /…/hermes_cli/main.py`, and Hermes' generated inline source launcher.

```sh
systemctl --user stop hermes-gateway.service hermes-dashboard.service
pantheon fork-runtime services apply <verified-build>
systemctl --user start hermes-gateway.service hermes-dashboard.service
pantheon fork-runtime services verify
```

Verification checks both main processes against the staged build and reports
the commit and package version. Check that the messaging gateway answers and
that Desktop connects to the backend and shows the target running commit. If
either service fails, use the same maintenance window to stop both units and run
`pantheon fork-runtime services rollback`. It restores the previous service
definitions for an explicit start. Rehearse profile data recovery separately
before deploying a release that changes its storage schema.
