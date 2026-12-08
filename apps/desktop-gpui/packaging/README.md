# Native Pantheon releases

Every fork release includes both Electron and native GPUI archives with the same
build ID. Native assets are `Hermes-gpui-<buildId>-win32-x64.zip` and
`Hermes-gpui-<buildId>-linux-x64.tar.gz`. `latest.json` adds `win32-x64-gpui` and
`linux-x64-gpui` beside Electron's existing keys. Each asset includes its size and
SHA-256. The Electron parser explicitly selects only its own keys.

## First Windows install

In PowerShell, download the bootstrap from a reviewed fork release (replace TAG):

```powershell
Invoke-WebRequest 'https://github.com/strnadchristopher/hermes-agent/releases/download/TAG/install-gpui.ps1' -OutFile "$env:TEMP\install-gpui.ps1"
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
  releases/<buildId>/hermes-desktop-gpui.exe
  releases/<buildId>/fork-build.json
  releases/<buildId>/fork-junction.exe
  current  -> releases/<buildId>
  previous -> releases/<priorBuildId>
```

Electron's sibling `Hermes-Fork\current`, releases and **Hermes** shortcut are
independent. Native updates never stop or replace a Hermes gateway.

## Update and rollback

The native app checks the shared feed at launch and every 30 minutes without
Python. Open Notifications and choose **Update** to download and verify the new
Windows archive. **Restart to update** flushes drafts, switches the junction and
launches the new executable. Active turns, admission and queued prompts block
restart. Downloads can proceed during a turn. A failed junction, shortcut or
process launch restores both pointer values. No release directories are deleted;
the previous build is retained for manual rollback, including a new process that
starts successfully but then fails during initialization.

To roll back, quit Pantheon and run the downloaded bootstrap:

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "$env:TEMP\install-gpui.ps1" -Rollback
```

Rollback swaps `current` and `previous`. Reinstalling an already present build
through the bootstrap is refused rather than overwriting its files. If a crash
leaves `gpui\.update-lock`, quit all native installers and Pantheon instances
before removing that lock. Unused release directories may be removed manually
only after confirming they are neither `current` nor `previous` nor running.

Local mode honors `--python`, `HERMES_DESKTOP_PYTHON` and `HERMES_PYTHON` before the
Windows Hermes installation's selected PM environment or checkout venv. Missing
local Python leaves the application shell open and never invokes the Microsoft
Store alias. Remote machine transport and its controls are provided by the remote
lane; installing a local backend is not a prerequisite for displaying the shell.

Linux archives can be extracted and launched directly. Their Update action opens
the release page; automatic native installation currently targets Windows x64.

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
