<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="apps/desktop-gpui/assets/brand/pantheon-wordmark-on-dark-master.png">
    <img src="apps/desktop-gpui/assets/brand/pantheon-wordmark-on-light-master.png" width="560" alt="Pantheon">
  </picture>
</h1>

**An agent platform built for long-running work: less data on the wire, faster sessions and a leaner agent loop.**

Pantheon started as a fork of **[Hermes Agent](https://github.com/NousResearch/hermes-agent) by [Nous Research](https://nousresearch.com)**. It's now developed as its own platform. We run our own gateway, session store, model discovery and release channel. We also ship a native Rust desktop, so the client and backend can be designed together and measured end to end.

**[Install Pantheon](#install-pantheon)** · [How we measured](#how-we-measured) · [Read the source](apps/desktop-gpui/src) · [MIT license](LICENSE)

## By the numbers

Pantheon compared with the previous release, both on the same hardware and workload:

| | Before | Pantheon | Change |
|---|---:|---:|---:|
| **Desktop ↔ gateway traffic** (TCP bytes, full benchmark workflow) | 3.06 MB | 37.9 KB | **−98.8%** |
| Same traffic, transport compression off | 3.06 MB | 420 KB | **−86.6%** |
| **Open a small chat** (22 messages, click → painted) | 256 ms | 49 ms | **−81%** |
| Open a very large chat (1,800 messages, click → painted) | 254 ms | 52 ms | **−80%** |
| Reopen a very large chat (1,800 messages, click → settled) | 247 ms | 39 ms | **−84%** |
| Gateway `session.resume`, very large chat (warm) | 224 ms | 32 ms | **−86%** |
| Gateway `session.list` (64 chats, warm) | 39.2 ms | 10.9 ms | **−72%** |
| **Cold start → sessions listed** | 657 ms | 118 ms | **−82%** |
| **Cold first terminal call** (Linux, shipped Python) | 1,022 ms | 433 ms | **−58%** |
| Warm short terminal command (Linux, median) | 19.3 ms | 7.2 ms | **−63%** |
| Agent notices a finished terminal command (Linux, median) | 407 ms | 279 ms | **−31%** |
| **4× delegated subagents in one turn** (200 ms work each) | 1,062 ms | 376 ms | **−65%** |
| **Streaming read-only tool prefetch** (4× 250 ms tools, post-stream wait) | 270 ms | 112 ms | **−58%** |
| Subagent spawn → first API request (cold, stubbed provider) | 28.0 ms | 19.6 ms | **−30%** |
| Re-reading a 40 KB skill after a resume | 42.4 KB | 366 B | **−99%** |
| Session-DB commits per 8-tool parallel batch | 8 | 1 | **−88%** |
| Warm release CI run (median) | 281 s | 172 s | **−39%** |

Scrolling, typing and tab switching already took a frame or less, so they're unchanged. Frame captures of seven surfaces were byte-identical before and after (`0` differing pixels across all seven surfaces), which means the speed came without visual changes.

### Where the bytes went

The desktop and gateway used to resend whole transcripts, full session lists and the CLI's tool inventory whenever a chat opened or reconnected. Now:

- **Resumes send compact wire v2 projections.** Transcript rows and artifact panels are encoded into compact tables (`compact-wire-v2`), cached on the gateway by fingerprint and spliced directly as pre-encoded JSON. A benchmark check confirms each compact resume produces the exact same rows, artifacts and todo state as a full one.
- **Unchanged lists aren't resent.** Session, project, model and activity endpoints carry ETags or change tokens, so the gateway answers "not modified" when nothing changed.
- **Remote sockets are compressed; loopback skips zlib.** Remote WebSockets run a stateful deflate stream (with gzipped JSON HTTP replies), while local desktop attaches connect natively from Rust over `gateway.sock` and uncompressed loopback WebSockets with `TCP_NODELAY` — cutting both cold start and large-chat resume latency. Older clients still work, and the gateway can refuse compression with `dashboard.ws_wire_compression: false`.

The biggest wire phases were opening chats (940 KB → 9.0 KB), a streamed turn with a tool call (885 KB → 14.9 KB), 30 s idle polling (12.7 KB → 955 B) and reconnecting three tabs (1.06 MB → 6.1 KB).

**Keep the evidence close.** Every tool call is one plain line in the transcript, like “Reading logs on archie”. Click it to see the command and its output right there. Thinking folds into one line, or turn on **Expand thinking** in Settings to read it in full. While a turn runs, the composer’s top edge shows its progress, and each subagent sits above the composer showing what it’s doing now. Click one to open its session.

### Where the agent's time goes

Every tool call costs more than the command itself. The model reads its instructions, decides, waits and reads the result back. Pantheon trims each part of that loop:

- **A smaller standing prompt.** The default persona went from **8.5 KB to 4.4 KB**, and agent-facing docs from about **161 KB to 15 KB**. Skills load when they apply. Rules that a test can enforce live in tests, not in every conversation. Project instructions are sent when they change, not on every follow-up.
- **No repeated skill loads after a resume.** A skill the model can still see comes back as a short stub instead of the full text.
- **Quicker hand-back from the terminal.** On Linux the agent wakes via `pidfd` (including a direct `SYS_pidfd_open` fallback on shipped Python 3.11 runtimes without `os.pidfd_open`) as soon as a process exits instead of waiting for the next poll.
- **Parallel subagents and streaming read-only tool prefetch.** Multiple `delegate_task` calls in one turn execute concurrently instead of serially, and pure read-only tool calls (`read_file`, `search_files`, `session_search`, `skills_list`, `web_search`, `web_extract`) start executing while later tool calls in the same LLM response are still streaming (with a prefix-purity barrier before any mutating tool and fail-closed hook guards).
- **Leaner hot paths and fewer database commits.** One database commit per parallel tool batch, single-transaction token/prompt writes, and zero-copy read-only config snapshots cut per-turn overhead across the agent loop and subagent spawn.

We tested the prompt changes on nine tasks, twice each, using Claude Opus 5.5 with the same effort and tools. The tasks included debugging, reviewing code for planted bugs and making a Git commit.

| | Before | After | Change |
|---|---|---|---|
| Tasks passed | 18 / 18 | 18 / 18 | same |
| Cached input tokens read | 2.22 M | 1.88 M | **−15%** |
| Output tokens | 20.7 k | 18.5 k | **−11%** |
| Tool calls | 66 | 60 | **−9%** |
| Cost (API-equivalent) | $3.32 | $2.94 | **−11%** |

Fewer tool calls mean fewer model round trips, and round trips are most of an agent's wall-clock time. The sample is small, and the cost is an API-equivalent estimate.

### How we measured

- **Wire bytes:** the real desktop transport against a real gateway, through a byte-counting TCP proxy. The isolated home holds 120 chats plus archived and cron sessions. The six-phase workflow covers startup, paging, opening chats, a streamed turn, 30 s idle and reconnecting. "Before" runs the previous client and gateway from the same bench source: [`wire_bytes_bench.rs`](apps/desktop-gpui/tests/wire_bytes_bench.rs).
- **Desktop & gateway timings:** the real native Rust client under headless Gamescope, input to painted frame, medians of interleaved runs per build (`KPI_RUNS=5 KPI_SHOTS=1`): [`run-kpi-bench`](apps/desktop-gpui/scripts/run-kpi-bench), [`kpi_bench.py`](apps/desktop-gpui/scripts/kpi_bench.py) and [`perf_bench.py`](apps/desktop-gpui/scripts/perf_bench.py). The `session.list` row compares against the pre-batching gateway on the same hardware and fixture.
- **Terminal completion:** [`tools/bench_agent_speed/terminal_latency.py`](tools/bench_agent_speed/terminal_latency.py) (`--rounds 8`), comparing Linux `pidfd` wakeup against `--force-poll` (the prior fallback on shipped Python 3.11).
- **Subagent spawn, parallel delegation & streaming tool prefetch:** [`scripts/bench_subagent_spawn.py`](scripts/bench_subagent_spawn.py) (`--runs 10 --mode both`) for cold/warm spawn latency; 4× 200 ms synchronous `delegate_task` calls in a single turn for parallel delegation; and 4× 250 ms `read_file` calls streamed at 150 ms/call over loopback SSE (with built-in `post_tool_call` hooks active) for streaming read-only tool prefetch.
- **CI:** real `fork-release.yml` runs on GitHub Actions; the baseline is the median of 8 warm runs.

These are results on our fixtures and hardware, not a promise for every model, machine or task.

## Built for the work, not the reply

Ask an agent to fix a crash and it might spend the next half hour reading code, trying patches and running tests. Pantheon's desktop is built around that half hour.

**Keep the evidence close.** Praxis sits above the composer. Collapse it to a single line when you want the space back. While a turn runs, the composer's top edge flows with color, so you can tell it's working without a guessed percentage. The transcript tells you what happened in plain language. Open a step to inspect the command and its output. Artifacts list newest first, with thumbnails for images and video, and videos play right in the panel.

**Work in parallel.** Put the crash investigation beside the session writing the regression test. Each tile keeps its own draft. Open the changes panel to read the diff while the agent is still working.

**Hand work off and hear back.** Ask **Oracle**, your Home chat, to take care of something outside a project and it dispatches a **Thrall**, a separate agent session for that task. One activity item counts the live Thralls. Open it to read any Thrall's transcript or steer it from its own composer. When a task ends, Oracle gets a small outcome card with a one-line recap and a link to the pull request the task opened, if it opened one. A mention like `@session:…` shows up as the session's title, and clicking it opens that session.

Oracle hands project work, status questions, and standing preferences to the project's manager. Ask what needs you for a quick view across project boards and loose assignments. Managers report back in short notes, and Oracle rolls long conversations into a compact digest while keeping the original transcript available for recall.

**Talk it through.** With [GPT Live](speech/voice/live.py) configured, you can interrupt a spoken answer and keep talking while your agent works. The voice session hands tasks to the agent in the conversation you already have open. Its engine settings, such as `voice.gpt_live.auth`, can be set with `hermes config set`.

**Come back to a project.** Give a project its folders and instructions. Its board separates work in progress from cards that need you and pull requests ready for review. Open a linked card to get back to the conversation behind it. Press **Start** on a To Do card to send it straight to Triage, and untitled cards get a name from the title model.

**Project Manager.** Each project has a continuing conversation that coordinates work across its threads. The board opens on the right with each thread's latest step or what it needs from you. Open a card to read or steer the thread, or answer its relayed question in the Project Manager conversation. The manager batches short updates and keeps standing preferences in project notes across history rollovers.

![A release checklist and editable notes inside a Pantheon conversation, with the branch and changed files above the composer](assets/pantheon/launch-review.webp)

<sub>Launch review in the native desktop. The notes and checklist are interactive in the app. This capture uses synthetic data from the acceptance suite. Features described here may reach beta before the stable release.</sub>

## A spinner can't tell you a build is stuck

Pantheon uses tool calls, process heartbeats and output to distinguish **Working**, **Waiting**, **Idle** and **Stalled**. The desktop and terminal share that record. If a turn promises more work but leaves nothing running, a watcher can nudge it once. If it stays stuck, you can see that too. If the gateway has to restart, even after a hard kill, interrupted chats pick up where they left off instead of quietly ending. When a stuck gateway won't stop gracefully, **Force restart** (`/restart --force`, or Settings › System) names the chats and jobs it will interrupt and asks before acting.

Long jobs leave things behind. **Janitor** checks whether a worktree is clean and its commits will stay reachable before reclaiming it. It can also clear ignored, rebuildable output from idle checkouts. Run `hermes cleanup` to preview the decisions or `hermes cleanup --audit` to see what it removed.

## An agent you can make your own

**Make it readable.** One app-wide **Text size** (Small, Default, Large or Larger) scales the whole desktop.

**Move fast.** Type `/` in the composer to pick a skill or command, and press **Ctrl+Shift+T** to reopen the chat you just closed.

**Talk like me** learns writing preferences from words you typed. You can inspect the rules with `hermes talk-like-me view`, turn learning off in Settings or clear the rules with `hermes talk-like-me reset`.

Your existing Hermes profiles, skills and memory carry over. Use your preferred model and reach the same gateway from the terminal or a messaging app.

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

**Updating:** Update App checks the channel first, so nothing downloads unless a newer release exists. It then walks the app and backend through **Downloading → Installing → Restart needed**. **Settings › Updates** shows the patch notes for each release. Details, file layout and update behavior: [native release notes](apps/desktop-gpui/packaging/README.md).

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

## What came from Hermes

Pantheon builds on Hermes' core workflows:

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

**Nous Research created Hermes Agent.** We owe its authors and contributors the learning loop and agent infrastructure Pantheon started from. Pantheon is developed independently, including its own gateway, backend and desktop, and is not an official Nous Research release.

See [runtime independence and migration notes](INDEPENDENCE.md), [third-party notices](NOTICES) and [artwork credits](assets/pantheon/README.md).

**Google OAuth:** Forks and redistributions need their own Google Cloud OAuth client; they must not reuse Nous Research's Client ID. Connect with Gemini also requires Google's approval for that client.

## License

Pantheon is released under the **MIT License**, the same license as Hermes Agent. See [LICENSE](LICENSE).

- **Upstream copyright is kept.** Nous Research's copyright and permission notice stay intact in `LICENSE`, as MIT requires for copies and substantial portions.
- **Third-party notices are kept.** Bundled [Hermes GenUI](plugins/hermes-genui/LICENSE) is MIT, © Sagar Mainkar. The native desktop's tiling code has its own [license notice](apps/desktop-gpui/TILING-LICENSE). Rust and npm dependencies keep their own licenses through their lockfiles.
- **Names.** "Hermes" and "Nous Research" identify the upstream project. Pantheon is independent and isn't endorsed by Nous Research. Commands and paths still say `hermes` only for compatibility.
- **Art.** The paintings in `assets/pantheon/` were generated for this project. The title lettering uses Cinzel and Cormorant Garamond, both under the SIL Open Font License.