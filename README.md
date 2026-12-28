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

Get the desktop client from the [Pantheon Releases page](https://github.com/strnadchristopher/Pantheon/releases/latest). The installers verify the archive and install without administrator rights. Release assets and executable names may still say Hermes.

**Linux x64** (glibc 2.35 or later)

```bash
curl -fsSL https://github.com/strnadchristopher/Pantheon/releases/latest/download/install-gpui.sh | bash
```

Open **Pantheon** from your application menu or run `~/.local/bin/pantheon-gpui`. Desktop routine notifications use `notify-send` and the desktop notification service. Audio and video duration and thumbnails use FFmpeg when it is installed.

**Windows x64**

Download `install-gpui.ps1` from the release and run:

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File install-gpui.ps1
```

Open **Pantheon** from the Start menu. With the CLI installed, `hermes desktop` also launches the native client. See the [desktop packaging guide](apps/desktop-gpui/packaging/README.md) for update and rollback instructions.

### Gateway and CLI

The command is still `hermes` and the data directory is still `~/.hermes`. Existing Hermes profiles, skills, memory, and configuration keep their established locations. A separately managed gateway determines which features connected clients can use.

For a source installation on Linux, macOS, or WSL2, review the installer and run:

```bash
git clone https://github.com/strnadchristopher/Pantheon.git pantheon
cd pantheon
HERMES_REPO_URL=https://github.com/strnadchristopher/Pantheon.git bash scripts/install.sh
hermes setup
hermes
```

Use `hermes model` to select a provider and `hermes gateway setup` to configure messaging platforms. See the [Hermes documentation](https://hermes-agent.nousresearch.com/docs/) for the shared agent and CLI.

## Develop Pantheon

Start from `beta` in a worktree and run `scripts/quick-check` before opening a pull request. For desktop changes, use the [native build and fixture workflow](apps/desktop-gpui/README.md). It can compile and run the UI journeys on a build host. The [contributor guide](CONTRIBUTING.md#development-setup) covers the Python and shared development setup, and the [package-management guide](website/docs/reference/package-management.md#developer-workflow) covers source installations and upgrades.

## Credits and license

Nous Research created [Hermes Agent](https://github.com/NousResearch/hermes-agent) and the agent infrastructure Pantheon builds on. Pantheon develops its own gateway, desktop, and release channel independently. Bundled Hermes GenUI is by [Sagar Mainkar](plugins/hermes-genui/FORK.md).

Pantheon is [MIT licensed](LICENSE). See [third-party notices](NOTICES), the [native tiling license](apps/desktop-gpui/TILING-LICENSE), and the [artwork credits](assets/pantheon/README.md).

See [runtime independence and migration notes](INDEPENDENCE.md) for redistributing the fork. Forks and redistributions must register their own Google Cloud OAuth client. Connect with Gemini requires Google's approval for that client.
