# Native Pantheon releases

Every fork release ships the native GPUI client only; Pantheon no longer builds
the Electron client. The assets are `Hermes-gpui-<buildId>-win32-x64.zip` and
`Hermes-gpui-<buildId>-linux-x64.tar.gz`. `latest.json` carries only the
`win32-x64-gpui` and `linux-x64-gpui` keys; the release also carries the
`install-gpui.sh` and `install-gpui.ps1` bootstraps. Each asset includes its size and
SHA-256. Electron builds installed earlier still poll the feed for their own keys,
find none, and keep running the build they have.

## First Linux install

One command (verifies the archive's SHA-256 and size, no root, needs `curl`, `tar`, `python3`):

```sh
curl -fsSL https://github.com/strnadchristopher/Pantheon/releases/latest/download/install-gpui.sh | bash
```

It installs to `~/.local/share/pantheon-gpui` (`$XDG_DATA_HOME/pantheon-gpui`, or `$PANTHEON_GPUI_ROOT`):

```text
pantheon-gpui/
  install.lock                        (persistent flock file)
  releases/<buildId>/{hermes-desktop-gpui,fork-build.json,ai.nous.hermes.gpui.desktop,ai.nous.hermes.gpui.png}
  current  -> releases/<buildId>     (symlink, replaced atomically)
  previous -> releases/<priorBuildId>
```

and writes `~/.local/share/applications/ai.nous.hermes.gpui.desktop` (absolute `Exec`/`Icon`
pointing at `current`) plus `~/.local/bin/pantheon-gpui`. Re-running it installs the latest
build; an already-installed build is left alone. The Linux binary is built on Ubuntu 22.04,
so it needs glibc >= 2.35 (CI fails the build otherwise).

## First Windows install

In PowerShell, download the bootstrap from a reviewed fork release (replace TAG):

```powershell
Invoke-WebRequest 'https://github.com/strnadchristopher/Pantheon/releases/download/TAG/install-gpui.ps1' -OutFile "$env:TEMP\install-gpui.ps1"
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "$env:TEMP\install-gpui.ps1"
```

The script reads the latest feed, validates the native archive name, build identity,
size and SHA-256, and installs without administrator privileges or Python. The
Start menu entry is **Pantheon**. The executable contains the application icon and
version resource and uses the Windows GUI subsystem in release builds.
The Windows ZIP includes the Visual C++ runtime DLLs from the build runner's
redistributable directory, so it does not depend on Electron's runtime files.

Native files live exclusively under `%LOCALAPPDATA%\Hermes-Fork\gpui`:

```text
gpui/
  .update-lock                        (persistent exclusive-open file)
  releases/<buildId>/hermes-desktop-gpui.exe
  releases/<buildId>/fork-build.json
  releases/<buildId>/fork-junction.exe
  current  -> releases/<buildId>
  previous -> releases/<priorBuildId>
```

A previously installed Electron build's sibling `Hermes-Fork\current`, releases and
**Hermes** shortcut are independent and left untouched. Native updates never stop or replace a Hermes gateway.

The window and the **Pantheon** Start menu shortcut share the AppUserModelID
`ai.nous.hermes.gpui`, so a taskbar pin is the running window's button on every release.
The app stamps a shortcut written by an older build the first time it starts. A pin made
before that keeps its old identity: unpin it and pin **Pantheon** again once.

## Update and rollback

The native app checks for updates at launch and prepares an available release in
the background. Once the update is ready, the app releases the install lock and
keeps the verified files in its own staging directory. **Update app** flushes
drafts, takes the lock again, switches the pointers and launches the new executable.
Active turns, admission and queued prompts block restart. Downloads can proceed
during a turn. If another installer changed the active release while the update
was ready, Pantheon checks again before offering a restart. A failed pointer
switch, shortcut refresh or process launch restores the original pointer values.
The previous build is retained for manual rollback, including when the new process
starts successfully and then fails during initialization.

To roll back, quit Pantheon and run the downloaded bootstrap:

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "$env:TEMP\install-gpui.ps1" -Rollback
```

Rollback swaps `current` and `previous`. The Windows bootstrap refuses to overwrite
an already present build. Unused release directories may be removed manually after
confirming they are outside `current` and `previous` and their processes have exited.

### Install locks and migration

On Windows, the app and PowerShell bootstrap open `.update-lock` with exclusive
sharing. On Linux, the app and Bash bootstrap take an exclusive `flock` on
`install.lock`. Leave these files in place. The operating system releases ownership
when the handle closes or its owner exits. If an install or update reports that
another one is running, retry when it finishes. On Windows the native updater
passes its lock handle to each junction helper, which holds it until it exits
even if the updater exits first. The desktop relaunch and build subprocesses
use their usual handles. The PowerShell bootstrap holds its own lock while
waiting for the helper. If the bootstrap is forcibly stopped, let the helper
finish before retrying an update. A forced exit during activation can interrupt
the two pointer writes. Inspect `current` and `previous` before choosing a
recovery action in that case.

To migrate an older client, quit all older Pantheon instances and let any older
bootstrap finish. Then run the updated bootstrap with a release containing the
lock fix. The Windows bootstrap checks for desktop and junction-helper processes
from the selected install root before touching releases or pointers. If it
cannot verify a matching process's location, it stops and asks you to retry
after Pantheon and the updater have exited. An abandoned Windows `.update-lock`
is reused as-is. On Linux an abandoned
`.update-lock` can be left in place because the app uses `install.lock`. Older
Windows clients treat the persistent file as busy. Older Linux clients still use
the separate marker and can race with the installer. Use the updated bootstrap
for rollback and quit any rolled-back client with the old updater before updating
the same root again. The older Linux Bash bootstrap already uses `install.lock`.

Local mode honors `--python`, `HERMES_DESKTOP_PYTHON` and `HERMES_PYTHON` before the
Windows Hermes installation's selected PM environment or checkout venv. Missing
local Python leaves the application shell open and never invokes the Microsoft
Store alias. Remote machine transport and its controls are provided by the remote
lane; installing a local backend is not a prerequisite for displaying the shell.

## Beta updates

Choose **Beta** under **Settings → Release channel → Desktop app**. Pantheon checks
the full SHA of `strnadchristopher/Pantheon:beta`. Checks read the ref and the
installed identity. **Update app** fetches the same branch into an install-owned
staging directory, verifies that its tip still matches the checked SHA, and runs
`cargo build --locked --release`. If the tip moved, Pantheon checks again.
Cargo downloads and build outputs are cached under `beta-cache` in the install root.
**Restart to update** launches the selected build. The previous install is retained
for rollback.

Before building, install Git and a current stable Rust toolchain with Cargo on PATH.
On Linux, install the GPUI development libraries and build tools listed in
[`fork-release.yml`](../../../.github/workflows/fork-release.yml). On Windows, install
the x64 MSVC C++ build tools, CMake and the Windows SDK with `fxc.exe`. If the
ordinary launcher cannot find MSVC, launch Pantheon from an x64 Developer PowerShell.
Build errors include the path to `beta-cache/build.log`. A fetch or build failure
leaves the current install and rollback target in place. Restart requires a successful
build and install check.

For a new machine, start with the verified stable GPUI bootstrap above. Older beta
binaries that still poll `channel-beta`, or a stable bootstrap that predates branch
updates, need a one-time migration using a **reviewed** Pantheon source checkout
containing this updater. Build the headless updater with an external Cargo target
directory, then use the resulting `release/examples/native_update_cli` or
`native_update_cli.exe`:

```sh
cargo build --locked --release --no-default-features --target-dir /absolute/owned/build-cache \
  --manifest-path apps/desktop-gpui/Cargo.toml --example native_update_cli
native_update_cli beta-check
native_update_cli beta-apply FULL_SHA_FROM_CHECK
```

Quit the old app before running the migration and reopen Pantheon from its normal
launcher. The result follows Beta by default unless a channel was explicitly saved in
Settings. Select Stable to return to the versioned archive channel. The headless
driver also provides `rollback`.

### Updater verification

Stable checks require the archive name, size, SHA-256 and installed build identity
to match. Linux uses atomic symlink replacement and Windows uses the junction
helper. The headless driver reads the same install layout. Use `PANTHEON_GPUI_ROOT`
on Linux or an isolated `LOCALAPPDATA` and Start Menu profile on Windows for testing.

`scripts/desktop-fork/test-gpui-linux-update` exercises stable install, update,
rollback, a tampered archive and contention with the Bash installer's `flock`.
`packaging/test-install.ps1` exercises the Windows bootstrap with an abandoned
marker in a private root. Native tests kill a lock owner and check recovery, test
contention with `flock` on Linux and the real bootstrap on Windows, and exercise
restart retry and pointer restoration.

On Archie, run from the repository root with `GPUI_ARCHIVE` set to the absolute
path of a Linux release archive:

```sh
cargo test --locked --manifest-path apps/desktop-gpui/Cargo.toml --no-default-features --lib native_update::
cargo test --locked --manifest-path apps/desktop-gpui/Cargo.toml --bin hermes-desktop-gpui app_downloads_then_offers_restart
cargo build --locked --manifest-path apps/desktop-gpui/Cargo.toml --release --no-default-features --example native_update_cli
bash scripts/desktop-fork/test-gpui-linux-update "$GPUI_ARCHIVE" apps/desktop-gpui/target/release/examples/native_update_cli
```

On Windows, run from the repository root with `GPUI_PACKAGE` set to the unpacked
Windows release directory:

```powershell
cargo test --locked --manifest-path apps/desktop-gpui/Cargo.toml --no-default-features --lib native_update::lock::tests
cargo build --locked --manifest-path apps/desktop-gpui/Cargo.toml --release --no-default-features --example native_update_cli
powershell.exe -NoProfile -ExecutionPolicy Bypass -File apps/desktop-gpui/packaging/test-install.ps1 -Package "$env:GPUI_PACKAGE" -IdentityProbe apps/desktop-gpui/target/release/examples/native_update_cli.exe
```

## Build and verification

```sh
cd apps/desktop-gpui
cargo test --locked --no-default-features --lib
python3 scripts/windows_cross.py check
python3 scripts/windows_cross.py build
```

`fork-release.yml` builds on Windows and Ubuntu, caches Cargo, and uploads separate
workflow artifacts. On Windows the library tests exercise real NTFS junctions
using the helper compiled by CI. `test-install.ps1` exercises bootstrap install,
update, manual rollback, failure recovery and Electron isolation in a temporary
root. Those tests do not launch a GUI. A linked PE and a passing installer test
do not establish that the window launches or renders on a Windows laptop.

The Linux cross-build helper requires cargo-xwin, the Rust MSVC target, LLVM and
Wine. It downloads a SHA-256-pinned Microsoft SDK shader compiler into this
worktree's `.lane/windows-cross` and uses a private Wine prefix without a display.
GPUI 0.2.2 otherwise omits release shader generation when the build host is Linux.
The helper copies the exact locked crate into an isolated overlay and changes
only its build-script host gate and build dependency. It changes the overlay's
GPUI lock entry from registry to that local path while retaining every pinned
version, then runs `cargo xwin check --locked --target x86_64-pc-windows-msvc` or
`cargo xwin build --locked --release --target x86_64-pc-windows-msvc`. Its output
uses the normal native target directory. It never edits the Cargo registry or
the checked-in lockfile. The overlay also makes GPUI's manifest resource path
absolute for LLVM-RC. Native Windows CI uses the unchanged published GPUI.
