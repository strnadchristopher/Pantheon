<p align="center">
  <img src="assets/pantheon/mascot.png" width="160" alt="Pantheon's helmeted woman mascot with a feathered crest">
</p>

# Pantheon — A Fork of Nous Research's Hermes

An agent that keeps going, cleans up after itself, and learns to write like you. Less context spent on instructions. More evidence that the work is actually happening.

![Pantheon: a helmeted guide framed by a classical arch, in black and white](assets/pantheon/hero.webp)

**[Install the desktop](#install-pantheon)** · **[Watch the explainer](#54-seconds-on-why-pantheon)** · **[Upstream documentation](https://hermes-agent.nousresearch.com/docs/)** · **[MIT license](LICENSE)**

Pantheon is Christopher's fork of **[Hermes Agent, built by Nous Research](https://github.com/NousResearch/hermes-agent)**. It keeps Hermes' tools, skills, memory, model choice, and messaging gateway, then adds safeguards for the ordinary failures of long-running agent work: going quiet, leaving a disk full of artifacts, and spending too much context on instructions.

## Know whether it is working

![An engraved lighthouse and its signals: work made visible](assets/pantheon/liveness.webp)

Every session shows **Working / Waiting / Idle / Stalled**, in both desktops and the CLI/TUI. Those labels are backed by an activity ledger: tool calls, output, and process heartbeats.

A watcher looks for soft locks, including a background terminal job that stops producing output or a turn that ends promising work with nothing running. It nudges the agent once to continue. Jobs that remain stuck surface as **Stalled**, rather than looking busy forever. The signal makes a failure visible; it does not guarantee every task will finish.

## Cleanup is part of the job

![A classical figure carefully sweeping offcuts into a tray](assets/pantheon/janitor.webp)

**Janitor** makes cleanup a built-in responsibility, alongside self-improvement. An idle-time pass removes old worktrees, build outputs, and caches **only when Pantheon can prove the agent created them**. A disk guard blocks heavy work at critical disk levels to prevent the agent from filling its own disk.

```bash
hermes cleanup             # preview by default; inspect before deleting
```

## Your words, your voice

![Quills and an engraved emblem representing a reflected writing style](assets/pantheon/talk-like-me.webp)

**Talk like me** learns from text **you typed**, extracts writing rules and mannerisms, and uses them when responding. It does not learn your voice from the agent's own output.

It is on by default. Settings includes a toggle and a preview so you can inspect the voice before keeping it.

```bash
hermes talk-like-me view   # inspect the learned style
hermes talk-like-me reset  # clear it
```

## Less context, fewer ambiguous states

- **Smaller agent-facing docs:** approximately **161 KB → 16.8 KB**. Enforceable rules moved into tests and lints instead of riding in every agent context.
- **Measured quality, not just fewer bytes:** a preregistered, blinded ablation scored median **10.0** with full docs, **9.5** with area docs, **8.5** with minimal docs, and **9.0** with the pruned set. The pruned set passed the preregistered **8.5 non-inferiority bar**. These are results from that evaluation, not a promise about every model or task.
- **Explicit lifecycle contracts:** **12 typed state machines** span the backend, Electron, and native desktop. Illegal transitions are rejected; a lint blocks new ad-hoc status strings.
- **Quicker terminal completion on Linux:** pidfd exit wake reduced measured median completion latency from **407 ms to 307 ms** in the fork's benchmark. This measures exit notification, not shell-command execution speed.

## Two desktops, one agent

The **Electron desktop is shipping**. The **native GPUI desktop is in progress on Linux**. Both carry Pantheon branding and an aligned **56 px navigation rail**. Native is an ongoing implementation, not a claim of full Electron feature parity.

### Electron · shipping

![Real Pantheon Electron desktop showing the sidebar, session transcript, and composer](assets/pantheon/desktop-electron.webp)

### Native GPUI · in progress, Linux

![Real Pantheon native desktop showing the matching navigation rail and chat layout](assets/pantheon/desktop-native.webp)

<sub>Real application screenshots from a scripted parity fixture using a mock model. These demonstrate the interfaces, not a live model run or a completed user task.</sub>

## 54 seconds on why Pantheon

[![Watch the Pantheon explainer: an agent that keeps going and shows you when it cannot](assets/pantheon/video-poster.webp)](assets/pantheon/pantheon-explainer.mp4)

**[Watch or download the MP4](assets/pantheon/pantheon-explainer.mp4)** · 1920 × 1080 · 54 seconds · silent, with on-screen explanations.

## Updates you can review

The fork desktop uses its own **[GitHub Releases feed](https://github.com/strnadchristopher/hermes-agent/releases)** for self-updates. Versioned installs retain the previous version for safe rollback. Check the release's hashes before installing, and keep a known-good archive.

**Coming next: the Updates surface.** The dedicated interface for reviewing updates and upstream intake is in development. Pantheon's intake direction is a weekly upstream briefing followed by **selective, reviewed, recorded cherry-picks**, rather than wholesale merges. Older release automation documentation still describes the previous weekly-merge workflow; it is not evidence that the new review surface is already available.

## Install Pantheon

### Desktop

Use **[this fork's Releases page](https://github.com/strnadchristopher/hermes-agent/releases/latest)**, not the upstream Hermes download, to get the fork desktop. Release filenames and executable names may still say **Hermes**.

- **Linux x64:** download the Linux archive, compare its SHA-256 with the release metadata, extract it, and launch `./Hermes`. From a checkout of this fork, register the extracted directory for managed updates with:

  ```bash
  scripts/desktop-fork/install /path/to/extracted/Hermes-fork-BUILD-linux-x64
  ```

- **Windows x64:** download and verify the Windows ZIP, extract it, and launch `Hermes.exe`.
- **Native GPUI:** Linux development work; the shipping download described above is Electron.

**Rollback:** retain your previous version or verified archive. If an update causes trouble, quit Desktop and launch that known-good version. Do not delete your user data to roll back. Back up configuration and state before changing backend versions; keeping an old app binary is not a guarantee that every future data migration is reversible.

### CLI and compatibility

**The CLI is still `hermes`; the data directory is still `~/.hermes`.** Pantheon is a product name, not a command or data-directory migration. Existing profiles, skills, and configuration keep their established locations. A separately managed backend controls which fork features are available; installing a desktop client alone does not upgrade that backend.

For a source installation of this fork on Linux, macOS, or WSL2, inspect the installer in this checkout, then run:

```bash
git clone https://github.com/strnadchristopher/hermes-agent.git pantheon
cd pantheon
HERMES_REPO_URL=https://github.com/strnadchristopher/hermes-agent.git bash scripts/install.sh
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

**Hermes Agent was created by [Nous Research](https://nousresearch.com).** Pantheon is an independently maintained fork, not an official Nous Research release. The upstream project, its contributors, and its learning-loop foundation make this work possible. Upstream improvements should be assessed for compatibility and brought in selectively with their authorship and attribution intact.

Fork-specific reports belong in [this fork's issue tracker](https://github.com/strnadchristopher/hermes-agent/issues). For the broader Hermes community, see [Nous Research's Discord](https://discord.gg/NousResearch).

The supplied Pantheon mascot anchors the visual identity. README feature illustrations are AI-generated engravings; desktop images are real application screenshots. Asset provenance, video source notes, and verification are in [the media notes](assets/pantheon/README.md).

## License

**MIT** — see [LICENSE](LICENSE). Existing license and attribution notices are preserved. Hermes Agent is built by **Nous Research**; Pantheon contains Christopher's fork-specific work.
