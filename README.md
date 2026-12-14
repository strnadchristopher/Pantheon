<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="apps/desktop-gpui/assets/brand/pantheon-wordmark-on-dark-master.png">
    <img src="apps/desktop-gpui/assets/brand/pantheon-wordmark-on-light-master.png" width="560" alt="Pantheon">
  </picture>
</h1>

**A desktop for what happens after you hit Send.**

Talking to an agent is a strange new thing to do with a computer. The window we do it in would look familiar to anyone who used instant messaging twenty years ago.

That window made sense when the thing you were waiting for was a reply. Ask an agent to fix a crash and it might spend the next half hour reading code, trying a patch and running tests. Halfway through, you remember the crash only happens on Windows.

You should be able to tell it that **right now**. You should also be able to see what it tried, leave it working, and come back to a pull request you can review.

Pantheon is an independently maintained fork of **[Hermes Agent](https://github.com/NousResearch/hermes-agent) by [Nous Research](https://nousresearch.com)**. Hermes provides the agent, its memory, skills, tools and gateway. We built a native desktop around the work it does, then went after the time and tokens lost along the way.

**[Install Pantheon](#install-pantheon)** · [See the measurements](#where-the-time-and-tokens-go) · [Read the source](apps/desktop-gpui/src) · [MIT license](LICENSE)

![A release checklist and editable notes inside a Pantheon conversation, with the branch and changed files above the composer](assets/pantheon/launch-review.webp)

<sub>Launch review in the native desktop. The notes and checklist are interactive in the app. This capture uses synthetic data from the acceptance suite. Features described here may reach beta before the stable release.</sub>

## While the agent works

**Change course without starting over.** While the agent works, Send becomes **Steer**. Give it the Windows detail now, or press **Alt+Enter** to queue a separate request for later. Stop is still there when you actually want to stop.

**Keep the evidence close.** Every tool call is one plain line in the transcript, like “Reading logs on archie”. Click it to see the command and its output right there. Thinking folds into one line, or turn on **Expand thinking** in Settings to read it in full. While a turn runs, the composer’s top edge shows its progress, and each subagent sits above the composer showing what it’s doing now. Click one to open its session.

**Work in parallel.** Put the crash investigation beside the session writing the regression test. Each tile keeps its own draft. Open the changes panel to read the diff while the agent is still working.

**Talk it through.** With [GPT Live](speech/voice/live.py) configured, you can interrupt a spoken answer and keep talking while your agent works. The voice session hands tasks to the agent in the conversation you already have open.

**Come back to a project.** Give a project its folders and instructions. Its board separates work in progress from cards that need you and pull requests ready for review. Open a linked card to get back to the conversation behind it.

## A spinner can’t tell you a build is stuck

Pantheon uses tool calls, process heartbeats and output to distinguish **Working**, **Waiting**, **Idle** and **Stalled**. The desktop and terminal share that record. If a turn promises more work but leaves nothing running, a watcher can nudge it once. If it stays stuck, you can see that too.

Long jobs leave things behind. **Janitor** checks whether a worktree is clean and its commits will stay reachable before reclaiming it. It can also clear ignored, rebuildable output from idle checkouts. Run `hermes cleanup` to preview the decisions or `hermes cleanup --audit` to see what it removed.

## Where the time and tokens go

A tool call costs more than the command itself. The model reads instructions, decides what to do, waits for a result and reads that result back. Repeat that loop across a long task and small costs add up.

Pantheon cut the default persona from **8.5 KB to 4.4 KB**. Skills load when they apply. Rules that a test can enforce live in tests instead of taking up space in every conversation. Project instructions go into the session when they change, rather than on every follow-up.

We tested the prompt changes on nine tasks, twice each, using Claude Opus 5.5 with the same effort and tools. The tasks included debugging, reviewing code for planted bugs and making a Git commit.

| | Before | After | Change |
|---|---|---|---|
| Tasks passed | 18 / 18 | 18 / 18 | same |
| Cached input tokens read | 2.22 M | 1.88 M | **−15%** |
| Output tokens | 20.7 k | 18.5 k | **−11%** |
| Tool calls | 66 | 60 | **−9%** |
| Cost (API-equivalent) | $3.32 | $2.94 | **−11%** |

Both versions passed all 18 runs. This compares two Pantheon prompt configurations, not a head-to-head test against current upstream Hermes. The cost is an API-equivalent estimate.

**On Linux**, Pantheon can wake up as soon as a terminal process exits. Median time to notice completion fell from **407 ms to 307 ms** in the fork’s benchmark. The command takes the same time to run. The agent can start its next step sooner.

**On the desktop**, Rust and GPUI replace the Electron client. The transcript renders the rows in view. When your session list hasn’t changed, the gateway can say so without sending it all over again. The [native client](apps/desktop-gpui/README.md) and [performance harness](apps/desktop-gpui/scripts/perf_bench.py) are in this repository.

## An agent you can make your own

**Talk like me** learns writing preferences from words you typed. You can inspect the rules with `hermes talk-like-me view`, turn learning off in Settings or clear the rules with `hermes talk-like-me reset`.

The [Hermes foundation](#the-hermes-foundation) is still here. Keep your profiles, use your preferred model and reach the same gateway from the terminal or a messaging app.

## Install Pantheon

### Desktop

Use **[this fork's Releases page](https://github.com/strnadchristopher/Pantheon/releases/latest)**, not the upstream Hermes download, to get the fork desktop. Release filenames and executable names may still say **Hermes**. Each release carries an installer script that verifies the archive's size and SHA-256 and installs without root or administrator rights.

- **Linux x64:**

  ```bash
  curl -fsSL https://github.com/strnadchristopher/Pantheon/releases/latest/download/install-gpui.sh | bash
  ```

  It installs to `~/.local/share/pantheon-gpui` and adds a desktop entry and `~/.local/bin/pantheon-gpui`.
- **Windows x64:** download `install-gpui.ps1` from the release and run it with `powershell.exe -NoProfile -ExecutionPolicy Bypass -File install-gpui.ps1`. The Start menu entry is **Pantheon**.
- With the CLI installed, `hermes desktop` (or `hermes gui`) launches the installed desktop.

Details, file layout and update behavior: [native release notes](apps/desktop-gpui/packaging/README.md).

**Rollback:** installs keep the previous build beside the current one (`previous` and `current` under the install root). If an update causes trouble, quit Pantheon and switch back: on Windows re-run the bootstrap with `-Rollback`; on Linux point the `current` symlink at the `previous` release. Do not delete your user data to roll back. Back up configuration and state before changing backend versions; keeping an old app binary is not a guarantee that every future data migration is reversible.

### CLI and compatibility

**The CLI is still `hermes`; the data directory is still `~/.hermes`.** Pantheon is a product name, not a command or data-directory migration. Existing profiles, skills, and configuration keep their established locations. A separately managed backend controls which fork features are available; installing a desktop client alone does not upgrade that backend.

For a source installation of this fork on Linux, macOS, or WSL2, inspect the installer in this checkout, then run:

```bash
git clone https://github.com/strnadchristopher/Pantheon.git pantheon
cd pantheon
HERMES_REPO_URL=https://github.com/strnadchristopher/Pantheon.git bash scripts/install.sh
hermes setup
hermes
```

This uses the installer's explicit repository override. Review installer prompts and existing-install choices before proceeding. For development rather than installation, use the [PM developer workflow](website/docs/reference/package-management.md#developer-workflow) and [contributor setup](CONTRIBUTING.md#development-setup).

## The Hermes foundation

Pantheon inherits Hermes' core workflows:

- **Tools and model choice:** terminal, web research, file operations, browser automation, and extensible toolsets. Choose a provider with `hermes model`.
- **Skills and memory:** reusable procedures, persistent preferences, and searchable past conversations.
- **Messaging and schedules:** use the same agent through the gateway and run recurring tasks with cron.
- **Extensions:** MCP servers, plugins, and isolated subagents.
- **Bundled GenUI:** interactive reply blocks from [Hermes GenUI](https://github.com/sagarmainkar/hermes-genui), by **Sagar Mainkar**. See its [credits, pinned revision, and compatibility notes](plugins/hermes-genui/FORK.md).

### Everyday commands

```bash
hermes                # interactive terminal UI
hermes setup          # configuration wizard
hermes model          # choose provider and model
hermes tools          # enable or disable tools
hermes doctor         # diagnose installation issues
hermes gateway setup  # configure messaging platforms
hermes gateway start  # start the configured gateway
```

In a conversation, use `/new` for a fresh session, `/model` to change models, `/compress` to compact context, and `/help` for the current command list. Use `Ctrl+C` in the CLI or `/stop` in messaging to interrupt work.

For the shared agent and CLI, see the [Hermes documentation](https://hermes-agent.nousresearch.com/docs/). For Pantheon desktop issues, use [this fork’s tracker](https://github.com/strnadchristopher/Pantheon/issues).

## Credits

**Nous Research created Hermes Agent.** We owe its authors and contributors the learning loop and agent infrastructure that made Pantheon possible. Pantheon is maintained independently and is not an official Nous Research release.

See [runtime independence and migration notes](INDEPENDENCE.md), [third-party notices](NOTICES) and [artwork credits](assets/pantheon/README.md).

**Google OAuth:** Forks and redistributions need their own Google Cloud OAuth client; they must not reuse Nous Research's Client ID. Connect with Gemini also requires Google's approval for that client.

## License

Pantheon is released under the **MIT License**, the same license as Hermes Agent. See [LICENSE](LICENSE).

- **Upstream copyright is kept.** Nous Research's copyright and permission notice stay intact in `LICENSE`, as MIT requires for copies and substantial portions.
- **Third-party notices are kept.** Bundled [Hermes GenUI](plugins/hermes-genui/LICENSE) is MIT, © Sagar Mainkar. The native desktop's tiling code has its own [license notice](apps/desktop-gpui/TILING-LICENSE). Rust and npm dependencies keep their own licenses through their lockfiles.
- **Names.** "Hermes" and "Nous Research" identify the upstream project. Pantheon is independent and isn't endorsed by Nous Research. Commands and paths still say `hermes` only for compatibility.
- **Art.** The paintings in `assets/pantheon/` were generated for this project. The title lettering uses Cinzel and Cormorant Garamond, both under the SIL Open Font License.