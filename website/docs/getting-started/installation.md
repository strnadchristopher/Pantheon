---
sidebar_position: 2
title: "Installation"
description: "Install Hermes Agent and Pantheon's native desktop with the source installers, Docker, Nix, or the Termux APT package"
---

<head>
  <title>Install Hermes Agent: Official Guide | Nous Research</title>
  <meta property="og:title" content="Install Hermes Agent: Official Guide | Nous Research" />
</head>

# Installation

Get Hermes Agent up and running in under two minutes!

:::tip Platform Support
For the full platform support matrix (which OSes, distribution methods, and
platform-gated features are supported), see **[Platform Support](./platform-support.md)**.
:::

## Quick Install
### Desktop app {#desktop-packages-on-macos-windows-and-linux}

Pantheon's desktop is the native GPUI client for **Linux x64** and **Windows x64**,
installed from this fork's
[GitHub Releases](https://github.com/strnadchristopher/Pantheon/releases/latest)
by a bootstrap script that verifies the archive's size and SHA-256 and needs no
root or administrator rights. On Linux:

```bash
curl -fsSL https://github.com/strnadchristopher/Pantheon/releases/latest/download/install-gpui.sh | bash
```

On Windows, download `install-gpui.ps1` from the release and run it with
`powershell.exe -NoProfile -ExecutionPolicy Bypass -File install-gpui.ps1`.
See [Desktop & Webapp → Install](../user-guide/desktop.md#install) for details.

On Linux the same command also installs Hermes when the machine has none, and asks
for a model provider; `PANTHEON_APP_ONLY=1` skips that. On Windows, run the
command-line install below first. The desktop can also use a backend on another machine
([Connecting to a remote backend](../user-guide/desktop.md#connecting-to-a-remote-backend)).
Pantheon does not ship upstream's packaged Electron bundles (macOS app, MSIX /
Microsoft Store, AppImage).

### Command-line install
For the agent, CLI and gateway (which the desktop connects to), run:

#### Linux / macOS / WSL2
```bash
curl -fsSL https://raw.githubusercontent.com/strnadchristopher/Pantheon/main/scripts/install.sh | HERMES_REPO_URL=https://github.com/strnadchristopher/Pantheon.git bash
```

#### Windows (native)

Run in powershell:
```powershell
$env:HERMES_REPO_URL = 'https://github.com/strnadchristopher/Pantheon.git'
irm https://raw.githubusercontent.com/strnadchristopher/Pantheon/main/scripts/install.ps1 | iex
```

Once the desktop is installed, `pantheon desktop` (or `pantheon gui`) launches it:
```bash
pantheon desktop
```

### Android / Termux

Use the [Termux APT package](./termux.md) on aarch64 Android devices.
Configure its signed repository before running `pkg install hermes-agent`.
The desktop/server scripts are not the Termux installation path.

### What the source installer does

The scripts clone the source, bootstrap uv, and delegate dependency preparation
to PM. PM provides pinned Python, Node.js, npm, pnpm, ripgrep, and FFmpeg. The source
installation selects the `all` Python extra, not every optional extra.
PM also installs the browser and computer-use tools by default: a pinned
Chromium (Chrome for Testing) that Hermes launches for local browsing, and
`cua-driver` (the computer-use driver, on macOS, Windows and glibc Linux). If a
download fails, the install still completes and prints the command to retry.
The browser driver behind `browser_exec` (browser-harness, the engine of the
Browser Use CLI) is a regular Python dependency, so every install, the Desktop
app included, already has it. Where PM has no Chromium build (Android/Termux,
musl Linux), Hermes uses a system `chromium` on `PATH` instead.
Other optional tools use their feature-specific installation paths.

A new install lands on the latest stable release, the channel `pantheon update`
follows from then on (see [Updating](./updating.md)). To install the tip of
`main` instead, pass `--channel main` on POSIX or `-Channel main` on Windows
(or set `HERMES_INSTALL_CHANNEL=main` first, for the one-liners).

To leave the browser tools out, pass `--skip-browser` on POSIX or `-SkipBrowser`
on Windows; for the computer-use driver, `--skip-computer-use` /
`-SkipComputerUse`. Hermes remembers these choices: later installs and
`pantheon update` do not add them back. Run `pantheon pm install chromium` or
`pantheon pm install cua-driver` to install them and undo the choice.

The scripts create a launcher and prepare the data directory. Interactive runs
also invoke setup and gateway configuration. `--non-interactive` on POSIX, or
`-NonInteractive` on Windows, skips stages that need input. The optional
`--include-desktop` / `-IncludeDesktop` stage builds the desktop from source.

On a terminal the scripts show one status line per step and write the output
of git, uv and the builds to `logs/install.log` under the Hermes data
directory; a failed step prints its last lines and the log path. CI (`CI` or
`GITHUB_ACTIONS` set), redirected output, `--verbose` / `-Verbose` or
`HERMES_INSTALL_VERBOSE=1` stream everything instead.

#### Install layout

| Method | Code | CLI entry point | Default user data |
|---|---|---|---|
| POSIX source script | `~/.hermes/hermes-agent/` | `~/.local/bin/hermes` wrapper | `~/.hermes/` |
| Windows source script | `%LOCALAPPDATA%\hermes\hermes-agent\` | `%LOCALAPPDATA%\hermes\bin\` | `%LOCALAPPDATA%\hermes\` |
| Docker | `/opt/hermes/` | Image entrypoint and `hermes` shim | Mounted `/opt/data/` |
| Termux APT | `$PREFIX/lib/hermes-agent/` | Symlinks in `$PREFIX/bin/` | `~/.hermes/` |

`HERMES_HOME` selects user data. The POSIX script's `--dir` selects its source
checkout independently. Windows provides `-HermesHome` and `-InstallDir`.
Running the POSIX script as root does not select an automatic FHS layout:
it uses root's home unless you provide an explicit source path.

PM's tool store and per-install Python generations have separate lifetimes.
See [Package management](../reference/package-management.md) for their locations.
Do not remove the data root to repair an application installation.

### After Installation

Reload your shell and start chatting:

```bash
source ~/.bashrc   # or: source ~/.zshrc
pantheon             # Start chatting!
```

To reconfigure individual settings later, use the dedicated commands:

```bash
pantheon model          # Choose your LLM provider and model
pantheon tools          # Configure which tools are enabled
pantheon gateway setup  # Set up messaging platforms
pantheon config set     # Set individual config values
pantheon config get     # Inspect individual config values
pantheon setup          # Or run the full setup wizard to configure everything at once
```

:::tip Already running Hermes on another machine?
You don't need to rebuild your setup from scratch. Restore a full backup with `pantheon import` (see [Exporting Hermes to another machine](../reference/faq.md#exporting-hermes-to-another-machine)), or bring over a single agent with `pantheon profile import` (see [Moving a single agent to another machine](../reference/faq.md#moving-a-single-profile-to-another-machine)). Note that an agent export excludes credentials by design, so an export alone is not a full backup — [`pantheon backup` vs `pantheon profile export`](../reference/faq.md#hermes-backup-vs-hermes-profile-export) explains which to use.
:::

---

## Prerequisites

For the POSIX source script, provide Git, curl, tar, and SHA-256 utilities.
Windows can bootstrap its pinned Git for Windows archive when Git is absent.
The script always downloads its verified uv pin; a uv already on your PATH is never used.

Current first-party installations run on **Python 3.14**. The broader
`>=3.11,<3.15` range in `pyproject.toml` lets older Python installations
run the updater before PM switches them to 3.14; it does not promise current
runtime support on 3.11–3.13. PM selects the managed tool versions from
`pm/lock.json`; it does not adopt arbitrary system Node versions as the
installed runtime.

Source builds can require a native compiler and platform development libraries.
The native desktop installs prebuilt; building it from source needs a Rust
toolchain (see `apps/desktop-gpui/README.md` in the repository).
Linux Chromium also requires system libraries supplied by the distribution.

On glibc Linux, the managed Node.js links `libatomic.so.1`, which minimal
Debian, Ubuntu and RHEL-family images do not ship. When the library is
missing, the installer and `pantheon update` install the distro package
(`libatomic1` on apt and zypper, `libatomic` on dnf/yum and apk, `gcc-libs`
on pacman). They run the package manager directly as root, or as
`sudo -n` otherwise. An interactive run asks for your sudo password once,
before installing dependencies. `--non-interactive` runs never prompt. If
the install cannot run, the error names the exact command for the package
manager it found.

:::tip Nix users
Nix is **no longer an explicitly supported install path** (best-effort only). If you already use Nix (on NixOS, macOS, or Linux), there's a dedicated setup path with a Nix flake, declarative NixOS module, and optional container mode. See the **[Nix & NixOS Setup](./nix-setup.md)** guide.
:::

---

## Manual / Developer Installation

For a source checkout, start with the
[PM developer workflow](../reference/package-management.md#developer-workflow).
It covers activation, daily commands, dependency refresh, and current bootstrap limits.
[Development Setup](../developer-guide/contributing.md#development-setup) covers the separate test environment and checks.

---

## Non-Sudo / System Service User Installs

Run the source installer as the intended service user. Its home, tool store,
configuration, and launcher must belong to that user.

1. As an administrator, install the source-build prerequisites and any Linux
   libraries Chromium needs (only if the service will browse locally).
2. As the service user, run the regular installer:

   ```bash
   curl -fsSL https://raw.githubusercontent.com/strnadchristopher/Pantheon/main/scripts/install.sh | HERMES_REPO_URL=https://github.com/strnadchristopher/Pantheon.git bash
   ```

3. Add the actual launcher directory to the service user's shell environment:

   ```bash
   export PATH="$HOME/.local/bin:$PATH"
   ```

4. Run `pantheon doctor` from that account. Use the installed wrapper, not a
   hardcoded `venv/bin/hermes` path.
5. For a Linux user service that must survive logout, enable lingering as an administrator:

   ```bash
   sudo loginctl enable-linger SERVICE_USER
   ```

The current source installer does not run Playwright's `--with-deps` step.
Apart from Node.js's `libatomic` (see Prerequisites), it does not install
system packages. PM manages tool binaries; the administrator supplies system
libraries. A service user without sudo gets the exact `libatomic` command to
ask an administrator to run. See
[Browser automation](../user-guide/features/browser.md) and
[Messaging Gateway](../user-guide/messaging/index.md).

---

## Troubleshooting

| Problem | Solution |
|---------|----------|
| `hermes: command not found` | Reload your shell (`source ~/.bashrc`) or check PATH |
| `API key not set` | Run `pantheon model` to configure your provider, or `pantheon config set OPENROUTER_API_KEY your_key` |
| Missing config after update | Run `pantheon config check` then `pantheon config migrate` |

For more diagnostics, run `pantheon doctor` — it will tell you exactly what's missing and how to fix it.

### Symlinked home directories and external storage

Hermes supports a symlinked `HERMES_HOME` and symlinked home subdirectories,
including `hooks`, `skills`, `sessions`, and `logs`. During home initialization,
existing directory links are preserved, and permissions on linked directories
(and descendants such as `logs/curator`) are left to their owner.

If a link target is missing, inaccessible, or not a directory, initialization
stops with a storage error naming the path and link target. Hermes does **not**
replace the link or create its missing target: doing so could write data onto
the local disk while an external or NAS volume is unmounted. Check the reported
link, restore the mount or correct its target, and verify access permissions
before retrying. For a deliberately new dotfiles target, create it yourself only
after confirming the intended storage is available.

`pantheon doctor` reports these failures as storage problems, not invalid YAML.
Keep your existing `config.yaml`; running `pantheon setup` is not the repair for an
unavailable directory. This is a directory-availability check, not a mount monitor:
an existing directory cannot establish that the intended volume is mounted.

## Install method auto-detection

The update owner depends on the running installation, not only its data home.
Source checkouts use the managed Git update path. Docker,
Nix, and Termux packages retain their package owner's update mechanism.
`pantheon doctor` reports installation provenance. See
[Updating & Uninstalling](./updating.md) before changing package-owned files.
