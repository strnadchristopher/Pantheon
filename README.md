<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="apps/desktop-gpui/assets/brand/pantheon-wordmark-on-dark-master.png">
    <img src="apps/desktop-gpui/assets/brand/pantheon-wordmark-on-light-master.png" width="560" alt="Pantheon">
  </picture>
</h1>

<p align="center"><b>Run a team of AI agents from one fast, native desktop app.</b></p>

<p align="center">
  <a href="#install-pantheon">Install</a> ·
  <a href="#how-it-works">How it works</a> ·
  <a href="#the-numbers">The numbers</a> ·
  <a href="#hermes-plugins">Plugins</a> ·
  <a href="https://ko-fi.com/strnadchristopher">Support on Ko-fi</a>
</p>

![The main agent, Juno, reporting on two projects, with a pane of questions and pull requests that need an answer](assets/pantheon/desktop-home.webp)

Tell one agent what you want. It hands the work to a manager for each project, and the manager starts a separate agent for each task. You see what is running, what is finished and what needs an answer from you.

- **Light.** The desktop is written in Rust on [GPUI](https://www.gpui.rs/), the UI framework behind the Zed editor. There is no browser inside. It is ready in half a second and uses about a fifth of the memory of the Electron app it replaces. [See the numbers](#the-numbers).
- **Simple.** One sidebar, one conversation, one board. If a control doesn't help you direct the work, it isn't on screen.
- **Compatible.** Pantheon is a fork of [Hermes Agent](https://github.com/NousResearch/hermes-agent) and runs its backend plugins. In a random sample of 300 from the plugin catalog, 242 registered the same tools, hooks and commands in both. [See the limits](#hermes-plugins).

Bring your own model: Pantheon connects to Anthropic, OpenAI, OpenRouter, Ollama, LM Studio and about 30 other providers. It is free and MIT licensed.

## How it works

```mermaid
flowchart TD
    You([You]) --> Main["<b>Main agent</b><br/>carries the name you give it"]
    Main --> PM1["<b>Project Manager</b><br/>your game"]
    Main --> PM2["<b>Project Manager</b><br/>your website"]
    Main --> Sub["<b>Subagent</b><br/>work outside any project"]
    PM1 --> T1["<b>Agent thread</b><br/>fix the level loader"]
    PM1 --> T2["<b>Agent thread</b><br/>add the audio cue"]
    PM2 --> T3["<b>Agent thread</b><br/>rewrite the pricing page"]
```

| | What it does | When you talk to it |
| --- | --- | --- |
| **Main agent** | Knows every project. Passes work to the right Project Manager and tells you when something changes or needs you. | Most of the time. Start here. |
| **Project Manager** | One lasting conversation per project, next to the project's board. Keeps your standing instructions, starts threads and reports back. | To plan, or to go deep on one project. |
| **Agent thread** | One agent on one task, with its own conversation and tools. | To steer that task, answer its question or read what it did. |

Each level is an ordinary chat, so you can open any of them and type. Skip the hierarchy whenever you like: **New chat** gives you a plain conversation with an agent.

### Your main agent

This is the view we recommend living in. It carries your agent's own name, or **Main Agent** until you choose one. Ask for something in plain words, such as "have the game's manager find the hitch in the level loader and send me the test results". It goes to that project, and the answer comes back to the same conversation.

The pane beside the chat lists what needs you across every project: questions, approvals, pull requests ready to merge and finished work.

### The board

![A Project Manager's conversation beside its board, with tasks under Needs You, In Progress and PR Open](assets/pantheon/desktop-board.webp)

Every project has a board with six columns: **To Do**, **Triage**, **In Progress**, **Needs You**, **PR Open** and **Done**. Cards move as agents work. A card is a thread, so opening it opens the conversation. When a thread opens a pull request on GitHub, its card moves to PR Open, and you can review and merge it from there.

### The sidebar

<img src="assets/pantheon/desktop-sidebar.webp" width="340" align="right" alt="The sidebar: New chat, search, the main agent, Jobs, Artifacts, Projects, then chats grouped by what they need">

The sidebar follows the same order as the work, from top to bottom:

1. **New chat** and **search**, for a plain conversation or to find an old one.
2. **Your main agent**, by name. This is the way back to the one conversation that covers everything.
3. **Jobs** for work that runs on a schedule and **Artifacts** for the files your agents made.
4. **Projects**. Open one to get its Project Manager and board side by side. A dot marks a board with news.
5. **Your chats**, grouped into **Needs You**, **In Progress** and **Done**, or by project if you prefer. Each row shows its project, its agent and the latest step. Any section folds away.

The layout buttons and settings sit along the edge, and the sidebar hides when you want the whole window.

<br clear="right">

## More than a chat window

![An agent thread tracing a slow level load, with the measurements in a table](assets/pantheon/desktop-thread.webp)

- **Watch the work.** Each tool step is in the transcript. Open one for the command and its output.
- **Follow a name.** Every agent has a name and its own avatar. Click a name in any chat to open that agent's thread, or rest on it to see what the agent is doing.
- **Steer mid-task.** Send a message while an agent is working and it adjusts. You don't have to stop it.
- **Tile your chats.** Put several conversations side by side in a grid, columns or two tiling layouts.
- **Schedule jobs.** Run one every morning or every hour. See the last result and the next run, and pause or run it now.
- **Talk to it.** Start Live voice from the composer and keep talking while the agent works.
- **Keep the agent where your files are.** The gateway does the work and the app is a window onto it. Run both on one machine, or connect to a gateway on another.
- **Reach it from chat apps.** The gateway also speaks Telegram, Discord, Slack, Signal, WhatsApp, Matrix, email and more.

## The numbers

The same release of Pantheon shipped as both an Electron app and the GPUI app, so we could compare them directly.

| | GPUI (Rust) | Electron |
| --- | ---: | ---: |
| Launch until the window has settled | **0.50 s** | 2.58 s |
| Memory at rest, all app processes | **89 MB** | 451 MB |
| Idle CPU, share of one core | 0.63% | 0.83% |
| Video memory | 102 MB | **52 MB** |
| Download, Linux x64 | **18.5 MB** | 158 MB |
| Unpacked, Linux x64 | **56 MB** | 366 MB |

Idle CPU is close to a tie, and the GPUI app uses more video memory.

**How we measured.** Release `20261211.0715-08997eec179b` of both apps, on a Ryzen 9 5900X with 32 GB of RAM and a Radeon RX 6950 XT, running CachyOS. Both connected to the same local gateway with 60 short chats, in a 1280x860 window on a headless display. The table shows the median of five launches each, taken in alternating order after one unmeasured launch, so these are warm starts. Another job loaded the machine during the second round. Memory is proportional set size after 15 idle seconds, and CPU is averaged over the next 30. The gateway runs separately and is not counted for either app.

To repeat it, use [`run-desktop-compare`](apps/desktop-gpui/scripts/run-desktop-compare).

## Hermes plugins

Pantheon runs Hermes backend plugins: tools, hooks, slash commands, skills, chat platforms, model providers and memory providers. We tested that by loading 300 plugins, picked at random from the 2,970 in the catalog, into Pantheon and into Hermes Agent 1.1.2.

| Result | Plugins |
| --- | ---: |
| Registered the same things in both | 242 |
| Loaded in both, but registered nothing the test can see | 29 |
| Loaded in neither, mostly because a Python package or the plugin's entry file was missing | 23 |
| Could not be downloaded | 5 |
| Killed during the Pantheon run, then registered the same things in both when rerun alone | 1 |

We also called every tool those plugins added, 714 in all. 707 gave matching answers, and the other 7 gave a different answer each time even on the same side. Most answers were errors, because the test has no accounts, keys or network. 169 were real results. We fired the plugins' hooks too. 162 of 164 answered the same, one gives a new answer every time, and one describes the source folder it runs in, which differs between the two. So this shows that plugins behave the same in both, not that every plugin does its job.

**What doesn't carry over**

- **Desktop interfaces written in JavaScript, React or HTML.** The app has no browser to run them. 88 of the 300 plugins include one. Their backend parts can still load.
- **The newest Hermes plugin calls.** Pantheon has 51 of the 54 hook names and 32 of the 41 registration methods in Hermes 1.1.2. A plugin that needs a missing one may not work.

A plugin can draw its own native pages, panes and settings from Python, with no desktop rebuild. See the [plugin guide](apps/desktop-gpui/PLUGINS.md). To repeat the test, run [`scripts/bench/plugin_compat.py`](scripts/bench/plugin_compat.py) with `--sample 300 --seed 20261228`.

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

Open a new terminal and run `pantheon`.

### After installing

| To | Do this |
|---|---|
| Change the model or provider | `pantheon model` |
| Run setup again | `pantheon setup` |
| Update the app | Use the update prompt in the app |
| Update Hermes | `pantheon update` |
| Repair the app | Run the install command again |
| Fix a problem | `pantheon doctor` |

The command is `pantheon` and your data lives in `~/.hermes` (`%LOCALAPPDATA%\hermes` on Windows). Some file names still say Hermes. Desktop notifications use `notify-send`, and media previews use FFmpeg when it is installed. The [packaging guide](apps/desktop-gpui/packaging/README.md) covers rollback, and the [Hermes documentation](https://hermes-agent.nousresearch.com/docs/) covers the shared agent and CLI.

## Support Pantheon

Pantheon is built by one person. If it saves you time, you can [buy me a coffee on Ko-fi](https://ko-fi.com/strnadchristopher). A star helps other people find it.

## Develop Pantheon

Start from `beta` in a worktree and run `scripts/quick-check` before opening a pull request. For desktop changes, use the [native build and fixture workflow](apps/desktop-gpui/README.md). It can compile and run the UI journeys on a build host. The [contributor guide](CONTRIBUTING.md#development-setup) covers the Python and shared development setup, and the [package-management guide](website/docs/reference/package-management.md#developer-workflow) covers source installations and upgrades.

## Credits and license

Nous Research created [Hermes Agent](https://github.com/NousResearch/hermes-agent) and the agent infrastructure Pantheon builds on. Pantheon develops its own gateway, desktop, and release channel independently. Bundled Hermes GenUI is by [Sagar Mainkar](plugins/hermes-genui/FORK.md).

Pantheon is [MIT licensed](LICENSE). See [third-party notices](NOTICES), the [native tiling license](apps/desktop-gpui/TILING-LICENSE), and the [artwork credits](assets/pantheon/README.md).

See [runtime independence and migration notes](INDEPENDENCE.md) for redistributing the fork. Forks and redistributions must register their own Google Cloud OAuth client. Connect with Gemini requires Google's approval for that client.
