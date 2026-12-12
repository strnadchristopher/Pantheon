<p align="center">
  <img src="assets/pantheon/mascot.png" width="160" alt="Pantheon's helmeted woman mascot with a feathered crest">
</p>

# Pantheon 1.0 — A Fork of Nous Research's Hermes

An agent that keeps going, cleans up after itself, and learns to write like you. Less context spent on instructions. More evidence that the work is actually happening.

![Pantheon: pilgrims with lanterns approach a gothic cathedral whose rose window opens onto a vast, half-seen presence in the void](assets/pantheon/hero.webp)

**[Install the desktop](#install-pantheon)** · **[Watch the explainer](#54-seconds-on-why-pantheon)** · **[Upstream documentation](https://hermes-agent.nousresearch.com/docs/)** · **[MIT license](LICENSE)**

Pantheon is Christopher's fork of **[Hermes Agent, built by Nous Research](https://github.com/NousResearch/hermes-agent)**. It keeps Hermes' tools, skills, memory, model choice, and messaging gateway, then adds safeguards for the ordinary failures of long-running agent work: going quiet, leaving a disk full of artifacts, and spending too much context on instructions.

## Know whether it is working

![A hooded watchman in a belfry holds up a lantern to a turning astrolabe: keeping vigil over work in progress](assets/pantheon/liveness.webp)

Every session shows **Working / Waiting / Idle / Stalled**, in the desktop and the CLI/TUI. Those labels are backed by an activity ledger: tool calls, output, and process heartbeats.

A watcher looks for soft locks, including a background terminal job that stops producing output or a turn that ends promising work with nothing running. It nudges the agent once to continue. Jobs that remain stuck surface as **Stalled**, rather than looking busy forever. The signal makes a failure visible; it does not guarantee every task will finish.

## Cleanup is part of the job

![An acolyte sweeps ash and scattered pages into a brazier in a vaulted crypt-library, watched from the dark](assets/pantheon/janitor.webp)

**Janitor** reclaims inactive, clean linked Git worktrees that Pantheon recorded or found under an agent worktree root. It verifies that the commits will stay reachable and keeps branches intact. When a checkout still contains work, Janitor can reclaim idle build directories that Git ignores and that match the configured rebuildable names. Low disk space accelerates cleanup, and critical disk space pauses guarded heavy work. Use `hermes cleanup` to preview decisions and `hermes cleanup --audit` to review removals.

```bash
hermes cleanup             # preview by default; inspect before deleting
```

## Your words, your voice

![A scribe copies a letter by candlelight while his shadow on the wall takes another shape](assets/pantheon/talk-like-me.webp)

**Talk like me** learns from text **you typed**, extracts writing rules and mannerisms, and uses them when responding. It does not learn your voice from the agent's own output.

It is on by default. Settings includes a toggle and a preview so you can inspect the voice before keeping it.

```bash
hermes talk-like-me view   # inspect the learned style
hermes talk-like-me reset  # clear it
```

## Calibrated for current models

![Two alchemists weigh a heavy stack of scrolls and chains against a single luminous crystal, and the crystal wins](assets/pantheon/measured.webp)

Following Anthropic's [*Unhobbling agent harnesses*](https://claude.dev/blog/unhobbling-agent-harnesses/), Pantheon 1.0 removes harness structure that frontier models no longer need:

- **The skills prompt no longer forces loading.** "Even partially relevant… you MUST load… err on the side of loading" became a plain statement of what skills hold and when one applies.
- **No generic "don't stop early" booster.** The bar stays: a real artifact backed by tool output, and no fabricated results.
- **Plain formatting hints.** No "lean into it" or "actively reach for" on rich-text chats.
- **No always-loaded skill.** Skills load when the task calls for them.
- **The persona prompt was cut from 8.5 KB to 4.4 KB.** Repeated rules and stale roles are gone.

**Before/after, measured:** 9 tasks (bug fixes, a code review with planted bugs, debugging, structured extraction, config edits, a git commit, Q&A) × 2 reps on Claude Opus 5.5. The model, effort and tools were held constant. Only the prompts changed.

| | Before | After | Change |
|---|---|---|---|
| Tasks passed | 18 / 18 | 18 / 18 | same |
| Cached input tokens read | 2.22 M | 1.88 M | **−15%** |
| Output tokens | 20.7 k | 18.5 k | **−11%** |
| Tool calls | 66 | 60 | **−9%** |
| Cost (API-equivalent) | $3.32 | $2.94 | **−11%** |

Both conditions passed every task in this small sample. The results show lower estimated cost, not a general quality or speed gain.

## Less context, fewer ambiguous states

- **Smaller agent-facing docs:** approximately **161 KB → 16.8 KB**. Enforceable rules moved into tests and lints instead of riding in every agent context.
- **Measured quality, not just fewer bytes:** a preregistered, blinded ablation scored median **10.0** with full docs, **9.5** with area docs, **8.5** with minimal docs, and **9.0** with the pruned set. The pruned set passed the preregistered **8.5 non-inferiority bar**. These are results from that evaluation, not a promise about every model or task.
- **Explicit lifecycle contracts:** **12 typed state machines** span the backend and the clients. Illegal transitions are rejected; a lint blocks new ad-hoc status strings.
- **Quicker terminal completion on Linux:** pidfd exit wake reduced measured median completion latency from **407 ms to 307 ms** in the fork's benchmark. This measures exit notification, not shell-command execution speed.

## A native desktop

Pantheon's desktop is the **native GPUI client** ([`apps/desktop-gpui`](apps/desktop-gpui/README.md)), written in Rust, with Pantheon branding and a **56 px navigation rail**. It replaces the Electron client, which Pantheon no longer builds or ships. It is an ongoing implementation, not a claim of full feature parity with upstream's Electron desktop. Electron builds installed earlier keep connecting to Pantheon's gateway.

![Real Pantheon native desktop showing the navigation rail and chat layout](assets/pantheon/desktop-native.webp)

<sub>Real application screenshots from a scripted parity fixture using a mock model. These demonstrate the interfaces, not a live model run or a completed user task.</sub>

## Updates you can review

The fork desktop uses its own **[GitHub Releases feed](https://github.com/strnadchristopher/Pantheon/releases)** for self-updates. Versioned installs retain the previous version for safe rollback. Check the release's hashes before installing, and keep a known-good archive.

**Coming next: the Updates surface.** The dedicated interface for reviewing updates and upstream intake is in development. Pantheon's intake direction is a weekly upstream briefing followed by **selective, reviewed, recorded cherry-picks**, rather than wholesale merges. Older release automation documentation still describes the previous weekly-merge workflow; it is not evidence that the new review surface is already available.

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

### Upstream installation and documentation

If you want **upstream Hermes instead of Pantheon**, use Nous Research's official installers:

```bash
# Linux, macOS, WSL2 — upstream Hermes, not this fork
curl -fsSL https://hermes-agent.nousresearch.com/install.sh | bash
```

```powershell
# Native Windows — upstream Hermes, not this fork
iex (irm https://hermes-agent.nousresearch.com/install.ps1)
```

Upstream docs explain the shared core; Pantheon-specific behavior is described above and in this checkout.

| Guide | What it covers |
| --- | --- |
| [Installation](https://hermes-agent.nousresearch.com/docs/getting-started/installation) | Supported platforms and install ownership |
| [CLI](https://hermes-agent.nousresearch.com/docs/user-guide/cli) | Commands, sessions, keybindings |
| [Configuration](https://hermes-agent.nousresearch.com/docs/user-guide/configuration) | Profiles, providers, tools, settings |
| [Messaging](https://hermes-agent.nousresearch.com/docs/user-guide/messaging) | Gateway setup and platform connections |
| [Skills](https://hermes-agent.nousresearch.com/docs/user-guide/features/skills) | Procedural memory and the Skills Hub |
| [Security](https://hermes-agent.nousresearch.com/docs/user-guide/security) | Approvals and isolation |
| [Contributing](CONTRIBUTING.md) | Source and test environment setup |

## Relationship to upstream and credits

![Hooded scholars gather around a glowing codex in a ruined cathedral open to the void](assets/pantheon/conclave.webp)

**Hermes Agent was created by [Nous Research](https://nousresearch.com).** Pantheon is an independently maintained fork, not an official Nous Research release. The upstream project, its contributors, and its learning-loop foundation make this work possible. Upstream improvements should be assessed for compatibility and brought in selectively with their authorship and attribution intact.

Pantheon uses direct provider and account model inventories, with profile-scoped offline caches. See the [runtime independence and migration notes](INDEPENDENCE.md) and [third-party notices](NOTICES).

Fork-specific reports belong in [this fork's issue tracker](https://github.com/strnadchristopher/Pantheon/issues). For the broader Hermes community, see [Nous Research's Discord](https://discord.gg/NousResearch).

**Google OAuth:** Forks and redistributions need their own Google Cloud OAuth client; they must not reuse Nous Research's Client ID. Connect with Gemini also requires Google's approval for that client.

The supplied Pantheon mascot anchors the visual identity. README paintings are AI-generated in an old-master, gothic cosmic-horror style; desktop images are real application screenshots. Asset provenance, video source notes, and verification are in [the media notes](assets/pantheon/README.md).

## License

Pantheon is released under the **MIT License**, the same license as Hermes Agent. See [LICENSE](LICENSE).

- **Upstream copyright is kept.** Nous Research's copyright and permission notice stay intact in `LICENSE`, as MIT requires for copies and substantial portions.
- **Third-party notices are kept.** Bundled [Hermes GenUI](plugins/hermes-genui/LICENSE) is MIT, © Sagar Mainkar. The native desktop's tiling code has its own [license notice](apps/desktop-gpui/TILING-LICENSE). Rust and npm dependencies keep their own licenses through their lockfiles.
- **Names.** "Hermes" and "Nous Research" identify the upstream project. Pantheon is independent and isn't endorsed by Nous Research. Commands and paths still say `hermes` only for compatibility.
- **Art.** The paintings in `assets/pantheon/` were generated for this project. The title lettering uses Cinzel and Cormorant Garamond, both under the SIL Open Font License.
