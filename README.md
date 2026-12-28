<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="apps/desktop-gpui/assets/brand/pantheon-wordmark-on-dark-master.png">
    <img src="apps/desktop-gpui/assets/brand/pantheon-wordmark-on-light-master.png" width="560" alt="Pantheon">
  </picture>
</h1>

**Build with your AI agent. See what it's doing, steer it while it works, and pick up where you left off.**

Pantheon is an independent fork of Hermes Agent. It brings the agent, its projects, and the evidence of its work into one workspace. Run the gateway where your files and tools live. Open the same conversations from the native desktop, the terminal, or the companion iPhone app.

**[Install Pantheon](#install-pantheon)** · [Develop Pantheon](#develop-pantheon) · [Benchmarks](#a-faster-lighter-desktop)

## Our mission: simplicity

Simplicity is Pantheon's north star. We trim the fat, silence the noise, and let the models handle the annoying state problems for you. The frontend runs lean. Most of all, the agent gets the job done and never leaves you hanging.

## Work from a project

Give a project its folders and instructions. Its **Project Manager** keeps a continuing conversation about what you're building. Open the project to see that conversation beside its board. The board shows queued tasks, what is in progress, what needs you, and pull requests ready to review. Open a card to read the underlying conversation and steer the work.

**Oracle** is the place to start when a request spans projects or you want to know what needs your attention. It can hand work to a Project Manager and hear back as the work changes. For work outside a project, Oracle can delegate to a **subagent**. Each subagent is a separate agent session you can open and talk to. Oracle keeps the outcome and links back to the work.

If you're building a game, ask Oracle to have the game's manager investigate a hitch in the level loader, check a new audio cue, and report back with the test results. You can open each thread and give feedback while the other work continues. If you're working on Pantheon itself, use the same board for the gateway fix, the desktop regression, and the pull request. Put the chat and the changes beside each other to review the patch while the agent runs its checks.

![A launch review in the native Pantheon desktop with a checklist, notes, and changed files](assets/pantheon/launch-review.webp)

## Stay in the work

- **See progress as it happens.** Chat rows show the latest action or message. The transcript records tool steps and their results. Open a step for the command and output, and use the changes and artifacts panes to inspect what it produced.
- **Keep a shared set of active chats.** Open a chat on one device and it appears in Active on the others. Closing it removes it from Active. A running turn can finish in the background.
- **Run recurring work.** Open Routines to see each schedule, the next run, and the last outcome. Check what failed or needs a decision, run a routine now, pause it, or edit its schedule.
- **Talk while the agent works.** Start Live voice from the composer. The gateway chooses a usable configured provider. Voice can hand work to the agent in the open conversation, and you can keep talking while that work runs. Provider preference lives in Settings → Voice.
- **Use your phone as a control surface.** Connect the iPhone companion to the gateway to open conversations, send follow-ups, and manage routines while you're away from the desktop.

## A faster, lighter desktop

Pantheon ships a native Rust client built with GPUI. Its native binary replaces the fork's previous Chromium-based Electron bundle. The app keeps drafts and rendering local. The gateway sends incremental events and compact transcript updates so reopening a long chat takes less data and time.

The repository benchmarks cover startup, opening and reopening chats, and traffic across a session with tools and a reconnect. See the [native timing benchmark](apps/desktop-gpui/scripts/run-kpi-bench) and the [wire benchmark](apps/desktop-gpui/tests/wire_bytes_bench.rs).

## Install Pantheon

You need about 3 GB of disk space and one model provider: an API key, a supported subscription, or a local OpenAI-compatible server. No administrator rights are needed once the prerequisites are present.

### Linux x64

Needs glibc 2.35 or later (Ubuntu 22.04, Debian 12, Fedora 36, or newer) and a graphical desktop.

1. Install the prerequisites. On Debian or Ubuntu:

   ```bash
   sudo apt-get install -y curl git python3
   ```

2. Install Pantheon. This installs the desktop app, then Hermes (the agent it runs on), then asks you to choose a model provider:

   ```bash
   curl -fsSL https://github.com/strnadchristopher/Pantheon/releases/latest/download/install-gpui.sh | bash
   ```

3. Open **Pantheon** from your application menu, or run `~/.local/bin/pantheon-gpui`. Type a message and press Enter.

If you already have Hermes, the installer keeps it and adds only the app. Set `PANTHEON_APP_ONLY=1` to skip Hermes, for example when you connect to a gateway on another machine.

### Windows x64

In PowerShell, install Hermes and choose a provider, then install the app:

```powershell
$env:HERMES_REPO_URL = 'https://github.com/strnadchristopher/Pantheon.git'
irm https://raw.githubusercontent.com/strnadchristopher/Pantheon/main/scripts/install.ps1 | iex
irm https://github.com/strnadchristopher/Pantheon/releases/latest/download/install-gpui.ps1 -OutFile install-gpui.ps1
powershell.exe -NoProfile -ExecutionPolicy Bypass -File install-gpui.ps1
```

Open **Pantheon** from the Start menu.

### macOS, WSL2, and servers

There is no packaged macOS app. The gateway and command line run on macOS, WSL2, and headless Linux:

```bash
curl -fsSL https://raw.githubusercontent.com/strnadchristopher/Pantheon/main/scripts/install.sh | HERMES_REPO_URL=https://github.com/strnadchristopher/Pantheon.git bash
```

Open a new terminal and run `hermes`.

### After installing

| To | Do this |
|---|---|
| Change the model or provider | `hermes model` |
| Run setup again | `hermes setup` |
| Update the app | Use the update prompt in the app |
| Update Hermes | `hermes update` |
| Repair the app | Run the install command again |
| Fix a problem | `hermes doctor` |

The command is `hermes` and your data lives in `~/.hermes` (`%LOCALAPPDATA%\hermes` on Windows). Some file names still say Hermes. Desktop notifications use `notify-send`, and media previews use FFmpeg when it is installed. The [packaging guide](apps/desktop-gpui/packaging/README.md) covers rollback, and the [Hermes documentation](https://hermes-agent.nousresearch.com/docs/) covers the shared agent and CLI.

## Develop Pantheon

Start from `beta` in a worktree and run `scripts/quick-check` before opening a pull request. For desktop changes, use the [native build and fixture workflow](apps/desktop-gpui/README.md). It can compile and run the UI journeys on a build host. The [contributor guide](CONTRIBUTING.md#development-setup) covers the Python and shared development setup, and the [package-management guide](website/docs/reference/package-management.md#developer-workflow) covers source installations and upgrades.

## Credits and license

Nous Research created [Hermes Agent](https://github.com/NousResearch/hermes-agent) and the agent infrastructure Pantheon builds on. Pantheon develops its own gateway, desktop, and release channel independently. Bundled Hermes GenUI is by [Sagar Mainkar](plugins/hermes-genui/FORK.md).

Pantheon is [MIT licensed](LICENSE). See [third-party notices](NOTICES), the [native tiling license](apps/desktop-gpui/TILING-LICENSE), and the [artwork credits](assets/pantheon/README.md).

See [runtime independence and migration notes](INDEPENDENCE.md) for redistributing the fork. Forks and redistributions must register their own Google Cloud OAuth client. Connect with Gemini requires Google's approval for that client.
